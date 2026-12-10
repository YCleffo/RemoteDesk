use crate::{
    capture::{DesktopCapture, streaming_size},
    desktop_host::{ApiFailure, Candidate, HostApi, Scope, Snapshot},
    desktop_input::{Injector, Input},
    h264,
};
use serde_json::json;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::mpsc,
    time::{sleep, timeout},
};
use webrtc::{
    api::{
        APIBuilder,
        media_engine::{MIME_TYPE_H264, MediaEngine},
        setting_engine::SettingEngine,
    },
    data_channel::RTCDataChannel,
    ice_transport::{ice_candidate::RTCIceCandidateInit, ice_server::RTCIceServer},
    media::Sample,
    peer_connection::{
        RTCPeerConnection, configuration::RTCConfiguration,
        peer_connection_state::RTCPeerConnectionState, policy::bundle_policy::RTCBundlePolicy,
        sdp::session_description::RTCSessionDescription,
    },
    rtcp::payload_feedbacks::{
        full_intra_request::FullIntraRequest, picture_loss_indication::PictureLossIndication,
    },
    rtp_transceiver::{
        RTCPFeedback, RTCRtpTransceiverInit,
        rtp_codec::{RTCRtpCodecCapability, RTCRtpCodecParameters, RTPCodecType},
        rtp_transceiver_direction::RTCRtpTransceiverDirection,
    },
    track::track_local::{TrackLocal, track_local_static_sample::TrackLocalStaticSample},
};

const INPUT_LABEL: &str = "desktop-input-v1";
const LEASE: Duration = Duration::from_secs(6);
const FRAME: Duration = Duration::from_nanos(1_000_000_000 / h264::FPS as u64);

pub(crate) struct Gate {
    stop: Arc<AtomicBool>,
    deadline: Mutex<Option<Instant>>,
    connected: AtomicBool,
    epoch: AtomicU64,
}
impl Gate {
    pub(crate) fn new(stop: Arc<AtomicBool>) -> Self {
        Self {
            stop,
            deadline: Mutex::new(None),
            connected: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
        }
    }
    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
            || self
                .deadline
                .lock()
                .unwrap()
                .is_some_and(|until| Instant::now() >= until)
    }
    fn open(&self) -> bool {
        self.connected.load(Ordering::Acquire)
            && !self.stopped()
            && self.deadline.lock().unwrap().is_some()
    }
    pub(crate) fn link(&self, value: bool) {
        if self.connected.swap(value, Ordering::AcqRel) && !value {
            self.epoch.fetch_add(1, Ordering::AcqRel);
        }
    }
    pub(crate) fn renew(&self, started: Instant, millis: Option<u64>) -> bool {
        let Some(ttl) = millis.map(Duration::from_millis) else {
            return false;
        };
        let now = Instant::now();
        if ttl > LEASE || started + ttl <= now {
            return false;
        }
        let mut previous = self.deadline.lock().unwrap();
        if previous.is_some_and(|until| now >= until) {
            return false;
        }
        *previous = Some(started + ttl);
        true
    }
}

pub fn h264_codec() -> (MediaEngine, RTCRtpCodecCapability) {
    let capability = RTCRtpCodecCapability {
        mime_type: MIME_TYPE_H264.into(),
        clock_rate: 90_000,
        sdp_fmtp_line: "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f"
            .into(),
        rtcp_feedback: vec![RTCPFeedback {
            typ: "nack".into(),
            parameter: "pli".into(),
        }],
        ..Default::default()
    };
    let mut engine = MediaEngine::default();
    // A fresh, empty engine cannot conflict with this sole assigned payload type.
    engine
        .register_codec(
            RTCRtpCodecParameters {
                capability: capability.clone(),
                payload_type: 102,
                ..Default::default()
            },
            RTPCodecType::Video,
        )
        .expect("register single H.264 codec");
    (engine, capability)
}

pub(crate) fn only_desktop_offer(offer: &str, scope: Scope) -> bool {
    if offer.is_empty() || offer.len() > 7000 || !offer.lines().any(|line| line == "a=recvonly") {
        return false;
    }
    let mut media = offer.lines().filter(|line| line.starts_with("m="));
    if !media
        .next()
        .is_some_and(|line| line.starts_with("m=video "))
    {
        return false;
    }
    if scope == Scope::Control
        && !media.next().is_some_and(|line| {
            line.starts_with("m=application ")
                && line.ends_with(" UDP/DTLS/SCTP webrtc-datachannel")
        })
    {
        return false;
    }
    let video = offer
        .split("m=video ")
        .nth(1)
        .and_then(|media| media.split("\nm=").next())
        .unwrap_or_default();
    media.next().is_none()
        && video.lines().any(|line| line == "a=recvonly")
        && !video
            .lines()
            .any(|line| matches!(line, "a=sendrecv" | "a=sendonly" | "a=inactive"))
}

pub fn serve(
    api: &HostApi,
    req: &Snapshot,
    display: usize,
    cancel: Arc<AtomicBool>,
) -> Result<(), &'static str> {
    let offer = req
        .offer
        .as_deref()
        .filter(|s| only_desktop_offer(s, req.scope))
        .ok_or("unsupported desktop offer")?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|_| "cannot start WebRTC worker")?;
    runtime.block_on(async {
        let path = format!("/agent/desktop/{}", req.id);
        let ice = api
            .ice(format!("{path}/ice"))
            .await
            .map_err(|_| "desktop ICE configuration unavailable")?;
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        let (engine, codec) = h264_codec();
        let mut settings = SettingEngine::default();
        settings.set_ice_timeouts(
            Some(Duration::from_secs(2)),
            Some(Duration::from_secs(7)),
            Some(Duration::from_millis(700)),
        );
        let peer = APIBuilder::new()
            .with_media_engine(engine)
            .with_setting_engine(settings)
            .build()
            .new_peer_connection(RTCConfiguration {
                bundle_policy: RTCBundlePolicy::MaxBundle,
                ice_servers: ice
                    .ice_servers
                    .into_iter()
                    .map(|s| RTCIceServer {
                        urls: s.urls,
                        username: s.username,
                        credential: s.credential,
                    })
                    .collect(),
                ..Default::default()
            })
            .await
            .map_err(|_| "cannot create desktop peer")?;
        let gate = Arc::new(Gate::new(cancel));
        let result = transport(&peer, api, req, offer, &path, codec, display, gate.clone()).await;
        gate.stop();
        let _ = timeout(Duration::from_secs(2), peer.close()).await;
        result
    })
}

pub(crate) fn register_input(
    peer: &RTCPeerConnection,
    scope: Scope,
    gate: Arc<Gate>,
    input: mpsc::Sender<(u64, Input)>,
) {
    let attached = Arc::new(AtomicBool::new(false));
    peer.on_data_channel(Box::new(move |channel: Arc<RTCDataChannel>| {
        let gate = gate.clone();
        let input = input.clone();
        let attached = attached.clone();
        Box::pin(async move {
            if scope != Scope::Control
                || channel.label() != INPUT_LABEL
                || !channel.ordered()
                || channel.max_retransmits().is_some()
                || channel.max_packet_lifetime().is_some()
                || attached.swap(true, Ordering::AcqRel)
            {
                let _ = channel.close().await;
                return;
            }
            let on_close = gate.clone();
            channel.on_close(Box::new(move || {
                on_close.stop();
                Box::pin(async {})
            }));
            channel.on_message(Box::new(move |msg| {
                let epoch = gate.epoch.load(Ordering::Acquire);
                if msg.is_string
                    && gate.open()
                    && let Some(event) = Input::parse(&msg.data)
                    && input.try_send((epoch, event)).is_err()
                {
                    gate.stop();
                }
                Box::pin(async {})
            }));
        })
    }));
}

#[allow(clippy::too_many_arguments)] // Lifecycle boundary combines the authenticated REST and media handles once.
async fn transport(
    peer: &RTCPeerConnection,
    api: &HostApi,
    req: &Snapshot,
    offer: &str,
    path: &str,
    codec: RTCRtpCodecCapability,
    display: usize,
    gate: Arc<Gate>,
) -> Result<(), &'static str> {
    let track = Arc::new(TrackLocalStaticSample::new(
        codec,
        "desktop".into(),
        "remotedesk".into(),
    ));
    let sender = peer
        .add_transceiver_from_track(
            track.clone() as Arc<dyn TrackLocal + Send + Sync>,
            Some(RTCRtpTransceiverInit {
                direction: RTCRtpTransceiverDirection::Sendonly,
                send_encodings: vec![],
            }),
        )
        .await
        .map_err(|_| "could not attach screen track")?
        .sender()
        .await;
    let (tx, rx) = mpsc::channel(64);
    register_input(peer, req.scope, gate.clone(), tx);
    let link = gate.clone();
    peer.on_peer_connection_state_change(Box::new(move |state| {
        link.link(state == RTCPeerConnectionState::Connected);
        if matches!(
            state,
            RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed
        ) {
            link.stop();
        }
        Box::pin(async {})
    }));
    let (ice_tx, mut ice_rx) = mpsc::channel(32);
    peer.on_ice_candidate(Box::new(move |candidate| {
        if let Some(c) = candidate.and_then(|c| c.to_json().ok()) {
            let _ = ice_tx.try_send(Candidate {
                candidate: c.candidate,
                sdp_mid: c.sdp_mid.unwrap_or_default(),
                index: c.sdp_mline_index.unwrap_or(0),
            });
        }
        Box::pin(async {})
    }));
    peer.set_remote_description(
        RTCSessionDescription::offer(offer.into()).map_err(|_| "invalid desktop offer")?,
    )
    .await
    .map_err(|_| "desktop offer rejected")?;
    let answer = peer
        .create_answer(None)
        .await
        .map_err(|_| "cannot create desktop answer")?;
    if !answer.sdp.lines().any(|line| line == "a=sendonly") {
        return Err("H.264 desktop negotiation unavailable");
    }
    peer.set_local_description(answer.clone())
        .await
        .map_err(|_| "cannot set desktop answer")?;
    let started = Instant::now();
    let initial = api
        .update(path.into(), json!({"answer":answer.sdp}))
        .await
        .map_err(|_| "session approval no longer valid")?;
    if !reply_matches(req, &initial) || !gate.renew(started, initial.lease_ms) || gate.stopped() {
        return Err("session approval expired");
    }
    let mut seen = Vec::new();
    add_candidates(peer, &mut seen, initial.candidates).await?;

    let refresh_frame = Arc::new(AtomicBool::new(false));
    let feedback = refresh_frame.clone();
    let rtcp = tokio::spawn(async move {
        let mut buf = [0u8; 1500];
        while let Ok((packets, _)) = sender.read(&mut buf).await {
            if packets.iter().any(|packet| {
                packet.as_any().is::<PictureLossIndication>()
                    || packet.as_any().is::<FullIntraRequest>()
            }) {
                feedback.store(true, Ordering::Release);
            }
        }
    });
    let (frames, mut encoded) = mpsc::channel(1);
    let send_gate = gate.clone();
    let stream = tokio::spawn(async move {
        while let Some((epoch, sample)) = encoded.recv().await {
            if !send_gate.open() || send_gate.epoch.load(Ordering::Acquire) != epoch {
                continue;
            }
            if !matches!(
                timeout(Duration::from_millis(300), track.write_sample(&sample)).await,
                Ok(Ok(()))
            ) {
                send_gate.stop();
                break;
            }
        }
    });
    let cap_gate = gate.clone();
    let capture = std::thread::spawn(move || {
        let result = capture_loop(display, &cap_gate, rx, &frames, &refresh_frame);
        cap_gate.stop();
        result
    });
    let mut batch = Vec::new();
    let result = loop {
        if gate.stopped() {
            break Ok(());
        }
        while batch.len() < 8 {
            match ice_rx.try_recv() {
                Ok(c) => batch.push(c),
                Err(_) => break,
            }
        }
        let now = Instant::now();
        let reply = api.update(path.into(), json!({"connected":peer.connection_state() == RTCPeerConnectionState::Connected, "candidates":batch})).await;
        match reply {
            Ok(reply) if reply_matches(req, &reply) && gate.renew(now, reply.lease_ms) => {
                batch.clear();
                if let Err(err) = add_candidates(peer, &mut seen, reply.candidates).await {
                    break Err(err);
                }
            }
            Err(ApiFailure::Temporary) => {}
            _ => break Err("desktop authorization ended"),
        }
        sleep(Duration::from_millis(350)).await;
    };
    gate.stop();
    stream.abort();
    rtcp.abort();
    let _ = stream.await;
    let captured = capture
        .join()
        .map_err(|_| "desktop capture worker stopped unexpectedly")?;
    result.and(captured)
}

fn reply_matches(req: &Snapshot, reply: &Snapshot) -> bool {
    req.id == reply.id
        && req.scope == reply.scope
        && matches!(reply.phase.as_str(), "connecting" | "active")
}

async fn add_candidates(
    peer: &RTCPeerConnection,
    seen: &mut Vec<Candidate>,
    incoming: Vec<Candidate>,
) -> Result<(), &'static str> {
    if incoming.len() > 32 {
        return Err("ICE candidate limit exceeded");
    }
    for c in incoming {
        if c.candidate.len() > 512
            || !c.candidate.starts_with("candidate:")
            || c.index > 1
            || c.sdp_mid.len() > 16
        {
            return Err("invalid desktop ICE candidate");
        }
        if !seen.contains(&c) {
            if seen.len() == 32 {
                return Err("ICE candidate limit exceeded");
            }
            peer.add_ice_candidate(RTCIceCandidateInit {
                candidate: c.candidate.clone(),
                sdp_mid: Some(c.sdp_mid.clone()),
                sdp_mline_index: Some(c.index),
                username_fragment: None,
            })
            .await
            .map_err(|_| "desktop ICE candidate rejected")?;
            seen.push(c);
        }
    }
    Ok(())
}

fn capture_loop(
    display: usize,
    gate: &Gate,
    mut input: mpsc::Receiver<(u64, Input)>,
    frames: &mpsc::Sender<(u64, Sample)>,
    refresh_frame: &AtomicBool,
) -> Result<(), &'static str> {
    let mut capture = None;
    let mut encoder = None;
    let mut last_encoder_start = None::<Instant>;
    let mut previous = None;
    let mut injector = Injector::default();
    let mut epoch = 0;
    while !gate.stopped() {
        super::session::require_default_desktop().map_err(|_| "desktop no longer interactive")?;
        let next_epoch = gate.epoch.load(Ordering::Acquire);
        if next_epoch != epoch || !gate.open() {
            injector.release();
            previous = None;
            encoder = None;
            last_encoder_start = None;
            capture = None;
            epoch = next_epoch;
            for _ in 0..64 {
                if input.try_recv().is_err() {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(15));
            continue;
        }
        let tick = Instant::now();
        if capture.is_none() {
            capture = Some(
                DesktopCapture::open(display).map_err(|_| "cannot open selected DXGI display")?,
            );
        }
        let cap = capture.as_mut().ok_or("capture unavailable")?;
        let rect = cap.geometry().map_err(|_| "capture display changed")?;
        let size = streaming_size(
            (rect.right - rect.left) as usize,
            (rect.bottom - rect.top) as usize,
        )
        .map_err(|_| "unsupported desktop dimensions")?;
        let mut drain_input = || -> Result<(), &'static str> {
            for _ in 0..32 {
                if !gate.open() {
                    break;
                }
                let Ok((generation, event)) = input.try_recv() else {
                    break;
                };
                if generation == epoch {
                    injector.apply(event, rect)?;
                }
            }
            Ok(())
        };
        drain_input()?;
        if gate.open() && frames.capacity() > 0 {
            if let Some(frame) = cap
                .nv12(4, size)
                .map_err(|_| "desktop capture unavailable")?
            {
                previous = Some(frame);
            }
            if let Some(frame) = &previous
                && gate.open()
            {
                // A new encoder starts with parameter sets and an IDR. Coalesce
                // decoder feedback and bound recreation under repeated loss.
                if last_encoder_start.is_none_or(|start| start.elapsed() >= Duration::from_secs(1))
                    && refresh_frame.swap(false, Ordering::AcqRel)
                {
                    encoder = None;
                }
                if encoder.is_none() {
                    encoder = Some(
                        h264::Encoder::new(size.0 as u32, size.1 as u32, 2_500_000)
                            .map_err(|_| "software H.264 unavailable")?,
                    );
                    last_encoder_start = Some(Instant::now());
                }
                encoder
                    .as_mut()
                    .ok_or("encoder unavailable")?
                    .push(frame, |bytes| {
                        if bytes.len() > 2 * 1024 * 1024 {
                            return Err("frame size limit".into());
                        }
                        if gate.open() {
                            frames
                                .try_send((
                                    epoch,
                                    Sample {
                                        data: bytes.to_vec().into(),
                                        duration: FRAME,
                                        ..Default::default()
                                    },
                                ))
                                .map_err(|_| "encoded queue full")?;
                        }
                        Ok(())
                    })
                    .map_err(|_| "could not encode desktop video")?;
            }
        }
        while let Some(rest) = FRAME.checked_sub(tick.elapsed()) {
            if !gate.open() {
                break;
            }
            std::thread::sleep(rest.min(Duration::from_millis(4)));
            drain_input()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lease_cannot_be_extended_after_expiry_or_by_stale_reply() {
        let gate = Gate::new(Arc::new(AtomicBool::new(false)));
        let now = Instant::now();
        gate.link(true);
        assert!(!gate.open());
        assert!(!gate.renew(now, Some(6001)));
        assert!(!gate.renew(now - Duration::from_secs(6), Some(6000)));
        assert!(gate.renew(now, Some(2000)));
        assert!(gate.open());
        gate.link(false);
        assert_eq!(gate.epoch.load(Ordering::Acquire), 1);
        assert!(!gate.open());
        *gate.deadline.lock().unwrap() = Some(now);
        assert!(!gate.renew(Instant::now(), Some(2000)));
    }
}

use crate::{
    capture::{DesktopCapture, Monitor, scaled_size, streaming_size},
    desktop_audio,
    desktop_host::{ApiFailure, Candidate, HostApi, Quality, Scope, Snapshot, VideoOptions},
    desktop_input::{Injector, Input},
    desktop_video::{Settings, Video},
    exchange,
};
use serde_json::json;
use std::{
    net::{Ipv4Addr, Ipv6Addr, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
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
    ice::udp_network::{EphemeralUDP, UDPNetwork},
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

pub(crate) struct Gate {
    stop: Arc<AtomicBool>,
    deadline: Mutex<Option<Instant>>,
    connected: AtomicBool,
    authorized: AtomicBool,
    epoch: AtomicU64,
    ice_generation: AtomicU8,
    input_generation: AtomicU8,
    data_generation: AtomicU8,
    video: Mutex<VideoOptions>,
    encoder: AtomicU8,
    monitor: AtomicU8,
    shown: AtomicU8,
    input_monitor: AtomicU8,
}
impl Gate {
    pub(crate) fn new(stop: Arc<AtomicBool>) -> Self {
        Self {
            stop,
            deadline: Mutex::new(None),
            connected: AtomicBool::new(false),
            authorized: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            ice_generation: AtomicU8::new(0),
            input_generation: AtomicU8::new(0),
            data_generation: AtomicU8::new(0),
            video: Mutex::new(VideoOptions::default()),
            encoder: AtomicU8::new(0),
            monitor: AtomicU8::new(0),
            shown: AtomicU8::new(0),
            input_monitor: AtomicU8::new(0),
        }
    }
    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
    pub(crate) fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
            || self
                .deadline
                .lock()
                .unwrap()
                .is_some_and(|until| Instant::now() >= until)
    }
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }
    pub(crate) fn open(&self) -> bool {
        self.connected.load(Ordering::Acquire)
            && self.authorized.load(Ordering::Acquire)
            && !self.stopped()
    }
    fn current_frame(&self, settings: Settings) -> bool {
        self.open()
            && self.epoch() == settings.epoch
            && self.monitor.load(Ordering::Acquire) == settings.monitor
            && *self.video.lock().unwrap() == settings.video
    }
    fn input_ready(&self) -> bool {
        let desired = self.monitor.load(Ordering::Acquire);
        self.shown.load(Ordering::Acquire) == desired
            && self.input_monitor.load(Ordering::Acquire) == desired
            && self.input_generation.load(Ordering::Acquire)
                == self.ice_generation.load(Ordering::Acquire)
            && self.open()
    }

    // SCTP may deliver messages buffered before the path changed. Each
    // ordered channel must independently drain through its new marker.
    pub(crate) fn confirm_generation(&self, bytes: &[u8], data: bool) -> bool {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields, rename_all = "camelCase")]
        struct Marker {
            ice_generation: u8,
        }
        if bytes.len() <= 32
            && let Ok(marker) = serde_json::from_slice::<Marker>(bytes)
            && marker.ice_generation > 0
            && marker.ice_generation == self.ice_generation.load(Ordering::Acquire)
        {
            let target = if data {
                &self.data_generation
            } else {
                &self.input_generation
            };
            target.store(marker.ice_generation, Ordering::Release);
            return true;
        }
        false
    }
    pub(crate) fn data_ready(&self) -> bool {
        self.data_generation.load(Ordering::Acquire) == self.ice_generation.load(Ordering::Acquire)
            && self.open()
    }

    // The ordered input barrier follows the viewer's first presented frame
    // after the host has published the selected output. Discard pre-switch input.
    fn confirm_screen(&self, bytes: &[u8]) {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Ready {
            monitor: u8,
        }
        if bytes.len() <= 32
            && self.open()
            && let Ok(Ready { monitor }) = serde_json::from_slice(bytes)
            && monitor == self.monitor.load(Ordering::Acquire)
            && monitor == self.shown.load(Ordering::Acquire)
        {
            self.input_monitor.store(monitor, Ordering::Release);
        }
    }

    pub(crate) fn link(&self, value: bool) {
        if self.connected.swap(value, Ordering::AcqRel) && !value {
            self.epoch.fetch_add(1, Ordering::AcqRel);
        }
    }
    // Even with time left on the lease a failed renewal suspends capture,
    // input and data together. A subsequent valid response starts a new epoch.
    fn suspend(&self) {
        if self.authorized.swap(false, Ordering::AcqRel) {
            self.epoch.fetch_add(1, Ordering::AcqRel);
        }
    }
    pub(crate) fn begin_restart(&self, generation: u8) {
        self.suspend();
        self.ice_generation.store(generation, Ordering::Release);
    }
    pub(crate) fn renew(&self, started: Instant, millis: Option<u64>) -> bool {
        if !self.extend_deadline(started, millis) {
            return false;
        }
        self.authorized.store(true, Ordering::Release);
        true
    }
    fn extend_deadline(&self, started: Instant, millis: Option<u64>) -> bool {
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

pub(crate) fn only_desktop_offer(offer: &str, scope: Scope, audio: bool) -> bool {
    if offer.is_empty() || offer.len() > 7000 || !offer.starts_with("v=0") {
        return false;
    }
    let mut media = offer
        .split("\nm=")
        .skip(1)
        .map(|s| s.trim_end_matches('\r'));
    let receiving = |section: &str, kind: &str, codec: &str| {
        let mut header = section
            .lines()
            .next()
            .unwrap_or_default()
            .split_ascii_whitespace();
        header.next() == Some(kind)
            && header
                .next()
                .is_some_and(|n| n.parse::<u16>().is_ok_and(|p| p > 0))
            && header.next() == Some("UDP/TLS/RTP/SAVPF")
            && section.lines().any(|line| line == "a=recvonly")
            && !section
                .lines()
                .any(|line| matches!(line, "a=sendrecv" | "a=sendonly" | "a=inactive"))
            && section.lines().any(|line| {
                line.starts_with("a=rtpmap:") && line.to_ascii_uppercase().ends_with(codec)
            })
    };
    if !media
        .next()
        .is_some_and(|section| receiving(section, "video", " H264/90000"))
        || (audio
            && !media
                .next()
                .is_some_and(|section| receiving(section, "audio", " OPUS/48000/2")))
    {
        return false;
    }
    if scope == Scope::Control
        && !media
            .next()
            .and_then(|s| s.lines().next())
            .is_some_and(|line| {
                line.starts_with("application ")
                    && !line.starts_with("application 0 ")
                    && line.ends_with(" UDP/DTLS/SCTP webrtc-datachannel")
            })
    {
        return false;
    }
    media.next().is_none()
}

pub(crate) async fn desktop_connection(
    engine: MediaEngine,
    ice_servers: Vec<RTCIceServer>,
) -> Result<RTCPeerConnection, &'static str> {
    let mut settings = SettingEngine::default();
    // Edge can keep checking the old path when both endpoints change ports.
    // Reuse one OS-selected port across host gathers for this peer only. ICE
    // still binds each interface separately and rotates credentials on restart.
    // STUN gathering also binds wildcard sockets and needs its own free ports.
    if ice_servers.is_empty()
        && let Ok(addr) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
            .or_else(|_| UdpSocket::bind((Ipv6Addr::UNSPECIFIED, 0)))
            .and_then(|socket| socket.local_addr())
        && let Ok(range) = EphemeralUDP::new(addr.port(), addr.port())
    {
        settings.set_udp_network(UDPNetwork::Ephemeral(range));
    }
    settings.set_ice_timeouts(
        Some(Duration::from_secs(2)),
        Some(Duration::from_secs(7)),
        Some(Duration::from_millis(700)),
    );
    APIBuilder::new()
        .with_media_engine(engine)
        .with_setting_engine(settings)
        .build()
        .new_peer_connection(RTCConfiguration {
            bundle_policy: RTCBundlePolicy::MaxBundle,
            ice_servers,
            ..Default::default()
        })
        .await
        .map_err(|_| "cannot create desktop peer")
}

pub fn serve(
    api: &HostApi,
    req: &Snapshot,
    mut display: Vec<Monitor>,
    cancel: Arc<AtomicBool>,
) -> Result<(), &'static str> {
    if !req.data.valid(req.scope) {
        return Err("unsupported data permissions");
    }
    if req.monitors == 0 {
        display.truncate(1);
    }
    if !req.video.valid(req.media_version)
        || req.monitor != 0
        || display.is_empty()
        || display.len() > 8
        || (req.monitors != 0 && (req.monitors < 2 || usize::from(req.monitors) != display.len()))
    {
        return Err("invalid approved display selection");
    }
    let offer = req
        .offer
        .as_deref()
        .filter(|s| only_desktop_offer(s, req.scope, req.audio))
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
        if req.direct_only
            && ice.ice_servers.iter().any(|server| {
                !server.username.is_empty()
                    || !server.credential.is_empty()
                    || server.urls.iter().any(|url| !url.starts_with("stun:"))
            })
        {
            return Err("unexpected relay in direct session");
        }
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        let (mut engine, codec) = h264_codec();
        if req.audio {
            desktop_audio::register(&mut engine)?;
        }
        let servers = ice
            .ice_servers
            .into_iter()
            .map(|s| RTCIceServer {
                urls: s.urls,
                username: s.username,
                credential: s.credential,
            })
            .collect();
        let peer = desktop_connection(engine, servers).await?;
        let gate = Arc::new(Gate::new(cancel));
        let result = transport(&peer, api, req, offer, &path, codec, display, gate.clone()).await;
        gate.stop();
        let _ = timeout(Duration::from_secs(2), peer.close()).await;
        result
    })
}

// webrtc-rs announces a remote channel before attaching its SCTP stream.
// Closing in the announcement callback alone has no stream to reset. Install
// only a close callback, never an input or data handler, for refused channels.
fn refuse_channel(channel: &Arc<RTCDataChannel>, gate: Arc<Gate>) {
    let weak = Arc::downgrade(channel);
    channel.on_open(Box::new(move || {
        Box::pin(async move {
            if let Some(channel) = weak.upgrade()
                && !matches!(
                    timeout(Duration::from_secs(2), channel.close()).await,
                    Ok(Ok(()))
                )
            {
                gate.stop();
            }
        })
    }));
}

pub(crate) fn register_channels(
    peer: &RTCPeerConnection,
    scope: Scope,
    access: Option<exchange::Access>,
    gate: Arc<Gate>,
    input: mpsc::Sender<(u64, Input)>,
) {
    let attached = Arc::new(AtomicBool::new(false));
    let data_attached = Arc::new(AtomicBool::new(false));
    peer.on_data_channel(Box::new(move |channel: Arc<RTCDataChannel>| {
        let gate = gate.clone();
        let input = input.clone();
        let attached = attached.clone();
        let data_attached = data_attached.clone();
        let access = access.clone();
        Box::pin(async move {
            if scope != Scope::Control
                || !channel.ordered()
                || channel.max_retransmits().is_some()
                || channel.max_packet_lifetime().is_some()
            {
                refuse_channel(&channel, gate);
                return;
            }
            if channel.label() == exchange::LABEL
                && let Some(access) = access
                && !data_attached.swap(true, Ordering::AcqRel)
            {
                exchange::attach(channel, gate, access);
                return;
            }
            if channel.label() != INPUT_LABEL || attached.swap(true, Ordering::AcqRel) {
                refuse_channel(&channel, gate);
                return;
            }
            // v1 viewers ignore the announcement. New viewers keep the old key set
            // until the authenticated peer advertises physical keyboard support.
            let weak = Arc::downgrade(&channel);
            channel.on_open(Box::new(move || {
                Box::pin(async move {
                    if let Some(channel) = weak.upgrade() {
                        let _ = channel.send_text(r#"{"keyboard":2}"#).await;
                    }
                })
            }));
            let on_close = gate.clone();
            channel.on_close(Box::new(move || {
                on_close.stop();
                Box::pin(async {})
            }));
            channel.on_message(Box::new(move |msg| {
                let epoch = gate.epoch.load(Ordering::Acquire);
                if msg.is_string
                    && gate.input_generation.load(Ordering::Acquire)
                        != gate.ice_generation.load(Ordering::Acquire)
                {
                    gate.confirm_generation(&msg.data, false);
                } else if msg.is_string && !gate.input_ready() {
                    gate.confirm_screen(&msg.data);
                } else if msg.is_string
                    && gate.input_ready()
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

pub(crate) async fn desktop_answer(
    peer: &RTCPeerConnection,
    offer: &str,
) -> Result<String, &'static str> {
    let negotiate = async {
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
        let sdp = answer.sdp.clone();
        peer.set_local_description(answer)
            .await
            .map_err(|_| "cannot set desktop answer")?;
        Ok(sdp)
    };
    timeout(Duration::from_secs(3), negotiate)
        .await
        .map_err(|_| "desktop negotiation timed out")?
}

#[allow(clippy::too_many_arguments)] // Lifecycle boundary combines the authenticated REST and media handles once.
async fn transport(
    peer: &RTCPeerConnection,
    api: &HostApi,
    req: &Snapshot,
    offer: &str,
    path: &str,
    codec: RTCRtpCodecCapability,
    display: Vec<Monitor>,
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
    let playback = if req.audio {
        Some(desktop_audio::attach(peer).await?)
    } else {
        None
    };
    let (tx, rx) = mpsc::channel(64);
    register_channels(
        peer,
        req.scope,
        exchange::Access::for_host(req.data)?,
        gate.clone(),
        tx,
    );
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
    let answer = desktop_answer(peer, offer).await?;
    if gate.stopped() {
        return Ok(());
    }
    let started = Instant::now();
    let mut approval = json!({"answer":answer});
    if req.restart_capable {
        approval["restartCapable"] = json!(true);
    }
    if req.audio {
        approval["audio"] = json!(true);
    }
    if req.monitors > 1 {
        approval["monitors"] = json!(req.monitors);
    }
    if req.data.any() {
        approval["data"] = json!(req.data);
    }
    let initial = api
        .update(path.into(), approval)
        .await
        .map_err(|_| "session approval no longer valid")?;
    if initial.monitor != 0
        || initial.ice_generation != 0
        || !reply_matches(req, &initial)
        || !gate.renew(started, initial.lease_ms)
        || gate.stopped()
    {
        return Err("session approval expired");
    }
    let mut seen = Vec::new();
    let max_index = u16::from(req.scope == Scope::Control) + u16::from(req.audio);
    add_candidates(peer, &mut seen, initial.candidates, max_index).await?;
    *gate.video.lock().unwrap() = initial.video;
    let audio = playback
        .map(|track| desktop_audio::Worker::start(track, gate.clone(), initial.audio_muted));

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
    let (frames, mut encoded) = mpsc::channel::<(Settings, Sample)>(1);
    let send_gate = gate.clone();
    let stream = tokio::spawn(async move {
        while let Some((settings, sample)) = encoded.recv().await {
            if !send_gate.current_frame(settings) {
                continue;
            }
            let delivered = matches!(
                timeout(Duration::from_millis(300), track.write_sample(&sample)).await,
                Ok(Ok(()))
            );
            // The old encoder or transport can retire while write_sample
            // is pending. Its result cannot publish the new monitor.
            if !send_gate.current_frame(settings) {
                continue;
            }
            if !delivered {
                send_gate.stop();
                break;
            }
            send_gate.shown.store(settings.monitor, Ordering::Release);
        }
    });
    let cap_gate = gate.clone();
    let capture = std::thread::Builder::new()
        .name("capture".into())
        .spawn(move || {
            let _on_exit = StopOnExit(&cap_gate);
            std::thread::scope(|scope| {
                let (raw, input_frames) = std::sync::mpsc::sync_channel(1);
                let encoder_gate = &cap_gate;
                let encoder = std::thread::Builder::new()
                    .name("h264".into())
                    .spawn_scoped(scope, move || {
                        let _on_exit = StopOnExit(encoder_gate);
                        encode_loop(encoder_gate, input_frames, frames, &refresh_frame)
                    })
                    .map_err(|_| "cannot start H.264 worker")?;
                let result = capture_loop(&display, &cap_gate, rx, &raw);
                cap_gate.stop();
                drop(raw);
                result.and(
                    encoder
                        .join()
                        .map_err(|_| "H.264 worker stopped unexpectedly")?,
                )
            })
        })
        .map_err(|_| "cannot start desktop capture")?;
    let mut batch = Vec::new();
    let mut generation = 0;
    let mut restart_answer = None;
    let result = loop {
        if gate.stopped() {
            break Ok(());
        }
        while restart_answer.is_none() && batch.len() < 8 {
            match ice_rx.try_recv() {
                Ok(c) => batch.push(c),
                Err(_) => break,
            }
        }
        let now = Instant::now();
        let mut payload = json!({"connected":restart_answer.is_none() && peer.connection_state() == RTCPeerConnectionState::Connected, "candidates":batch});
        if generation > 0 {
            payload["iceGeneration"] = json!(generation);
        }
        if let Some(sdp) = &restart_answer {
            payload["restartSdp"] = json!(sdp);
        }
        if req.media_version == 1
            && let Some(label) = match gate.encoder.load(Ordering::Acquire) {
                1 => Some("hardware"),
                2 => Some("software"),
                _ => None,
            }
        {
            payload["encoder"] = json!(label);
        }
        if req.monitors > 1 {
            payload["monitor"] = json!(gate.shown.load(Ordering::Acquire));
        }
        if audio
            .as_ref()
            .is_some_and(desktop_audio::Worker::unavailable)
        {
            payload["audioUnavailable"] = json!(true);
        }
        let reply = api.update(path.into(), payload).await;
        let mut delay_ms = 350;
        match reply {
            Ok(reply) if reply_matches(req, &reply) && !gate.stopped() => {
                batch.clear();
                restart_answer = None;
                if reply.ice_generation != generation {
                    gate.begin_restart(reply.ice_generation);
                    let Some(offer) = reply.offer.as_deref() else {
                        break Err("missing ICE restart offer");
                    };
                    if !initial.restart_capable
                        || !reply.restart_capable
                        || generation >= 3
                        || reply.ice_generation != generation + 1
                        || !only_desktop_offer(offer, req.scope, req.audio)
                        || !gate.extend_deadline(now, reply.lease_ms)
                    {
                        break Err("invalid ICE restart");
                    }
                    generation = reply.ice_generation;
                    seen.clear();
                    while ice_rx.try_recv().is_ok() {}
                    match desktop_answer(peer, offer).await {
                        Ok(sdp) => restart_answer = Some(sdp),
                        Err(err) => break Err(err),
                    }
                    continue;
                }
                if !gate.extend_deadline(now, reply.lease_ms) {
                    break Err("desktop authorization expired");
                }
                if let Some(worker) = &audio {
                    worker.set_muted(reply.audio_muted);
                }
                gate.monitor.store(reply.monitor, Ordering::Release);
                *gate.video.lock().unwrap() = reply.video;
                if let Err(err) = add_candidates(peer, &mut seen, reply.candidates, max_index).await
                {
                    break Err(err);
                }
                // Resume a suspended stream only with the renewed display,
                // encoder settings and playback mute policy installed.
                gate.authorized.store(true, Ordering::Release);
                if reply.phase == "active"
                    && gate.open()
                    && ice_rx.is_empty()
                    && reply.lease_ms.is_some_and(|ms| ms >= 4000)
                {
                    delay_ms = u64::from(reply.poll_after_ms.clamp(350, 1200));
                }
            }
            Err(ApiFailure::Temporary) => gate.suspend(),
            _ => break Err("desktop authorization ended"),
        }
        // Keep local cancellation and a new ICE disconnect responsive.
        let until = Instant::now() + Duration::from_millis(delay_ms);
        while !gate.stopped() && Instant::now() < until {
            sleep(
                until
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(100)),
            )
            .await;
            if delay_ms > 350 && (!gate.open() || !ice_rx.is_empty()) {
                break;
            }
        }
    };
    gate.stop();
    drop(audio);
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
        && req.data == reply.data
        && req.audio == reply.audio
        && req.direct_only == reply.direct_only
        && req.media_version == reply.media_version
        && reply.video.valid(req.media_version)
        && req.monitors == reply.monitors
        && (reply.monitor == 0 || reply.monitor < req.monitors)
        && matches!(reply.phase.as_str(), "connecting" | "active")
}

pub(crate) async fn add_candidates(
    peer: &RTCPeerConnection,
    seen: &mut Vec<Candidate>,
    incoming: Vec<Candidate>,
    max_index: u16,
) -> Result<(), &'static str> {
    if incoming.len() > 32 {
        return Err("ICE candidate limit exceeded");
    }
    for c in incoming {
        if c.candidate.len() > 512
            || !c.candidate.starts_with("candidate:")
            || c.index > max_index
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

struct StopOnExit<'a>(&'a Gate);
impl Drop for StopOnExit<'_> {
    fn drop(&mut self) {
        self.0.stop();
    }
}

struct RawFrame {
    settings: Settings,
    pixels: Arc<zeroize::Zeroizing<Vec<u8>>>,
    captured: Instant,
}

fn encode_loop(
    gate: &Gate,
    input: std::sync::mpsc::Receiver<RawFrame>,
    frames: mpsc::Sender<(Settings, Sample)>,
    refresh_frame: &AtomicBool,
) -> Result<(), &'static str> {
    let mut encoder = Video::new();
    while !gate.stopped() {
        let raw = match input.recv_timeout(Duration::from_millis(50)) {
            Ok(frame) => frame,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if !gate.open() {
                    encoder.reset();
                }
                continue;
            }
            Err(_) => break,
        };
        let current = || {
            gate.current_frame(raw.settings) && raw.captured.elapsed() < Duration::from_millis(250)
        };
        if frames.capacity() == 0 || !current() {
            continue;
        }
        // Recreate on coalesced PLI/FIR, including new parameter sets and IDR.
        if encoder.can_refresh() && refresh_frame.swap(false, Ordering::AcqRel) {
            encoder.reset();
        }
        let Some(mut bytes) = encoder
            .encode(raw.settings, &raw.pixels, current)
            .map_err(|_| "desktop H.264 unavailable")?
        else {
            continue;
        };
        if !current() {
            // Never send dependent frames after dropping an encoded reference.
            encoder.reset();
            continue;
        }
        gate.encoder
            .store(if encoder.hardware() { 1 } else { 2 }, Ordering::Release);
        let sample = Sample {
            data: std::mem::take(&mut *bytes).into(),
            duration: raw.settings.duration(),
            ..Default::default()
        };
        frames
            .try_send((raw.settings, sample))
            .map_err(|_| "encoded queue unavailable")?;
    }
    Ok(())
}

fn capture_loop(
    displays: &[Monitor],
    gate: &Gate,
    mut input: mpsc::Receiver<(u64, Input)>,
    frames: &std::sync::mpsc::SyncSender<RawFrame>,
) -> Result<(), &'static str> {
    let mut capture = None;
    let mut previous = None;
    let mut injector = Injector::default();
    let mut epoch = 0;
    let mut economy = false;
    let mut monitor = 0;
    while !gate.stopped() {
        super::session::require_default_desktop().map_err(|_| "desktop no longer interactive")?;
        let next_epoch = gate.epoch.load(Ordering::Acquire);
        let video = *gate.video.lock().unwrap();
        let requested = gate.monitor.load(Ordering::Acquire);
        if next_epoch != epoch || !gate.open() || monitor != requested {
            monitor = requested;
            injector.release();
            previous = None;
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
        // Only a resolution change needs a fresh DXGI frame. Updating rate
        // controls must not discard input events or reset the input epoch.
        if economy != (video.quality == Quality::Economy) {
            economy = !economy;
            previous = None;
            capture = None;
        }
        let tick = Instant::now();
        if capture.is_none() {
            capture = Some(
                DesktopCapture::open_approved(
                    *displays
                        .get(usize::from(monitor))
                        .ok_or("unapproved display")?,
                )
                .map_err(|_| "cannot open selected DXGI display")?,
            );
        }
        let cap = capture.as_mut().ok_or("capture unavailable")?;
        let rect = cap.geometry().map_err(|_| "capture display changed")?;
        let (w, h) = (
            (rect.right - rect.left) as usize,
            (rect.bottom - rect.top) as usize,
        );
        let size = if economy {
            scaled_size(w, h, 854, 480)
        } else {
            streaming_size(w, h)
        }
        .map_err(|_| "unsupported desktop dimensions")?;
        let mut drain_input = || -> Result<(), &'static str> {
            for _ in 0..32 {
                if !gate.open() {
                    break;
                }
                let Ok((generation, event)) = input.try_recv() else {
                    break;
                };
                if generation == epoch
                    && gate.epoch() == epoch
                    && gate.input_ready()
                    && gate.monitor.load(Ordering::Acquire) == monitor
                {
                    injector.apply(event, rect)?;
                }
            }
            Ok(())
        };
        drain_input()?;
        let settings = Settings {
            epoch,
            monitor,
            video,
            size,
        };
        if gate.current_frame(settings) {
            if let Some(frame) = cap
                .nv12(4, size)
                .map_err(|_| "desktop capture unavailable")?
            {
                previous = Some(Arc::new(frame));
            }
            if let Some(pixels) = &previous
                && gate.current_frame(settings)
            {
                let raw = RawFrame {
                    settings,
                    pixels: pixels.clone(),
                    captured: tick,
                };
                // Drop a raw frame when the driver is busy. Continue input
                // processing without queuing a backlog or dropping H.264 references.
                if let Err(std::sync::mpsc::TrySendError::Disconnected(_)) = frames.try_send(raw) {
                    return Err("H.264 worker unavailable");
                }
            }
        }
        while let Some(rest) = settings.duration().checked_sub(tick.elapsed()) {
            if !gate.open() {
                break;
            }
            std::thread::sleep(rest.min(Duration::from_millis(4)));
            drain_input()?;
        }
    }
    Ok(())
}

// Exercise the ordered input barrier with synthetic frames and no DXGI or
// input injection. Only the isolated browser fixture can publish this way.
#[cfg(test)]
impl Gate {
    pub(crate) fn request_test_monitor(&self, index: u8) {
        assert!(index < 2);
        self.monitor.store(index, Ordering::Release);
    }
    pub(crate) fn publish_test_monitor(&self, index: u8) {
        assert_eq!(self.monitor.load(Ordering::Acquire), index);
        self.shown.store(index, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restarted_channels_drain_old_messages_independently() {
        let gate = Gate::new(Arc::new(AtomicBool::new(false)));
        gate.link(true);
        assert!(gate.renew(Instant::now(), Some(6000)));
        let epoch = gate.epoch();
        gate.begin_restart(1);
        assert!(!gate.open() && gate.epoch() != epoch);
        assert!(gate.renew(Instant::now(), Some(6000)));
        assert!(!gate.input_ready() && !gate.data_ready());
        assert!(!gate.confirm_generation(br#"{"iceGeneration":2}"#, false));
        assert!(!gate.confirm_generation(br#"{"iceGeneration":1,"t":"release"}"#, true));
        assert!(gate.confirm_generation(br#"{"iceGeneration":1}"#, false));
        assert!(gate.input_ready() && !gate.data_ready());
        assert!(gate.confirm_generation(br#"{"iceGeneration":1}"#, true));
        assert!(gate.data_ready());
        gate.begin_restart(2);
        assert!(!gate.confirm_generation(br#"{"iceGeneration":1}"#, true));
        gate.stop();
        assert!(!gate.open());
    }
    #[test]
    fn input_resumes_only_after_published_frame_and_ordered_acknowledgement() {
        let gate = Gate::new(Arc::new(AtomicBool::new(false)));
        gate.link(true);
        assert!(gate.renew(Instant::now(), Some(6000)));
        assert!(gate.input_ready());
        for desired in [1, 0] {
            gate.monitor.store(desired, Ordering::Release);
            let ack = serde_json::to_vec(&json!({"monitor":desired})).unwrap();
            gate.confirm_screen(&ack);
            assert!(!gate.input_ready());
            gate.shown.store(desired, Ordering::Release);
            gate.confirm_screen(br#"{"monitor":2}"#);
            assert!(!gate.input_ready());
            gate.confirm_screen(&ack);
            assert!(gate.input_ready());
        }
    }
    #[test]
    fn a_failed_renewal_stops_all_access_and_invalidates_queued_input() {
        let gate = Gate::new(Arc::new(AtomicBool::new(false)));
        gate.link(true);
        assert!(gate.renew(Instant::now(), Some(2000)));
        let epoch = gate.epoch();
        gate.suspend();
        assert!(!gate.open());
        gate.link(true);
        assert!(!gate.open());
        assert!(gate.renew(Instant::now(), Some(2000)));
        assert!(gate.open());
        assert_ne!(epoch, gate.epoch());
        gate.stop();
        assert!(!gate.open());
    }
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

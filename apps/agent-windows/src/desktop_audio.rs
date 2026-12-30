//! Optional send-only Opus track sharing the desktop peer and its lease.
use crate::{audio::Loopback, desktop_peer::Gate};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{sync::mpsc, task::JoinHandle, time::timeout};
use webrtc::{
    api::media_engine::{MIME_TYPE_OPUS, MediaEngine},
    media::Sample,
    peer_connection::RTCPeerConnection,
    rtp_transceiver::{
        RTCRtpTransceiverInit,
        rtp_codec::{RTCRtpCodecCapability, RTCRtpCodecParameters, RTPCodecType},
        rtp_transceiver_direction::RTCRtpTransceiverDirection,
    },
    track::track_local::{TrackLocal, track_local_static_sample::TrackLocalStaticSample},
};

fn codec() -> RTCRtpCodecCapability {
    RTCRtpCodecCapability {
        mime_type: MIME_TYPE_OPUS.into(),
        clock_rate: 48_000,
        channels: 2,
        sdp_fmtp_line: "minptime=10;useinbandfec=1".into(),
        ..Default::default()
    }
}

pub(crate) fn register(engine: &mut MediaEngine) -> Result<(), &'static str> {
    engine
        .register_codec(
            RTCRtpCodecParameters {
                capability: codec(),
                payload_type: 111,
                ..Default::default()
            },
            RTPCodecType::Audio,
        )
        .map_err(|_| "Opus negotiation unavailable")
}

pub(crate) struct Track {
    pub(crate) samples: Arc<TrackLocalStaticSample>,
    feedback: JoinHandle<()>,
}
impl Drop for Track {
    fn drop(&mut self) {
        self.feedback.abort();
    }
}

pub(crate) async fn attach(peer: &RTCPeerConnection) -> Result<Track, &'static str> {
    let samples = Arc::new(TrackLocalStaticSample::new(
        codec(),
        "desktop-audio".into(),
        "playback".into(),
    ));
    let sender = peer
        .add_transceiver_from_track(
            samples.clone() as Arc<dyn TrackLocal + Send + Sync>,
            Some(RTCRtpTransceiverInit {
                direction: RTCRtpTransceiverDirection::Sendonly,
                send_encodings: vec![],
            }),
        )
        .await
        .map_err(|_| "cannot attach playback track")?
        .sender()
        .await;
    let feedback = tokio::spawn(async move {
        let mut buf = [0u8; 1500];
        while sender.read(&mut buf).await.is_ok() {}
    });
    Ok(Track { samples, feedback })
}

#[derive(Default)]
struct Control {
    // Odd means muted. Invalidate pending packets even after a fast mute/unmute.
    generation: AtomicU64,
    failed: AtomicBool,
}
impl Control {
    fn set_muted(&self, muted: bool) {
        if self.generation.load(Ordering::Acquire) % 2 != u64::from(muted) {
            self.generation.fetch_add(1, Ordering::AcqRel);
        }
    }
    fn active(&self, gate: &Gate) -> Option<(u64, u64)> {
        let generation = self.generation.load(Ordering::Acquire);
        let epoch = gate.epoch();
        (generation.is_multiple_of(2) && !self.failed.load(Ordering::Acquire) && gate.open())
            .then_some((epoch, generation))
    }
}

type Packet = ((u64, u64), Sample);
fn capture(gate: &Gate, control: &Control, tx: mpsc::Sender<Packet>) -> Result<(), &'static str> {
    while !gate.stopped() && !tx.is_closed() && !control.failed.load(Ordering::Acquire) {
        let Some(tag) = control.active(gate) else {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        };
        crate::session::require_default_desktop().map_err(|_| "playback session locked")?;
        if control.active(gate) != Some(tag) {
            continue;
        }
        let mut source = Loopback::open()?;
        while control.active(gate) == Some(tag) && !tx.is_closed() {
            crate::session::require_default_desktop().map_err(|_| "playback session locked")?;
            if let Some(bytes) = source.next()? {
                if control.active(gate) == Some(tag) {
                    // On backpressure drop a packet instead of delaying input or video.
                    let _ = tx.try_send((
                        tag,
                        Sample {
                            data: bytes.into(),
                            duration: Duration::from_millis(20),
                            ..Default::default()
                        },
                    ));
                }
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
    Ok(())
}

pub(crate) struct Worker {
    control: Arc<Control>,
    writer: JoinHandle<()>,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl Worker {
    pub(crate) fn start(track: Track, gate: Arc<Gate>, muted: bool) -> Self {
        let control = Arc::new(Control::default());
        control.set_muted(muted);
        let (tx, mut rx) = mpsc::channel::<Packet>(3);
        let input = control.clone();
        let capture_gate = gate.clone();
        let reader = std::thread::Builder::new()
            .name("playback".into())
            .spawn(move || {
                if capture(&capture_gate, &input, tx).is_err() {
                    input.failed.store(true, Ordering::Release);
                }
            })
            .ok();
        if reader.is_none() {
            control.failed.store(true, Ordering::Release);
        }
        let output = control.clone();
        let writer = tokio::spawn(async move {
            while let Some((tag, sample)) = rx.recv().await {
                if output.active(&gate) != Some(tag) {
                    continue;
                }
                if !matches!(
                    timeout(
                        Duration::from_millis(250),
                        track.samples.write_sample(&sample)
                    )
                    .await,
                    Ok(Ok(()))
                ) && output.active(&gate) == Some(tag)
                {
                    output.failed.store(true, Ordering::Release);
                    break;
                }
            }
        });
        Self {
            control,
            writer,
            reader,
        }
    }
    pub(crate) fn set_muted(&self, muted: bool) {
        self.control.set_muted(muted);
    }
    pub(crate) fn unavailable(&self) -> bool {
        self.control.failed.load(Ordering::Acquire)
            || self.reader.as_ref().is_none_or(|r| r.is_finished())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.control.failed.store(true, Ordering::Release);
        self.writer.abort();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disconnected_muted_and_expired_audio_cannot_reuse_a_packet() {
        let control = Control::default();
        let gate = Gate::new(Arc::new(AtomicBool::new(false)));
        assert_eq!(control.active(&gate), None);
        gate.link(true);
        assert_eq!(control.active(&gate), None);
        assert!(gate.renew(std::time::Instant::now(), Some(1000)));
        let initial = control.active(&gate).unwrap();
        control.set_muted(true);
        assert_eq!(control.active(&gate), None);
        control.set_muted(false);
        assert_ne!(control.active(&gate), Some(initial));
        let current = control.active(&gate).unwrap();
        gate.link(false);
        assert_eq!(control.active(&gate), None);
        gate.link(true);
        assert_ne!(control.active(&gate), Some(current));
        gate.stop();
        assert_eq!(control.active(&gate), None);
    }
}

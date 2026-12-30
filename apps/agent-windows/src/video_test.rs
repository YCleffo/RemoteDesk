//! Synthetic desktop transport interoperability fixture. No capture or input injection.
use crate::{
    desktop_host::{Quality, Scope, VideoOptions},
    desktop_input::Input,
    desktop_peer::{Gate, h264_codec, only_desktop_offer, register_channels},
    desktop_video::{Settings, Video},
};
use std::{
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout};
use webrtc::{
    api::APIBuilder,
    media::Sample,
    peer_connection::{
        configuration::RTCConfiguration, peer_connection_state::RTCPeerConnectionState,
    },
    rtp_transceiver::{
        RTCRtpTransceiverInit, rtp_transceiver_direction::RTCRtpTransceiverDirection,
    },
    track::track_local::{TrackLocal, track_local_static_sample::TrackLocalStaticSample},
};

fn annex_b(data: &[u8]) -> bool {
    data.starts_with(&[0, 0, 1]) || data.starts_with(&[0, 0, 0, 1])
}
#[test]
#[ignore = "requires the isolated Chromium video fixture"]
fn browser_native_video() {
    fixture(false);
}

#[test]
#[ignore = "requires Chromium with a temporary exchange directory"]
fn browser_native_exchange() {
    fixture(true);
}

// Test-only preferences cross the same isolated directory as the generated
// SDP. No system screen, audio device, input injection or OS clipboard.
#[derive(serde::Deserialize)]
struct Selection {
    #[serde(flatten)]
    video: VideoOptions,
    #[serde(default)]
    monitor: u8,
}

struct Pattern {
    selection: Selection,
    version: u32,
    published: u32,
    tick: usize,
    pixels: Vec<u8>,
    encoder: Video,
}

impl Pattern {
    fn new() -> Self {
        Self {
            selection: Selection {
                video: VideoOptions::default(),
                monitor: 0,
            },
            version: 0,
            published: 0,
            tick: 0,
            pixels: Vec::new(),
            encoder: Video::new(),
        }
    }

    fn sample(&mut self, dir: &std::path::Path, gate: &Gate) -> Option<Sample> {
        if let Ok(next) = std::fs::read(dir.join(format!("options-{}", self.version + 1))) {
            assert!(next.len() <= 256);
            self.selection = serde_json::from_slice(&next).unwrap();
            assert!(self.selection.video.valid(1));
            gate.request_test_monitor(self.selection.monitor);
            self.version += 1;
        }
        if self.version == 0 {
            return None;
        }
        let Selection { video, monitor } = self.selection;
        let (width, height) = if monitor == 0 {
            (1920, 1080)
        } else {
            (960, 540)
        };
        let (width, height) = if video.quality == Quality::Economy {
            super::capture::scaled_size(width, height, 854, 480)
        } else {
            super::capture::streaming_size(width, height)
        }
        .unwrap();
        let settings = Settings {
            epoch: gate.epoch(),
            monitor,
            video,
            size: (width, height),
        };
        let plane = width * height;
        self.pixels.resize(plane * 3 / 2, 128);
        self.pixels[plane..].fill(128);
        let x = (self.tick * 19) % (width - 96);
        for row in self.pixels[..plane].chunks_exact_mut(width) {
            row.fill(if monitor == 0 { 36 } else { 70 });
            row[x..x + 96].fill(210);
        }
        self.tick += 1;
        let bytes = self
            .encoder
            .encode(settings, &self.pixels, || gate.open())
            .unwrap()?;
        assert!(annex_b(&bytes));
        Some(Sample {
            data: bytes.to_vec().into(),
            duration: settings.duration(),
            ..Default::default()
        })
    }

    fn published(&mut self, dir: &std::path::Path, gate: &Gate) {
        if self.version == self.published {
            return;
        }
        let monitor = self.selection.monitor;
        gate.publish_test_monitor(monitor);
        let encoder = if self.encoder.hardware() {
            "hardware"
        } else {
            "software"
        };
        if self.selection.video.software {
            assert_eq!(encoder, "software");
        }
        let report = serde_json::json!({"monitor":monitor,"encoder":encoder});
        std::fs::write(dir.join("published.tmp"), report.to_string()).unwrap();
        std::fs::rename(
            dir.join("published.tmp"),
            dir.join(format!("published-{}", self.version)),
        )
        .unwrap();
        self.published = self.version;
    }
}

fn fixture(exchange: bool) {
    let dir = std::path::PathBuf::from(
        std::env::var_os("REMOTEDESK_BROWSER_PEER_DIR")
            .expect("use scripts/test-browser-native.ps1 -Video"),
    );
    assert!(dir.is_dir());
    // Encode only generated patterns. Bound the total fixture payload.
    let mut samples = Vec::new();
    let mut size = 0usize;
    let consume = |sample: &[u8]| -> Result<(), Box<dyn std::error::Error>> {
        if !annex_b(sample) {
            return Err("expected Annex B H.264 sample".into());
        }
        size += sample.len();
        if samples.len() >= 30 || size > 4 * 1024 * 1024 {
            return Err("synthetic video fixture exceeded limit".into());
        }
        samples.push(sample.to_vec());
        Ok(())
    };
    if !exchange {
        if std::env::var_os("REMOTEDESK_FIXTURE_HARDWARE").as_deref()
            == Some(std::ffi::OsStr::new("1"))
        {
            super::hardware_bench::synthetic(consume).unwrap();
        } else {
            super::encode_bench::synthetic(consume).unwrap();
        }
        assert_eq!(samples.len(), 30);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (mut engine, codec) = h264_codec();
        if exchange {
            super::desktop_audio::register(&mut engine).unwrap();
        }
        let peer = APIBuilder::new()
            .with_media_engine(engine)
            .with_setting_engine(super::desktop_peer::desktop_settings())
            .build()
            .new_peer_connection(RTCConfiguration {
                bundle_policy:
                    webrtc::peer_connection::policy::bundle_policy::RTCBundlePolicy::MaxBundle,
                ..Default::default()
            })
            .await
            .unwrap();
        let gate = Arc::new(Gate::new(Arc::new(AtomicBool::new(false))));
        let (tx, mut input) = mpsc::channel(64);
        let data = exchange.then(|| super::exchange::Access::fixture(&dir));
        register_channels(&peer, Scope::Control, data, gate.clone(), tx);
        let track = Arc::new(TrackLocalStaticSample::new(
            codec,
            "synthetic".into(),
            "remotedesk-test".into(),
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
            .unwrap()
            .sender()
            .await;
        let audio = if exchange {
            Some(super::desktop_audio::attach(&peer).await.unwrap())
        } else {
            None
        };
        let rtcp = tokio::spawn(async move {
            let mut buf = [0u8; 1500];
            while sender.read(&mut buf).await.is_ok() {}
        });
        std::fs::write(dir.join("ready"), b"ready").unwrap();
        let result = timeout(
            Duration::from_secs(if exchange { 120 } else { 30 }),
            async {
                let offer = loop {
                    match std::fs::read_to_string(dir.join("offer.sdp")) {
                        Ok(value) => break value,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            sleep(Duration::from_millis(100)).await
                        }
                        Err(e) => panic!("fixture read failed: {e}"),
                    }
                };
                assert!(offer.len() <= 7000);
                assert!(only_desktop_offer(&offer, Scope::Control, exchange));
                assert!(!only_desktop_offer(&offer, Scope::View, exchange));
                let answer = super::peer::answer(&peer, offer).await.unwrap();
                assert!(answer.len() <= 7000);
                assert!(answer.lines().any(|l| l == "a=sendonly"));
                std::fs::write(dir.join("answer.tmp"), answer).unwrap();
                std::fs::rename(dir.join("answer.tmp"), dir.join("answer.sdp")).unwrap();
                while peer.connection_state() != RTCPeerConnectionState::Connected {
                    assert!(!matches!(
                        peer.connection_state(),
                        RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed
                    ));
                    sleep(Duration::from_millis(50)).await;
                }
                assert!(gate.renew(Instant::now(), Some(6000)));
                gate.link(true);
                if exchange {
                    assert!(!only_desktop_offer(
                        &std::fs::read_to_string(dir.join("offer.sdp")).unwrap(),
                        Scope::Control,
                        false
                    ));
                    let playback = audio.unwrap();
                    let sending = gate.clone();
                    let audio_task = tokio::spawn(async move {
                        let mut encoder = super::audio::Encoder::new().unwrap();
                        while sending.open() {
                            let packet = encoder.encode(&[0; 1920]).unwrap();
                            if playback
                                .samples
                                .write_sample(&Sample {
                                    data: packet.into(),
                                    duration: Duration::from_millis(20),
                                    ..Default::default()
                                })
                                .await
                                .is_err()
                            {
                                break;
                            }
                            sleep(Duration::from_millis(20)).await;
                        }
                    });
                    let mut expected = [
                        "ControlLeft",
                        "KeyC",
                        "ControlRight",
                        "KeyV",
                        "ControlLeft",
                        "KeyZ",
                        "ShiftLeft",
                        "ArrowRight",
                        "AltLeft",
                        "Tab",
                        "MetaLeft",
                        "KeyE",
                        "F12",
                        "Numpad1",
                        "NumpadEnter",
                        "Enter",
                    ]
                    .into_iter();
                    let mut held = std::collections::BTreeSet::new();
                    let mut keys_ok = false;
                    let mut text_ok = false;
                    let mut pattern = Pattern::new();
                    loop {
                        if dir.join("decoded").exists() {
                            break;
                        }
                        if !gate.renew(Instant::now(), Some(6000)) || gate.stopped() {
                            break;
                        }
                        while let Ok((_, event)) = input.try_recv() {
                            match event {
                                Input::Key { code, down: true } => {
                                    assert_eq!(Some(code.as_str()), expected.next());
                                    held.insert(code);
                                }
                                Input::Key { code, down: false } => {
                                    assert!(held.remove(&code));
                                }
                                Input::Release {} => held.clear(),
                                Input::Text { text } => {
                                    text_ok = text == "Привет Windows";
                                }
                                _ => {}
                            }
                        }
                        if !keys_ok && expected.len() == 0 && held.is_empty() && text_ok {
                            keys_ok = true;
                            std::fs::write(dir.join("keys-ok"), "ok").unwrap();
                        }
                        let Some(sample) = pattern.sample(&dir, &gate) else {
                            sleep(Duration::from_millis(5)).await;
                            continue;
                        };
                        if track.write_sample(&sample).await.is_err() {
                            break;
                        }
                        pattern.published(&dir, &gate);
                        sleep(sample.duration).await;
                    }
                    gate.stop();
                    audio_task.await.unwrap();
                    assert!(keys_ok);
                    return;
                }
                // Like the host's signaling loop, renew the fixture lease while
                // the peer is connected. WebView2 may open SCTP more than six
                // seconds after DTLS, even on loopback. Never extend an expired
                // lease or accept input after the transport goes away.
                loop {
                    assert_eq!(peer.connection_state(), RTCPeerConnectionState::Connected);
                    assert!(gate.renew(Instant::now(), Some(6000)) && gate.open());
                    if let Ok(event) = timeout(Duration::from_millis(350), input.recv()).await {
                        assert!(matches!(event, Some((0, Input::Release {}))));
                        break;
                    }
                }
                std::fs::write(dir.join("input-received"), b"ok").unwrap();
                if std::env::var("REMOTEDESK_FIXTURE_RESTART").as_deref() == Ok("1") {
                    let path = dir.join("restart.sdp");
                    while !path.exists() {
                        sleep(Duration::from_millis(50)).await;
                    }
                    let offer = std::fs::read_to_string(path).unwrap();
                    assert!(only_desktop_offer(&offer, Scope::Control, false));
                    gate.begin_restart(1);
                    let mut candidates = Vec::new();
                    let sdp = offer
                        .lines()
                        .filter(|line| {
                            if let Some(candidate) = line.strip_prefix("a=candidate:") {
                                candidates.push(super::desktop_host::Candidate {
                                    candidate: format!("candidate:{candidate}"),
                                    sdp_mid: "0".into(),
                                    index: 0,
                                });
                                return false;
                            }
                            *line != "a=end-of-candidates"
                        })
                        .collect::<Vec<_>>()
                        .join("\r\n")
                        + "\r\n";
                    super::desktop_peer::desktop_answer(&peer, &sdp)
                        .await
                        .unwrap();
                    let mut gathered = peer.gathering_complete_promise().await;
                    let _ = gathered.recv().await;
                    let answer = peer.local_description().await.unwrap().sdp;
                    assert!(answer.contains("a=candidate:") && answer.len() <= 7000);
                    std::fs::write(dir.join("restart.tmp"), answer).unwrap();
                    std::fs::rename(dir.join("restart.tmp"), dir.join("restarted.sdp")).unwrap();
                    super::desktop_peer::add_candidates(&peer, &mut Vec::new(), candidates, 1)
                        .await
                        .unwrap();
                    loop {
                        assert_ne!(peer.connection_state(), RTCPeerConnectionState::Failed);
                        assert!(gate.renew(Instant::now(), Some(6000)));
                        if let Ok(Some((epoch, event))) =
                            timeout(Duration::from_millis(200), input.recv()).await
                            && epoch == gate.epoch()
                        {
                            assert!(matches!(event, Input::Release {}));
                            break;
                        }
                    }
                    std::fs::write(dir.join("recovered"), b"ok").unwrap();
                }
                // Send the finite pattern after the browser and host have both opened
                // the transport, giving the receiving video pipeline time to bind.
                sleep(Duration::from_millis(250)).await;
                for sample in samples {
                    track
                        .write_sample(&Sample {
                            data: sample.into(),
                            duration: Duration::from_nanos(1_000_000_000 / 30),
                            ..Default::default()
                        })
                        .await
                        .unwrap();
                    sleep(Duration::from_millis(34)).await;
                }
                while !dir.join("decoded").exists() {
                    sleep(Duration::from_millis(50)).await;
                }
            },
        )
        .await;
        gate.stop();
        rtcp.abort();
        peer.close().await.unwrap();
        assert!(result.is_ok(), "synthetic video fixture timed out");
    });
}

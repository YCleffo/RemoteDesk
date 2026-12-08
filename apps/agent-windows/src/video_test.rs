//! Synthetic desktop transport interoperability fixture. No capture or input injection.
use crate::{
    desktop_host::Scope,
    desktop_input::Input,
    desktop_peer::{Gate, h264_codec, only_desktop_offer, register_input},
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
    let dir = std::path::PathBuf::from(
        std::env::var_os("REMOTEDESK_BROWSER_PEER_DIR")
            .expect("use scripts/test-browser-native.ps1 -Video"),
    );
    assert!(dir.is_dir());
    // Encode only generated patterns. Bound the total fixture payload.
    let mut samples = Vec::new();
    let mut size = 0usize;
    super::encode_bench::synthetic(|sample| {
        if !annex_b(sample) {
            return Err("expected Annex B H.264 sample".into());
        }
        size += sample.len();
        if samples.len() >= 30 || size > 4 * 1024 * 1024 {
            return Err("synthetic video fixture exceeded limit".into());
        }
        samples.push(sample.to_vec());
        Ok(())
    })
    .unwrap();
    assert_eq!(samples.len(), 30);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (engine, codec) = h264_codec();
        let peer = APIBuilder::new()
            .with_media_engine(engine)
            .build()
            .new_peer_connection(RTCConfiguration::default())
            .await
            .unwrap();
        let gate = Arc::new(Gate::new(Arc::new(AtomicBool::new(false))));
        let (tx, mut input) = mpsc::channel(4);
        register_input(&peer, Scope::Control, gate.clone(), tx);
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
        let rtcp = tokio::spawn(async move {
            let mut buf = [0u8; 1500];
            while sender.read(&mut buf).await.is_ok() {}
        });
        std::fs::write(dir.join("ready"), b"ready").unwrap();
        let result = timeout(Duration::from_secs(30), async {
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
            assert!(only_desktop_offer(&offer, Scope::Control));
            assert!(!only_desktop_offer(&offer, Scope::View));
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
            assert!(matches!(input.recv().await, Some((0, Input::Release {}))));
            std::fs::write(dir.join("input-received"), b"ok").unwrap();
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
        })
        .await;
        rtcp.abort();
        peer.close().await.unwrap();
        assert!(result.is_ok(), "synthetic video fixture timed out");
    });
}

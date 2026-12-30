//! Bounded diagnostic peer; no media, input or general-purpose channel.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{sync::mpsc, time::timeout};
use webrtc::{
    api::APIBuilder,
    data_channel::{RTCDataChannel, data_channel_message::DataChannelMessage},
    peer_connection::{
        RTCPeerConnection, configuration::RTCConfiguration,
        sdp::session_description::RTCSessionDescription,
    },
};

const PROBE: &str = "remotedesk-network-probe-v1";
const ACK: &str = "remotedesk-network-probe-ack-v1";
pub const CHANNEL: &str = "diagnostic";
const DEADLINE: Duration = Duration::from_secs(12);

pub async fn create() -> Result<RTCPeerConnection, String> {
    APIBuilder::new()
        .build()
        .new_peer_connection(RTCConfiguration::default())
        .await
        .map_err(|_| "cannot create diagnostic peer".into())
}

pub fn responder(peer: &RTCPeerConnection) -> mpsc::Receiver<()> {
    let (sent, received) = mpsc::channel(1);
    let answered = Arc::new(AtomicBool::new(false));
    peer.on_data_channel(Box::new(move |channel: Arc<RTCDataChannel>| {
        let sent = sent.clone();
        let answered = answered.clone();
        Box::pin(async move {
            if channel.label() != CHANNEL {
                let _ = channel.close().await;
                return;
            }
            let weak = Arc::downgrade(&channel);
            channel.on_message(Box::new(move |msg: DataChannelMessage| {
                let weak = weak.clone();
                let sent = sent.clone();
                let answered = answered.clone();
                Box::pin(async move {
                    if !msg.is_string
                        || msg.data.as_ref() != PROBE.as_bytes()
                        || answered.swap(true, Ordering::AcqRel)
                    {
                        return;
                    }
                    if let Some(channel) = weak.upgrade()
                        && channel.send_text(ACK).await.is_ok()
                    {
                        let _ = sent.try_send(());
                    }
                })
            }));
        })
    }));
    received
}

pub async fn answer(peer: &RTCPeerConnection, offer: String) -> Result<String, String> {
    timeout(DEADLINE, async {
        let description = RTCSessionDescription::offer(offer).map_err(|_| "invalid SDP offer")?;
        peer.set_remote_description(description)
            .await
            .map_err(|_| "offer not accepted")?;
        let answer = peer
            .create_answer(None)
            .await
            .map_err(|_| "cannot create answer")?;
        let mut gathered = peer.gathering_complete_promise().await;
        peer.set_local_description(answer)
            .await
            .map_err(|_| "answer not accepted")?;
        let _ = gathered.recv().await;
        peer.local_description()
            .await
            .map(|d| d.sdp)
            .ok_or("answer unavailable")
    })
    .await
    .map_err(|_| "ICE gathering timed out".to_string())?
    .map_err(str::to_owned)
}

pub fn validate_offer(sdp: &str) -> Result<(), String> {
    if sdp.len() > 7000 {
        return Err("diagnostic offer too large".into());
    }
    let mut media = sdp.lines().filter(|line| line.starts_with("m="));
    let fields: Vec<_> = media
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    if fields.len() != 4
        || fields[0] != "m=application"
        || fields[1].parse::<u16>().ok().filter(|p| *p != 0).is_none()
        || fields[2] != "UDP/DTLS/SCTP"
        || fields[3] != "webrtc-datachannel"
        || media.next().is_some()
        || !sdp.lines().any(|line| line == "a=sctp-port:5000")
    {
        return Err("only a single diagnostic data channel is accepted".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::Notify;

    fn watch_channel_close(channel: &RTCDataChannel, closed: &Arc<Notify>) {
        let closed = Arc::clone(closed);
        channel.on_close(Box::new(move || {
            let closed = Arc::clone(&closed);
            Box::pin(async move { closed.notify_one() })
        }));
    }

    #[test]
    fn rejects_media_and_extra_descriptions() {
        let sdp = "v=0\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\na=sctp-port:5000\r\n";
        assert!(validate_offer(sdp).is_ok());
        assert!(validate_offer(&sdp.replace("m=application", "m=video")).is_err());
        assert!(validate_offer(&format!("{sdp}m=audio 9 UDP/TLS/RTP/SAVPF 111\r\n")).is_err());
        assert!(validate_offer(&sdp.replace("5000", "9999")).is_err());
    }
    async fn connect(a: &RTCPeerConnection, b: &RTCPeerConnection) {
        let offer = a.create_offer(None).await.unwrap();
        let mut gathered = a.gathering_complete_promise().await;
        a.set_local_description(offer).await.unwrap();
        let _ = gathered.recv().await;
        let sdp = answer(b, a.local_description().await.unwrap().sdp)
            .await
            .unwrap();
        a.set_remote_description(RTCSessionDescription::answer(sdp).unwrap())
            .await
            .unwrap();
    }

    // Transport-level denial is independent of the viewer and SDP checks.
    // Only in-memory peers are involved, with no desktop, input or file access.
    #[test]
    fn view_only_input_and_ungranted_file_channels_are_closed() {
        use crate::{
            desktop_host::Scope,
            desktop_peer::{Gate, register_channels},
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            for (scope, label) in [
                (Scope::View, "desktop-input-v1"),
                (Scope::Control, crate::exchange::LABEL),
            ] {
                let viewer = create().await.unwrap();
                let host = create().await.unwrap();
                let (input, mut events) = mpsc::channel(1);
                let gate = Arc::new(Gate::new(Arc::new(AtomicBool::new(false))));
                register_channels(&host, scope, None, gate, input);
                let channel = viewer.create_data_channel(label, None).await.unwrap();
                let closed = Arc::new(Notify::new());
                watch_channel_close(&channel, &closed);
                let result = timeout(DEADLINE, async {
                    connect(&viewer, &host).await;
                    closed.notified().await;
                })
                .await;
                let (client, server) = timeout(DEADLINE, async {
                    tokio::join!(viewer.close(), host.close())
                })
                .await
                .expect("peer shutdown timed out");
                client.unwrap();
                server.unwrap();
                result.expect("a refused channel should be closed by the host");
                assert!(events.try_recv().is_err());
            }
        });
    }

    #[test]
    fn native_data_channel_roundtrip() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let a = create().await.unwrap();
            let b = create().await.unwrap();
            let mut responded = responder(&b);
            let d = a.create_data_channel(CHANNEL, None).await.unwrap();
            let (channel_tx, mut channel_rx) = mpsc::channel(1);
            b.sctp().on_data_channel_opened(Box::new(move |channel| {
                let _ = channel_tx.try_send(channel);
                Box::pin(async {})
            }));
            let (ack_tx, mut ack_rx) = mpsc::channel(1);
            d.on_message(Box::new(move |msg| {
                let tx = ack_tx.clone();
                Box::pin(async move {
                    if msg.is_string && msg.data.as_ref() == ACK.as_bytes() {
                        let _ = tx.try_send(());
                    }
                })
            }));
            let weak = Arc::downgrade(&d);
            d.on_open(Box::new(move || {
                Box::pin(async move {
                    if let Some(d) = weak.upgrade() {
                        let _ = d.send_text(PROBE).await;
                    }
                })
            }));
            let result = timeout(DEADLINE, async {
                connect(&a, &b).await;
                assert_eq!(ack_rx.recv().await, Some(()));
                assert_eq!(responded.recv().await, Some(()));

                // Finish the channel reset on both peers while SCTP is still running.
                let remote = channel_rx
                    .recv()
                    .await
                    .expect("remote channel did not open");
                let local_closed = Arc::new(Notify::new());
                let remote_closed = Arc::new(Notify::new());
                watch_channel_close(&d, &local_closed);
                watch_channel_close(&remote, &remote_closed);
                d.close().await?;
                tokio::join!(local_closed.notified(), remote_closed.notified());
                Ok::<_, webrtc::Error>(())
            })
            .await;
            let peers_closed =
                timeout(DEADLINE, async { (a.close().await, b.close().await) }).await;
            result
                .expect("native WebRTC roundtrip or channel shutdown timed out")
                .expect("could not close the diagnostic data channel");
            let (a_closed, b_closed) = peers_closed.expect("peer shutdown timed out");
            a_closed.expect("could not close the initiating peer");
            b_closed.expect("could not close the responding peer");
        });
    }

    #[test]
    #[ignore = "requires the isolated browser test fixture"]
    fn browser_native_interop() {
        let dir = std::path::PathBuf::from(
            std::env::var_os("REMOTEDESK_BROWSER_PEER_DIR")
                .expect("use scripts/test-browser-native.ps1"),
        );
        assert!(dir.is_dir());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let b = create().await.unwrap();
            let mut responded = responder(&b);
            std::fs::write(dir.join("ready"), b"ready").unwrap();
            let result = timeout(Duration::from_secs(30), async {
                let offer = loop {
                    match std::fs::read_to_string(dir.join("offer.sdp")) {
                        Ok(offer) => break offer,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                            tokio::time::sleep(Duration::from_millis(100)).await
                        }
                        Err(err) => panic!("fixture read failed: {err}"),
                    }
                };
                validate_offer(&offer).unwrap();
                let sdp = answer(&b, offer).await.unwrap();
                assert!(sdp.len() <= 7000);
                std::fs::write(dir.join("answer.tmp"), sdp).unwrap();
                std::fs::rename(dir.join("answer.tmp"), dir.join("answer.sdp")).unwrap();
                assert_eq!(responded.recv().await, Some(()));
                tokio::time::sleep(Duration::from_millis(300)).await;
            })
            .await;
            b.close().await.unwrap();
            assert!(result.is_ok(), "browser interop timed out");
        });
    }
}

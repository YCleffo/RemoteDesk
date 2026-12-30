use super::{Access, MAX_PACKET, Session};
use crate::desktop_peer::Gate;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{RecvTimeoutError, sync_channel},
    },
    time::Duration,
};
use tokio::time::{sleep, timeout};
use webrtc::data_channel::RTCDataChannel;

pub fn attach(channel: Arc<RTCDataChannel>, gate: Arc<Gate>, access: Access) {
    let (tx, rx) = sync_channel::<(u64, Vec<u8>)>(8);
    let closed = Arc::new(AtomicBool::new(false));
    let stop = closed.clone();
    channel.on_close(Box::new(move || {
        stop.store(true, Ordering::Release);
        Box::pin(async {})
    }));
    let input = gate.clone();
    channel.on_message(Box::new(move |msg| {
        let epoch = input.epoch();
        if msg.is_string {
            if !input.confirm_generation(&msg.data, true) {
                input.stop();
            }
        } else if msg.data.len() > MAX_PACKET
            || (input.data_ready() && tx.try_send((epoch, msg.data.to_vec())).is_err())
        {
            input.stop();
        }
        Box::pin(async {})
    }));
    // File and clipboard calls must never block the peer runtime, input or video.
    // The runtime joins its blocking workers at shutdown. The gate closes first.
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let mut session = Session::new(access.rights, access.root);
        let mut epoch = gate.epoch();
        while !closed.load(Ordering::Acquire) && !gate.stopped() {
            session.expire();
            if epoch != gate.epoch() || !gate.open() {
                session.suspended();
                epoch = gate.epoch();
            }
            let (generation, bytes) = match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(item) => item,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            if epoch != gate.epoch() {
                session.suspended();
                epoch = gate.epoch();
            }
            let authorized = || {
                !closed.load(Ordering::Acquire) && generation == gate.epoch() && gate.data_ready()
            };
            if !authorized() {
                continue;
            }
            let Some(reply) = session.packet(&bytes, authorized) else {
                gate.stop();
                break;
            };
            if !authorized() {
                continue;
            }
            let sent = runtime.block_on(async {
                timeout(Duration::from_secs(3), async {
                    while channel.buffered_amount().await >= 4 * MAX_PACKET {
                        if !authorized() {
                            return false;
                        }
                        sleep(Duration::from_millis(5)).await;
                    }
                    authorized() && channel.send(&reply.into()).await.is_ok()
                })
                .await
                .unwrap_or(false)
            });
            if !sent && authorized() {
                gate.stop();
                break;
            }
        }
    });
}

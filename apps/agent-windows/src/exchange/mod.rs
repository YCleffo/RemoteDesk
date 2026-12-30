//! One consent-bound, ordered data channel per control session. Only the peer
//! transport owns the RTC handles. Files never enter HTTP signaling.
mod clipboard;
mod image;
mod storage;
#[cfg(test)]
mod tests;
mod transfer;
mod transport;
mod win_clipboard;

use crate::desktop_host::DataRights;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use transfer::{MAX_SESSION, Transfer};
pub use transport::attach;

pub const LABEL: &str = "desktop-data-v1";
const CHUNK: usize = 12 * 1024;
const MAX_PACKET: usize = 16 * 1024;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u32,
    command: Command,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
enum Command {
    Clipboard {
        request: clipboard::Action,
    },
    List {
        path: Vec<String>,
        offset: usize,
    },
    Mkdir {
        path: Vec<String>,
    },
    Upload {
        path: Vec<String>,
        transfer: String,
        size: u64,
        source: String,
        replace: Option<String>,
    },
    Download {
        path: Vec<String>,
        transfer: String,
        source: String,
    },
    Write {
        transfer: String,
        offset: u64,
    },
    Read {
        transfer: String,
        offset: u64,
    },
    Resume {
        transfer: String,
        source: String,
        offset: u64,
        digest: String,
    },
    Finish {
        transfer: String,
        digest: String,
    },
    Cancel {
        transfer: String,
    },
}

#[derive(Clone)]
pub struct Access {
    rights: DataRights,
    root: PathBuf,
}
impl Access {
    #[cfg(test)]
    pub fn fixture(root: &std::path::Path) -> Self {
        Self {
            root: tests::fixture_profile(root),
            rights: DataRights {
                list: true,
                read: true,
                write: true,
                folders: true,
                replace: true,
                clipboard: true,
            },
        }
    }
    pub fn for_host(rights: DataRights) -> Result<Option<Self>> {
        if !rights.any() {
            return Ok(None);
        }
        Ok(Some(Self {
            rights,
            root: storage::profile()?,
        }))
    }
}

// Only the last receipt is retained. It lets the viewer recover a lost
// finish acknowledgement without writing or replacing the file twice.
struct Receipt {
    id: String,
    source: String,
    size: u64,
    digest: String,
    sent_to_host: bool,
    replacement: bool,
    at: Instant,
}

struct Session {
    receipt: Option<Receipt>,
    store: win_clipboard::Store,
    clipboard: Option<clipboard::Buffer>,
    rights: DataRights,
    root: PathBuf,
    active: Option<Transfer>,
    remaining: u64,
    operations: u32,
}

impl Session {
    fn new(rights: DataRights, root: PathBuf) -> Self {
        Self {
            #[cfg(not(test))]
            store: win_clipboard::Store::default(),
            #[cfg(test)]
            store: win_clipboard::Store::isolated(),
            receipt: None,
            clipboard: None,
            rights,
            root,
            active: None,
            remaining: MAX_SESSION,
            operations: 0,
        }
    }
    fn expire(&mut self) {
        if self
            .receipt
            .as_ref()
            .is_some_and(|r| r.at.elapsed() >= Duration::from_secs(90))
        {
            self.receipt = None;
        }
        if self
            .clipboard
            .as_ref()
            .is_some_and(clipboard::Buffer::stale)
        {
            self.clipboard = None;
        }
        if self.active.as_ref().is_some_and(Transfer::stale) {
            self.active = None;
        }
    }
    fn suspended(&mut self) {
        self.clipboard = None;
        if let Some(active) = &mut self.active {
            active.suspended = true;
        }
    }
    fn start(&self, id: &str, source: &str) -> Result<()> {
        if self.active.is_some() {
            return Err("busy");
        }
        if !crate::desktop_host::uuid(id) || source.is_empty() || source.len() > 128 {
            return Err("invalid_request");
        }
        Ok(())
    }
    fn current(&mut self, id: &str) -> Result<&mut Transfer> {
        let t = self
            .active
            .as_mut()
            .filter(|t| t.id == id)
            .ok_or("transfer_missing")?;
        if !self.rights.list
            || (t.needs_replace() && !self.rights.replace)
            || (if t.upload_active() {
                !self.rights.write
            } else {
                !self.rights.read
            })
        {
            return Err("denied");
        }
        Ok(t)
    }

    fn last_receipt(&self, id: &str, digest: &str) -> Result<Option<&Receipt>> {
        let Some(r) = self
            .receipt
            .as_ref()
            .filter(|r| r.id == id && self.active.is_none())
        else {
            return Ok(None);
        };
        if !self.rights.list
            || (r.replacement && !self.rights.replace)
            || (r.sent_to_host && !self.rights.write)
            || (!r.sent_to_host && !self.rights.read)
        {
            return Err("denied");
        }
        if r.digest != digest {
            return Err("integrity");
        }
        Ok(Some(r))
    }

    fn execute(
        &mut self,
        command: Command,
        bytes: &[u8],
        authorized: impl Fn() -> bool,
    ) -> Result<(Value, Vec<u8>)> {
        if !authorized() {
            return Err("denied");
        }
        self.expire();
        if !matches!(
            command,
            Command::Read { .. } | Command::Write { .. } | Command::Cancel { .. }
        ) {
            self.operations += 1;
            if self.operations > 4096 {
                return Err("quota");
            }
        }
        if let Command::Clipboard { request } = command {
            return self.clipboard_action(request, bytes, authorized);
        }
        if !bytes.is_empty() && !matches!(command, Command::Write { .. }) {
            return Err("invalid_request");
        }
        let mut payload = Vec::new();
        let reply = match command {
            Command::List { path, offset } if self.rights.list => {
                let folder = storage::Folder::open(
                    &self.root,
                    &path,
                    self.rights.write,
                    false,
                    &authorized,
                )?;
                json!(folder.list(offset, &authorized)?)
            }
            Command::Mkdir { path }
                if self.rights.folders && self.rights.write && self.rights.list =>
            {
                if path.is_empty() {
                    return Err("invalid_name");
                }
                storage::Folder::open(&self.root, &path, true, true, &authorized)?;
                json!({})
            }
            Command::Upload {
                path,
                transfer,
                size,
                source,
                replace,
            } if self.rights.write && self.rights.list => {
                self.start(&transfer, &source)?;
                if replace.is_some() && !self.rights.replace {
                    return Err("denied");
                }
                if size > self.remaining {
                    return Err("quota");
                }
                self.active = Some(Transfer::upload(
                    &self.root,
                    &path,
                    transfer,
                    size,
                    source,
                    replace,
                    &authorized,
                )?);
                self.receipt = None;
                json!({"size":size,"offset":0})
            }
            Command::Download {
                path,
                transfer,
                source,
            } if self.rights.read && self.rights.list => {
                self.start(&transfer, &source)?;
                let tx = Transfer::download(&self.root, &path, transfer, source, &authorized)?;
                if tx.size > self.remaining {
                    return Err("quota");
                }
                let size = tx.size;
                self.receipt = None;
                self.active = Some(tx);
                json!({"size":size,"offset":0})
            }
            Command::Write { transfer, offset } if self.rights.write => {
                if self.remaining < bytes.len() as u64 {
                    return Err("quota");
                }
                let t = self.current(&transfer)?;
                if let Err(err) = t.write(offset, bytes) {
                    // A failed write can advance the OS handle by a partial chunk.
                    // Never resume or publish a stream in that state.
                    if !matches!(err, "resume_required" | "offset" | "direction") {
                        self.active = None;
                    }
                    return Err(err);
                }
                let position = t.offset;
                self.remaining -= bytes.len() as u64;
                json!({"offset":position})
            }
            Command::Read { transfer, offset } if self.rights.read => {
                let remaining = self.remaining;
                let t = self.current(&transfer)?;
                if t.size - t.offset > remaining {
                    return Err("quota");
                }
                payload = match t.read(offset) {
                    Ok(data) => data,
                    Err(err) => {
                        if !matches!(err, "resume_required" | "offset" | "direction") {
                            self.active = None;
                        }
                        return Err(err);
                    }
                };
                let position = t.offset;
                self.remaining -= payload.len() as u64;
                json!({"offset":position})
            }
            Command::Resume {
                transfer,
                offset,
                digest,
                source,
            } => {
                if let Some(r) = self.last_receipt(&transfer, &digest)? {
                    if r.source != source || r.size != offset {
                        return Err("changed");
                    }
                } else {
                    self.current(&transfer)?.resume(offset, &source, &digest)?;
                }
                json!({"offset":offset})
            }
            Command::Finish { transfer, digest } => {
                if let Some(r) = self.last_receipt(&transfer, &digest)? {
                    return Ok((json!({"digest":r.digest,"size":r.size}), payload));
                }
                let t = self.current(&transfer)?;
                if t.suspended {
                    return Err("resume_required");
                }
                let size = t.size;
                let receipt = Receipt {
                    id: transfer,
                    source: t.source.clone(),
                    size,
                    digest: digest.clone(),
                    sent_to_host: t.upload_active(),
                    replacement: t.needs_replace(),
                    at: Instant::now(),
                };
                self.active
                    .take()
                    .ok_or("transfer_missing")?
                    .finish(&digest, authorized)?;
                self.receipt = Some(receipt);
                json!({"digest":digest,"size":size})
            }
            Command::Cancel { transfer } => {
                if self.active.as_ref().is_some_and(|t| t.id == transfer) {
                    self.active = None
                }
                json!({})
            }
            _ => return Err("denied"),
        };
        Ok((reply, payload))
    }

    fn packet(&mut self, raw: &[u8], authorized: impl Fn() -> bool) -> Option<Vec<u8>> {
        if raw.len() > MAX_PACKET {
            return None;
        }
        let split = raw.iter().position(|b| *b == b'\n')?;
        if split > 4096 || raw.len() - split - 1 > CHUNK {
            return None;
        }
        let request: Request = serde_json::from_slice(&raw[..split]).ok()?;
        let (meta, payload) = match self.execute(request.command, &raw[split + 1..], authorized) {
            Ok((ok, payload)) => (json!({"id":request.id,"ok":ok}), payload),
            Err(code) => (json!({"id":request.id,"error":code}), Vec::new()),
        };
        let mut out = serde_json::to_vec(&meta).ok()?;
        out.push(b'\n');
        out.extend_from_slice(&payload);
        (out.len() <= MAX_PACKET).then_some(out)
    }
}

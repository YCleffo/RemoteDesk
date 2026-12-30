use super::{
    CHUNK, Result, Session, image,
    storage::{self, Folder},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Text,
    Png,
}
impl Format {
    fn limit(self) -> usize {
        match self {
            Self::Text => 64 * 1024,
            Self::Png => image::LIMIT,
        }
    }
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    Send { format: Format, size: usize },
    Receive { format: Format },
    Chunk { offset: usize },
    Finish { digest: String },
    Cancel,
    Files,
    CopyFile { path: Vec<String>, version: String },
}
pub struct Buffer {
    format: Format,
    sending: bool,
    size: usize,
    offset: usize,
    bytes: Zeroizing<Vec<u8>>,
    last: Instant,
}
impl Buffer {
    pub fn stale(&self) -> bool {
        self.last.elapsed() > Duration::from_secs(20)
    }
}

fn local_file(
    root: &Path,
    path: &[String],
    authorized: impl Fn() -> bool,
) -> Result<(Folder, std::fs::File)> {
    storage::validate(path)?;
    let (file, dir) = path.split_last().ok_or("invalid_name")?;
    let parent = Folder::open(root, dir, false, false, authorized)?;
    let source = parent.source(file)?;
    Ok((parent, source))
}
fn shared_path(root: &Path, name: &str) -> Result<Vec<String>> {
    let prefix = format!("{}\\{}\\", root.display(), storage::ROOT);
    let relative = name.strip_prefix(&prefix).ok_or("denied")?;
    let path: Vec<_> = relative.split('\\').map(str::to_owned).collect();
    storage::validate(&path)?;
    Ok(path)
}

impl Session {
    pub(super) fn clipboard_action(
        &mut self,
        action: Action,
        bytes: &[u8],
        authorized: impl Fn() -> bool,
    ) -> Result<(Value, Vec<u8>)> {
        if !self.rights.clipboard || !authorized() {
            return Err("denied");
        }
        if !bytes.is_empty() && !matches!(action, Action::Chunk { .. }) {
            return Err("invalid_request");
        }
        let mut payload = Vec::new();
        let reply = match action {
            Action::Send { format, size } => {
                if size == 0 || size > format.limit() {
                    return Err("clipboard_limit");
                }
                self.clipboard = Some(Buffer {
                    format,
                    sending: true,
                    size,
                    offset: 0,
                    bytes: Zeroizing::new(Vec::new()),
                    last: Instant::now(),
                });
                json!({"size":size})
            }
            Action::Receive { format } => {
                self.clipboard = None;
                let data = match format {
                    Format::Text => self.store.receive_text()?,
                    Format::Png => self.store.receive_png()?,
                };
                let size = data.len();
                if !authorized() {
                    return Err("denied");
                }
                self.clipboard = Some(Buffer {
                    format,
                    sending: false,
                    size,
                    offset: 0,
                    bytes: Zeroizing::new(data),
                    last: Instant::now(),
                });
                json!({"size":size})
            }
            Action::Chunk { offset } => {
                let buffer = self.clipboard.as_mut().ok_or("transfer_missing")?;
                if buffer.offset != offset || buffer.offset >= buffer.size {
                    return Err("offset");
                }
                let end = buffer.size.min(offset + CHUNK);
                if buffer.sending {
                    if bytes.len() != end - offset {
                        return Err("chunk_size");
                    }
                    buffer.bytes.extend_from_slice(bytes);
                } else {
                    if !bytes.is_empty() {
                        return Err("invalid_request");
                    }
                    payload.extend_from_slice(&buffer.bytes[offset..end]);
                }
                buffer.last = Instant::now();
                buffer.offset = end;
                json!({"offset":end})
            }
            Action::Finish { digest } => {
                let buffer = self.clipboard.take().ok_or("transfer_missing")?;
                if buffer.offset != buffer.size
                    || format!("{:x}", Sha256::digest(&buffer.bytes)) != digest
                {
                    return Err("integrity");
                }
                if buffer.sending {
                    match buffer.format {
                        Format::Text => self.store.send_text(&buffer.bytes, &authorized)?,
                        Format::Png => self.store.send_png(&buffer.bytes, &authorized)?,
                    }
                }
                json!({"digest":digest})
            }
            Action::Cancel => {
                self.clipboard = None;
                json!({})
            }
            Action::Files if self.rights.list && self.rights.read => {
                let mut entries = Vec::new();
                for name in self.store.receive_files()? {
                    if !authorized() {
                        return Err("denied");
                    }
                    let path = shared_path(&self.root, &name)?;
                    let (_parent, file) = local_file(&self.root, &path, &authorized)?;
                    let (size, version) = storage::revision(&file)?;
                    entries.push(json!({"path":path,"size":size,"version":version}));
                }
                json!({"files":entries})
            }
            Action::CopyFile { path, version } if self.rights.list && self.rights.read => {
                let (_parent, file) = local_file(&self.root, &path, &authorized)?;
                if storage::revision(&file)?.1 != version {
                    return Err("changed");
                }
                let local = self.root.join(storage::ROOT).join(path.join("\\"));
                self.store
                    .send_file(local.to_str().ok_or("invalid_name")?, &authorized)?;
                json!({})
            }
            _ => return Err("denied"),
        };
        Ok((reply, payload))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipboard_files_never_escape_the_agreed_root() {
        let root = Path::new(r"C:\Profile");
        assert_eq!(
            shared_path(root, r"C:\Profile\RemoteDesk Share\dir\f").unwrap(),
            ["dir", "f"]
        );
        for name in [
            r"C:\Profile\RemoteDesk Share\..\f",
            r"C:\Profile\RemoteDesk Share2\f",
            r"\\example\file",
            r"C:\Profile\f",
        ] {
            assert!(shared_path(root, name).is_err())
        }
    }
    #[test]
    fn clipboard_denial_digest_and_cancel_without_reading_or_writing_os_data() {
        let mut s = Session::new(Default::default(), Default::default());
        assert!(
            s.clipboard_action(
                Action::Receive {
                    format: Format::Text
                },
                &[],
                || true
            )
            .is_err()
        );
        s.rights.clipboard = true;
        assert!(s.clipboard_action(Action::Files, &[], || true).is_err());
        assert!(
            s.clipboard_action(
                Action::Send {
                    format: Format::Text,
                    size: 65537
                },
                &[],
                || true
            )
            .is_err()
        );
        for _ in 0..2 {
            s.clipboard_action(
                Action::Send {
                    format: Format::Text,
                    size: 2,
                },
                &[],
                || true,
            )
            .unwrap();
            s.clipboard_action(Action::Chunk { offset: 0 }, b"ok", || true)
                .unwrap();
            assert!(
                s.clipboard_action(
                    Action::Finish {
                        digest: "bad".into()
                    },
                    &[],
                    || true
                )
                .is_err()
            );
            assert!(s.clipboard.is_none());
        }
        s.clipboard_action(
            Action::Send {
                format: Format::Png,
                size: 128,
            },
            &[],
            || true,
        )
        .unwrap();
        s.suspended();
        assert!(s.clipboard.is_none());
    }
}

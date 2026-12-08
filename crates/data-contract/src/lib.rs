//! Metadata and lifecycle validation, including caller-owned reader verification. No path selection or authorization.
mod reader;
pub use reader::VerifyReadError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MAX_FILE_BYTES: u64 = 100 * 1024 * 1024;
pub const MAX_CLIPBOARD_BYTES: u64 = 64 * 1024;
pub const MAX_CHUNK_BYTES: u64 = 64 * 1024;
pub const MAX_NAME_BYTES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    BrowserToDevice,
    DeviceToBrowser,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", deny_unknown_fields)]
pub enum Offer {
    File {
        direction: Direction,
        name: String,
        size: u64,
        sha256: String,
    },
    ClipboardText {
        direction: Direction,
        size: u64,
        sha256: String,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    Name,
    Size,
    Digest,
    Transition,
    Chunk,
    Text,
}

pub fn valid_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > MAX_NAME_BYTES
        || !name.as_bytes()[0].is_ascii_alphanumeric()
        || name.ends_with([' ', '.'])
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'_' | b'-' | b'.'))
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return false;
    }
    !(stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.as_bytes()[3].is_ascii_digit())
}
pub fn valid_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub fn valid_text(data: &[u8]) -> bool {
    data.len() as u64 <= MAX_CLIPBOARD_BYTES
        && !data.contains(&0)
        && std::str::from_utf8(data).is_ok()
}
impl Offer {
    pub fn size(&self) -> u64 {
        match self {
            Self::File { size, .. } | Self::ClipboardText { size, .. } => *size,
        }
    }
    pub fn digest(&self) -> &str {
        match self {
            Self::File { sha256, .. } | Self::ClipboardText { sha256, .. } => sha256,
        }
    }
    pub fn validate(&self) -> Result<(), Invalid> {
        match self {
            Self::File { name, size, .. } => {
                if !valid_name(name) {
                    return Err(Invalid::Name);
                }
                if *size > MAX_FILE_BYTES {
                    return Err(Invalid::Size);
                }
            }
            Self::ClipboardText { size, .. } => {
                if *size > MAX_CLIPBOARD_BYTES {
                    return Err(Invalid::Size);
                }
            }
        }
        if !valid_digest(self.digest()) {
            return Err(Invalid::Digest);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Offered,
    Approved,
    Transferring,
    Verifying,
    Completed,
    Cancelled,
    Failed,
    Expired,
}
impl State {
    pub fn terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Cancelled | Self::Failed | Self::Expired
        )
    }
}
pub struct Transfer {
    offer: Offer,
    state: State,
    received: u64,
    hash: Option<Sha256>,
}
impl Transfer {
    pub fn new(offer: Offer) -> Result<Self, Invalid> {
        offer.validate()?;
        Ok(Self {
            offer,
            state: State::Offered,
            received: 0,
            hash: Some(Sha256::new()),
        })
    }
    pub fn state(&self) -> State {
        self.state
    }
    pub fn received(&self) -> u64 {
        self.received
    }
    // Called by the future authorized session layer after explicit approval.
    pub fn approve(&mut self) -> Result<(), Invalid> {
        if self.state != State::Offered {
            return Err(Invalid::Transition);
        }
        self.state = State::Approved;
        Ok(())
    }
    // Hash only accepted, ordered bytes; no payload storage or OS access.
    pub fn chunk(&mut self, offset: u64, data: &[u8]) -> Result<(), Invalid> {
        if !matches!(self.state, State::Approved | State::Transferring) {
            return Err(Invalid::Transition);
        }
        let len = data.len() as u64;
        if offset != self.received || len == 0 || len > MAX_CHUNK_BYTES {
            return Err(Invalid::Chunk);
        }
        let end = offset
            .checked_add(len)
            .filter(|v| *v <= self.offer.size())
            .ok_or(Invalid::Chunk)?;
        if matches!(self.offer, Offer::ClipboardText { .. })
            && (offset != 0 || len != self.offer.size() || !valid_text(data))
        {
            return Err(Invalid::Text);
        }
        self.hash.as_mut().ok_or(Invalid::Transition)?.update(data);
        self.received = end;
        self.state = State::Transferring;
        Ok(())
    }
    pub fn begin_verification(&mut self) -> Result<(), Invalid> {
        if !matches!(self.state, State::Approved | State::Transferring)
            || self.received != self.offer.size()
        {
            return Err(Invalid::Transition);
        }
        self.state = State::Verifying;
        Ok(())
    }
    // Compute locally, never accept a peer-provided completion digest.
    pub fn finish_verification(&mut self) -> Result<(), Invalid> {
        if self.state != State::Verifying {
            return Err(Invalid::Transition);
        }
        let computed = format!(
            "{:x}",
            self.hash.take().ok_or(Invalid::Transition)?.finalize()
        );
        if computed != self.offer.digest() {
            self.state = State::Failed;
            return Err(Invalid::Digest);
        }
        self.state = State::Completed;
        Ok(())
    }
    pub fn terminate(&mut self, state: State) -> Result<(), Invalid> {
        if self.state.terminal()
            || !matches!(state, State::Cancelled | State::Failed | State::Expired)
        {
            return Err(Invalid::Transition);
        }
        self.hash = None;
        self.state = state;
        Ok(())
    }
}

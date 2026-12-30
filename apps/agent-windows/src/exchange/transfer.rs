use super::{
    CHUNK, Result,
    storage::{self, Folder, Staging, io_code, revision},
};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    time::{Duration, Instant},
};

pub const MAX_FILE: u64 = 1024 * 1024 * 1024;
pub const MAX_SESSION: u64 = 2 * MAX_FILE;

enum Stream {
    Upload(Staging),
    Download { file: File, _parent: Folder },
}
pub struct Transfer {
    pub id: String,
    pub size: u64,
    pub offset: u64,
    pub(super) source: String,
    stream: Stream,
    hash: Sha256,
    history: VecDeque<(u64, Sha256)>,
    last: Instant,
    pub suspended: bool,
    #[cfg(test)]
    pub(super) disk_full_after: Option<usize>,
}

impl Transfer {
    fn new(id: String, size: u64, source: String, stream: Stream) -> Self {
        Self {
            id,
            size,
            source,
            stream,
            offset: 0,
            hash: Sha256::new(),
            history: VecDeque::new(),
            last: Instant::now(),
            suspended: false,
            #[cfg(test)]
            disk_full_after: None,
        }
    }
    pub fn upload(
        root: &Path,
        path: &[String],
        id: String,
        size: u64,
        source: String,
        replace: Option<String>,
        authorized: impl Fn() -> bool,
    ) -> Result<Self> {
        storage::validate(path)?;
        let (name, dir) = path.split_last().ok_or("invalid_name")?;
        if size > MAX_FILE {
            return Err("size_limit");
        }
        let parent = Folder::open(root, dir, true, false, &authorized)?;
        let staging = Staging::new(parent, name, replace, authorized)?;
        Ok(Self::new(id, size, source, Stream::Upload(staging)))
    }

    pub fn download(
        root: &Path,
        path: &[String],
        id: String,
        source: String,
        authorized: impl Fn() -> bool,
    ) -> Result<Self> {
        storage::validate(path)?;
        let (name, dir) = path.split_last().ok_or("invalid_name")?;
        let parent = Folder::open(root, dir, false, false, authorized)?;
        let file = parent.source(name)?;
        let (size, version) = revision(&file)?;
        if size > MAX_FILE {
            return Err("size_limit");
        }
        if version != source {
            return Err("changed");
        }
        Ok(Self::new(
            id,
            size,
            source,
            Stream::Download {
                file,
                _parent: parent,
            },
        ))
    }

    pub fn stale(&self) -> bool {
        self.last.elapsed() >= Duration::from_secs(90)
    }
    pub fn upload_active(&self) -> bool {
        matches!(self.stream, Stream::Upload(_))
    }
    pub fn needs_replace(&self) -> bool {
        matches!(&self.stream, Stream::Upload(staging) if staging.replacement.is_some())
    }
    fn check(&self, offset: u64) -> Result<usize> {
        if self.suspended {
            return Err("resume_required");
        }
        if offset != self.offset || offset >= self.size {
            return Err("offset");
        }
        Ok((self.size - offset).min(CHUNK as u64) as usize)
    }
    fn advance(&mut self, bytes: &[u8]) {
        // Keep exactly the sender window. On an interrupted reply, the viewer
        // can prove its last acknowledged prefix without re-reading the file.
        if self.history.len() >= 4 {
            self.history.pop_front();
        }
        self.history.push_back((self.offset, self.hash.clone()));
        self.hash.update(bytes);
        self.offset += bytes.len() as u64;
        self.last = Instant::now();
    }
    pub fn write(&mut self, offset: u64, bytes: &[u8]) -> Result<()> {
        if bytes.len() != self.check(offset)? {
            return Err("chunk_size");
        }
        let Stream::Upload(staging) = &mut self.stream else {
            return Err("direction");
        };
        // Inject a short write on a private staging file without filling the
        // developer's disk. Exercise the normal Windows error and cleanup path.
        #[cfg(test)]
        if let Some(count) = self.disk_full_after.take() {
            staging.file.write_all(&bytes[..count]).map_err(io_code)?;
            return Err(io_code(std::io::Error::from_raw_os_error(112)));
        }
        staging.file.write_all(bytes).map_err(io_code)?;
        self.advance(bytes);
        Ok(())
    }
    pub fn read(&mut self, offset: u64) -> Result<Vec<u8>> {
        let len = self.check(offset)?;
        let Stream::Download { file, .. } = &mut self.stream else {
            return Err("direction");
        };
        let mut bytes = vec![0; len];
        file.read_exact(&mut bytes).map_err(io_code)?;
        self.advance(&bytes);
        Ok(bytes)
    }
    pub fn resume(&mut self, offset: u64, source: &str, digest: &str) -> Result<()> {
        if self.source != source || self.stale() {
            return Err("changed");
        }
        let checkpoint = if offset == self.offset {
            self.hash.clone()
        } else {
            self.history
                .iter()
                .find(|(pos, _)| *pos == offset)
                .ok_or("offset")?
                .1
                .clone()
        };
        if format!("{:x}", checkpoint.clone().finalize()) != digest {
            return Err("integrity");
        }
        match &mut self.stream {
            Stream::Upload(staging) => {
                staging.file.set_len(offset).map_err(io_code)?;
                staging
                    .file
                    .seek(SeekFrom::Start(offset))
                    .map_err(io_code)?;
            }
            Stream::Download { file, .. } => {
                if revision(file)?.1 != source {
                    return Err("changed");
                }
                file.seek(SeekFrom::Start(offset)).map_err(io_code)?;
            }
        }
        self.hash = checkpoint;
        self.offset = offset;
        self.history.retain(|(pos, _)| *pos < offset);
        self.suspended = false;
        self.last = Instant::now();
        Ok(())
    }

    pub fn finish(self, digest: &str, authorized: impl Fn() -> bool) -> Result<()> {
        if self.suspended {
            return Err("resume_required");
        }
        if self.offset != self.size || format!("{:x}", self.hash.finalize()) != digest {
            return Err("integrity");
        }
        if !authorized() {
            return Err("denied");
        }
        match self.stream {
            Stream::Upload(staging) => {
                if staging.file.metadata().map_err(io_code)?.len() != self.size {
                    return Err("integrity");
                }
                staging.commit(authorized)
            }
            Stream::Download { file, .. } => {
                if revision(&file)?.1 != self.source {
                    return Err("changed");
                }
                Ok(())
            }
        }
    }
}

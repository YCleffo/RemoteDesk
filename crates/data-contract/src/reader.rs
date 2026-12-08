//! Verify an explicitly supplied reader. No path selection, destination writes or network I/O.
use crate::{Invalid, MAX_CHUNK_BYTES, Offer, State, Transfer};
use std::io::Read;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyReadError {
    Contract(Invalid),
    Io,
    Length,
    Cancelled,
}

impl Transfer {
    /// Reads an approved file in bounded blocks, checking EOF and the offered digest.
    /// The caller owns the reader and must enforce authorization, source selection
    /// and blocking I/O deadlines. Cancellation is cooperative between reads.
    pub fn verify_reader(
        &mut self,
        reader: &mut impl Read,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<(), VerifyReadError> {
        if self.state != State::Approved || !matches!(self.offer, Offer::File { .. }) {
            return Err(VerifyReadError::Contract(Invalid::Transition));
        }
        let mut buffer = vec![0u8; MAX_CHUNK_BYTES as usize];
        let result = (|| {
            while self.received < self.offer.size() {
                if cancelled() {
                    return Err(VerifyReadError::Cancelled);
                }
                let length = (self.offer.size() - self.received).min(MAX_CHUNK_BYTES) as usize;
                let n = reader
                    .read(&mut buffer[..length])
                    .map_err(|_| VerifyReadError::Io)?;
                if n == 0 || n > length {
                    return Err(VerifyReadError::Length);
                }
                self.chunk(self.received, &buffer[..n])
                    .map_err(VerifyReadError::Contract)?;
            }
            if cancelled() {
                return Err(VerifyReadError::Cancelled);
            }
            // Reject trailing data rather than accepting a verified prefix.
            let extra = reader
                .read(&mut buffer[..1])
                .map_err(|_| VerifyReadError::Io)?;
            if extra != 0 {
                return Err(VerifyReadError::Length);
            }
            if cancelled() {
                return Err(VerifyReadError::Cancelled);
            }
            self.begin_verification()
                .map_err(VerifyReadError::Contract)?;
            self.finish_verification()
                .map_err(VerifyReadError::Contract)
        })();
        // Best-effort clearing, not a guarantee of secure erasure.
        buffer.fill(0);
        if let Err(error) = result
            && !self.state.terminal()
        {
            let terminal = if error == VerifyReadError::Cancelled {
                State::Cancelled
            } else {
                State::Failed
            };
            let _ = self.terminate(terminal);
        }
        result
    }
}

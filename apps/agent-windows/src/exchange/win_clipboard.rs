//! Short, explicit foreground clipboard transactions only. No listeners or
//! background polling. Never hold the clipboard while waiting for the network.
use super::{Result, image};
use windows::{
    Win32::{
        Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND},
        System::{
            DataExchange::*,
            Memory::*,
            Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT},
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
        },
    },
    core::w,
};
use zeroize::Zeroizing;

const TEXT_LIMIT: usize = 64 * 1024;
const DROP_HEADER: usize = 20;

struct Transaction(HWND);
impl Transaction {
    fn open() -> Result<Self> {
        crate::session::require_default_desktop().map_err(|_| "denied")?;
        // SAFETY: STATIC is a system class. This thread owns the message-only
        // owner required by EmptyClipboard until Drop closes the transaction.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("RemoteDesk"),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .map_err(|_| "clipboard_busy")?;
        // SAFETY: window is valid and is destroyed on this same thread.
        if unsafe { OpenClipboard(Some(window)) }.is_err() {
            // SAFETY: OpenClipboard failed, so no transaction owns this window.
            let _ = unsafe { DestroyWindow(window) };
            return Err("clipboard_busy");
        }
        Ok(Self(window))
    }
    fn read(&self, format: u32, limit: usize) -> Result<Zeroizing<Vec<u8>>> {
        // SAFETY: OpenClipboard succeeded. Only standard memory formats are
        // requested. The OS owns the handle; copy while locked and never free it.
        unsafe {
            let h = HGLOBAL(GetClipboardData(format).map_err(|_| "unsupported")?.0);
            let length = GlobalSize(h);
            if length == 0 || length > limit {
                return Err("clipboard_limit");
            }
            let ptr = GlobalLock(h);
            if ptr.is_null() {
                return Err("clipboard_busy");
            }
            let data =
                Zeroizing::new(std::slice::from_raw_parts(ptr.cast::<u8>(), length).to_vec());
            let _ = GlobalUnlock(h);
            Ok(data)
        }
    }
}
impl Drop for Transaction {
    fn drop(&mut self) {
        // SAFETY: this thread opened the clipboard with this live window.
        unsafe {
            let _ = CloseClipboard();
            let _ = DestroyWindow(self.0);
        }
    }
}

struct Block(HGLOBAL);
impl Block {
    fn allocate(bytes: &[u8]) -> Result<Self> {
        // SAFETY: the moveable block has at least bytes.len() bytes. GMEM_ZEROINIT
        // ensures any allocator padding is zero before ownership is transferred.
        unsafe {
            let block = Self(
                GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len())
                    .map_err(|_| "clipboard_limit")?,
            );
            let ptr = GlobalLock(block.0);
            if ptr.is_null() {
                return Err("clipboard_busy");
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast(), bytes.len());
            let _ = GlobalUnlock(block.0);
            Ok(block)
        }
    }
    fn publish(mut self, format: u32) -> Result<()> {
        // SAFETY: the clipboard is open and emptied, the block is unlocked.
        // Successful SetClipboardData transfers ownership to the OS.
        unsafe { SetClipboardData(format, Some(HANDLE(self.0.0))) }
            .map_err(|_| "clipboard_busy")?;
        self.0 = HGLOBAL::default();
        Ok(())
    }
}
impl Drop for Block {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: this block never transferred ownership to the OS.
            let _ = unsafe { GlobalFree(Some(self.0)) };
        }
    }
}
// The data worker owns this store. Production transactions always use
// the OS. Test peers exercise the same codecs on private memory.
#[derive(Default)]
pub struct Store {
    #[cfg(test)]
    isolated: Option<(u32, Zeroizing<Vec<u8>>)>,
}
impl Store {
    #[cfg(test)]
    pub fn isolated() -> Self {
        Self {
            isolated: Some((0, Zeroizing::default())),
        }
    }
    fn read(&self, format: u32, limit: usize) -> Result<Zeroizing<Vec<u8>>> {
        #[cfg(test)]
        if let Some((kind, bytes)) = &self.isolated {
            if *kind != format || bytes.len() > limit {
                return Err("unsupported");
            }
            return Ok(bytes.clone());
        }
        Transaction::open()?.read(format, limit)
    }
    fn publish(&mut self, format: u32, bytes: &[u8], authorized: &impl Fn() -> bool) -> Result<()> {
        #[cfg(test)]
        if self.isolated.is_some() {
            if !authorized() {
                return Err("denied");
            }
            self.isolated = Some((format, Zeroizing::new(bytes.to_vec())));
            return Ok(());
        }
        let block = Block::allocate(bytes)?;
        let _transaction = Transaction::open()?;
        if !authorized() {
            return Err("denied");
        }
        // SAFETY: the transaction owns an open clipboard with a non-null window.
        unsafe { EmptyClipboard() }.map_err(|_| "clipboard_busy")?;
        block.publish(format)
    }
}

fn wide_bytes(text: &str) -> Zeroizing<Vec<u8>> {
    Zeroizing::new(
        text.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect(),
    )
}
fn text_from_bytes(data: &[u8]) -> Result<Vec<u8>> {
    let mut words = Zeroizing::new(Vec::<u16>::new());
    for pair in data.as_chunks::<2>().0 {
        let c = u16::from_le_bytes(*pair);
        if c == 0 {
            let bytes = String::from_utf16(&words)
                .map_err(|_| "unsupported")?
                .into_bytes();
            if bytes.is_empty() {
                return Err("unsupported");
            }
            if bytes.len() > TEXT_LIMIT {
                return Err("clipboard_limit");
            }
            return Ok(bytes);
        }
        words.push(c)
    }
    Err("unsupported")
}

fn file_list(data: &[u8]) -> Result<Vec<String>> {
    // CF_HDROP uses a 20-byte DROPFILES header followed by double-NUL
    // terminated absolute paths. Do not dereference clipboard-provided pointers.
    if data.len() < DROP_HEADER || data[16..20] == [0; 4] {
        return Err("unsupported");
    }
    let offset = u32::from_le_bytes(data[..4].try_into().unwrap()) as usize;
    if offset < DROP_HEADER || offset >= data.len() || !offset.is_multiple_of(2) {
        return Err("unsupported");
    }
    let mut names = Vec::new();
    let mut current = Vec::new();
    for pair in data[offset..].as_chunks::<2>().0 {
        let c = u16::from_le_bytes(*pair);
        if c == 0 {
            if current.is_empty() {
                return if names.is_empty() {
                    Err("unsupported")
                } else {
                    Ok(names)
                };
            }
            if names.len() >= 8 {
                return Err("clipboard_limit");
            }
            names.push(String::from_utf16(&current).map_err(|_| "unsupported")?);
            current.clear();
        } else {
            current.push(c);
        }
    }
    Err("unsupported")
}
fn file_block(path: &str) -> Vec<u8> {
    let mut block = vec![0; DROP_HEADER];
    block[0] = DROP_HEADER as u8;
    block[16] = 1;
    block.extend_from_slice(&wide_bytes(path));
    block.extend([0, 0]);
    block
}

impl Store {
    pub fn receive_text(&self) -> Result<Vec<u8>> {
        let data = self.read(CF_UNICODETEXT.0 as u32, 2 * TEXT_LIMIT + 64)?;
        text_from_bytes(&data)
    }
    pub fn send_text(&mut self, bytes: &[u8], authorized: &impl Fn() -> bool) -> Result<()> {
        if bytes.is_empty() || bytes.len() > TEXT_LIMIT || bytes.contains(&0) {
            return Err("clipboard_limit");
        }
        let value = std::str::from_utf8(bytes).map_err(|_| "unsupported")?;
        self.publish(CF_UNICODETEXT.0 as u32, &wide_bytes(value), authorized)
    }
    pub fn receive_png(&self) -> Result<Vec<u8>> {
        let data = self.read(CF_DIB.0 as u32, 16 * 1024 * 1024 + 512)?;
        image::from_dib(&data)
    }
    pub fn send_png(&mut self, bytes: &[u8], authorized: &impl Fn() -> bool) -> Result<()> {
        let dib = image::to_dib(bytes)?;
        self.publish(CF_DIB.0 as u32, &dib, authorized)
    }
    pub fn receive_files(&self) -> Result<Vec<String>> {
        let data = self.read(CF_HDROP.0 as u32, 64 * 1024)?;
        file_list(&data)
    }
    pub fn send_file(&mut self, path: &str, authorized: &impl Fn() -> bool) -> Result<()> {
        self.publish(CF_HDROP.0 as u32, &file_block(path), authorized)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipboard_codecs_do_not_use_the_system_clipboard() {
        let text = "Текст\r\nWindows 🌍";
        assert_eq!(text_from_bytes(&wide_bytes(text)).unwrap(), text.as_bytes());
        assert!(text_from_bytes(&[0, 216, 0, 0]).is_err());
        assert!(text_from_bytes(&[65, 0]).is_err());
        let example = r"C:\Example\файл.txt";
        let mut block = file_block(example);
        assert_eq!(file_list(&block).unwrap(), vec![example]);
        block.truncate(block.len() - 2);
        assert!(file_list(&block).is_err());
        block[3] = 255;
        assert!(file_list(&block).is_err());
    }
}

//! All remote paths are arrays of single NTFS components. Relative handle opens
//! keep the checked directory as the parent, even if another process races us.
use super::Result;
use serde::Serialize;
use std::{
    fs::{File, OpenOptions},
    io,
    mem::{offset_of, size_of},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Path, PathBuf},
};
use windows::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF,
            FILE_OPEN_REPARSE_POINT, FILE_RENAME_INFORMATION, FILE_SYNCHRONOUS_IO_NONALERT,
            FileRenameInformation, NTCREATEFILE_CREATE_DISPOSITION, NtCreateFile,
            NtSetInformationFile,
        },
    },
    Win32::{
        Foundation::{
            HANDLE, NTSTATUS, OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, UNICODE_STRING,
        },
        Storage::FileSystem::*,
        System::IO::IO_STATUS_BLOCK,
    },
    core::PWSTR,
};

pub const ROOT: &str = "RemoteDesk Share";
const INTERNAL: &str = ".remotedesk-";
const MAX_ENTRIES: usize = 4096;

pub fn io_code(err: io::Error) -> &'static str {
    match err.raw_os_error() {
        Some(2 | 3) => "not_found",
        Some(5 | 19 | 1314) => "access_denied",
        Some(32 | 33) => "busy",
        Some(39 | 112 | 1816) => "disk_full",
        Some(80 | 183) => "conflict",
        Some(123 | 206 | 267) => "invalid_name",
        _ => "io_error",
    }
}

fn status(code: NTSTATUS) -> Result<()> {
    if code.is_ok() {
        return Ok(());
    }
    // SAFETY: this status-to-error conversion has no pointer arguments.
    Err(io_code(io::Error::from_raw_os_error(
        unsafe { RtlNtStatusToDosError(code) } as i32,
    )))
}

fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

fn valid_name(name: &str) -> bool {
    if name.is_empty()
        || name.encode_utf16().count() > 180
        || name.ends_with([' ', '.'])
        || name.to_ascii_lowercase().starts_with(INTERNAL)
        || name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "NUL" | "PRN" | "CON" | "AUX" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) && !["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p)
            .is_some_and(|suffix| suffix.chars().count() == 1 && "0123456789¹²³".contains(suffix))
    })
}

pub fn validate(path: &[String]) -> Result<()> {
    if path.len() > 16
        || path.iter().map(|v| v.len()).sum::<usize>() > 1024
        || !path.iter().all(|s| valid_name(s))
    {
        return Err("invalid_name");
    }
    Ok(())
}

fn info(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the handle, and info is writable for the full call.
    unsafe { GetFileInformationByHandle(handle(file), &mut info) }.map_err(|_| "io_error")?;
    if info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DEVICE.0) != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0 && info.nNumberOfLinks != 1)
    {
        return Err("unsafe_path");
    }
    Ok(info)
}

fn final_name(file: &File) -> Result<String> {
    let mut buf = vec![0u16; 4096];
    // SAFETY: the slice length is passed to Windows, and we check the returned length.
    let n =
        unsafe { GetFinalPathNameByHandleW(handle(file), &mut buf, FILE_NAME_NORMALIZED) } as usize;
    if n == 0 || n >= buf.len() {
        return Err("unsafe_path");
    }
    String::from_utf16(&buf[..n]).map_err(|_| "unsafe_path")
}

// Never pass a remote path to the Win32 path parser. The caller already
// validated this single component or produced a private random staging name.
fn relative(
    parent: &File,
    name: &str,
    dir: bool,
    access: FILE_ACCESS_RIGHTS,
    disposition: NTCREATEFILE_CREATE_DISPOSITION,
    share: FILE_SHARE_MODE,
) -> Result<File> {
    let mut wide = name.encode_utf16().collect::<Vec<_>>();
    let len = (wide.len() * 2) as u16;
    let component = UNICODE_STRING {
        Length: len,
        MaximumLength: len,
        Buffer: PWSTR(wide.as_mut_ptr()),
    };
    let attrs = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: handle(parent),
        ObjectName: &component,
        Attributes: OBJ_CASE_INSENSITIVE,
        ..Default::default()
    };
    let mut out = HANDLE::default();
    let mut iosb = IO_STATUS_BLOCK::default();
    let kind = if dir {
        FILE_DIRECTORY_FILE
    } else {
        FILE_NON_DIRECTORY_FILE
    };
    // SAFETY: all buffers outlive the synchronous call. The borrowed parent
    // is kept open. OPEN_REPARSE_POINT applies to the only component.
    status(unsafe {
        NtCreateFile(
            &mut out,
            access | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            &attrs,
            &mut iosb,
            None,
            FILE_ATTRIBUTE_NORMAL,
            share,
            disposition,
            kind | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            None,
            0,
        )
    })?;
    // SAFETY: successful NtCreateFile transferred exactly one owned handle.
    let file = unsafe { File::from_raw_handle(out.0) };
    info(&file)?;
    let expected = format!("{}\\{}", final_name(parent)?, name);
    if !final_name(&file)?.eq_ignore_ascii_case(&expected) {
        return Err("unsafe_path");
    }
    Ok(file)
}

pub fn profile() -> Result<PathBuf> {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .ok_or("root_missing")
}

pub struct Folder {
    // No FILE_SHARE_DELETE on ancestors or current directory for the lifetime of an operation.
    chain: Vec<File>,
}

impl Folder {
    pub fn open(
        profile: &Path,
        path: &[String],
        write: bool,
        create: bool,
        authorized: impl Fn() -> bool,
    ) -> Result<Self> {
        validate(path)?;
        if !profile.is_absolute()
            || profile.to_str().and_then(|s| s.as_bytes().get(1)) != Some(&b':')
        {
            return Err("unsafe_path");
        }
        let home = OpenOptions::new()
            .access_mode((FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE).0)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(profile)
            .map_err(io_code)?;
        info(&home)?;
        let expected = format!("\\\\?\\{}", profile.display());
        if !final_name(&home)?.eq_ignore_ascii_case(&expected) {
            return Err("unsafe_path");
        }
        let mut chain = vec![home];
        for (i, name) in std::iter::once(ROOT)
            .chain(path.iter().map(String::as_str))
            .enumerate()
        {
            if !authorized() {
                return Err("denied");
            }
            let disposition = if (i == 0 && write) || (i != 0 && create) {
                FILE_OPEN_IF
            } else {
                FILE_OPEN
            };
            let dir = relative(
                chain.last().unwrap(),
                name,
                true,
                FILE_LIST_DIRECTORY | FILE_TRAVERSE,
                disposition,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
            )
            .map_err(|err| {
                if err == "not_found" && i == 0 {
                    "root_missing"
                } else {
                    err
                }
            })?;
            chain.push(dir);
        }
        Ok(Self { chain })
    }

    fn dir(&self) -> &File {
        self.chain.last().expect("checked root")
    }

    pub fn source(&self, name: &str) -> Result<File> {
        if !valid_name(name) {
            return Err("invalid_name");
        }
        relative(
            self.dir(),
            name,
            false,
            FILE_READ_DATA,
            FILE_OPEN,
            FILE_SHARE_READ,
        )
    }

    pub fn list(&self, offset: usize, authorized: impl Fn() -> bool) -> Result<Page> {
        let mut entries = Vec::<Entry>::new();
        // A u64 buffer is sufficiently aligned for FILE_ID_BOTH_DIR_INFO.
        let mut buf = vec![0u64; 8192];
        let bytes = buf.len() * 8;
        let mut scanned = 0;
        let mut class = FileIdBothDirectoryRestartInfo;
        loop {
            if !authorized() {
                return Err("denied");
            }
            // SAFETY: the directory handle remains open and the supplied buffer is bytes long.
            if let Err(e) = unsafe {
                GetFileInformationByHandleEx(
                    handle(self.dir()),
                    class,
                    buf.as_mut_ptr().cast(),
                    bytes as u32,
                )
            } {
                if e.code() == windows::core::HRESULT::from_win32(18) {
                    break;
                }
                return Err("access_denied");
            }
            class = FileIdBothDirectoryInfo;
            let mut index = 0usize;
            loop {
                if index + size_of::<FILE_ID_BOTH_DIR_INFO>() > bytes || !index.is_multiple_of(8) {
                    return Err("io_error");
                }
                // SAFETY: index is aligned and the fixed header fits. FileName is a variable-length tail.
                let record = unsafe {
                    &*buf
                        .as_ptr()
                        .cast::<u8>()
                        .add(index)
                        .cast::<FILE_ID_BOTH_DIR_INFO>()
                };
                let n = record.FileNameLength as usize;
                let start = index + offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
                if start + n > bytes || !n.is_multiple_of(2) {
                    return Err("io_error");
                }
                // SAFETY: start is UTF-16 aligned and the entire name fits in the allocated buffer.
                let name = unsafe {
                    std::slice::from_raw_parts(
                        buf.as_ptr().cast::<u8>().add(start).cast::<u16>(),
                        n / 2,
                    )
                };
                scanned += 1;
                if scanned > MAX_ENTRIES + 2 {
                    return Err("directory_limit");
                }
                if record.FileAttributes
                    & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DEVICE.0)
                    == 0
                    && let Ok(name) = String::from_utf16(name)
                    && valid_name(&name)
                {
                    let size = record.EndOfFile.max(0) as u64;
                    entries.push(Entry {
                        name,
                        folder: record.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
                        size,
                        modified: record.LastWriteTime / 10_000 - 11_644_473_600_000,
                        version: version(record.FileId as u64, record.LastWriteTime as u64, size),
                    });
                }
                if record.NextEntryOffset == 0 {
                    break;
                }
                index += record.NextEntryOffset as usize;
            }
        }
        entries.sort_by(|a, b| b.folder.cmp(&a.folder).then(a.name.cmp(&b.name)));
        if offset > entries.len() {
            return Err("changed");
        }
        let mut page = Vec::new();
        let mut budget = 12_000;
        let total = entries.len();
        for item in entries.into_iter().skip(offset).take(48) {
            let cost = 240 + item.name.len();
            if cost > budget {
                break;
            }
            budget -= cost;
            page.push(item);
        }
        let next = offset + page.len();
        Ok(Page {
            entries: page,
            next: (next < total).then_some(next),
        })
    }
}

#[derive(Serialize)]
pub struct Page {
    pub entries: Vec<Entry>,
    pub next: Option<usize>,
}
#[derive(Serialize)]
pub struct Entry {
    pub name: String,
    pub folder: bool,
    pub size: u64,
    pub modified: i64,
    pub version: String,
}

fn version(id: u64, ticks: u64, size: u64) -> String {
    format!("{id:x}-{ticks:x}-{size:x}")
}

pub fn revision(file: &File) -> Result<(u64, String)> {
    let i = info(file)?;
    let combine = |h: u32, l: u32| u64::from(h) << 32 | u64::from(l);
    let size = combine(i.nFileSizeHigh, i.nFileSizeLow);
    Ok((
        size,
        version(
            combine(i.nFileIndexHigh, i.nFileIndexLow),
            combine(
                i.ftLastWriteTime.dwHighDateTime,
                i.ftLastWriteTime.dwLowDateTime,
            ),
            size,
        ),
    ))
}

fn dispose(file: &File, delete: bool) -> Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: delete };
    // SAFETY: the owner opened this exact object with DELETE. No path is resolved here.
    unsafe {
        SetFileInformationByHandle(
            handle(file),
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
    .map_err(|_| "access_denied")
}

fn rename_new(file: &File, parent: &File, name: &str) -> Result<()> {
    // Variable-length FILE_RENAME_INFORMATION with room for a validated component.
    #[repr(C)]
    struct Rename {
        flags: u32,
        root: HANDLE,
        length: u32,
        name: [u16; 255],
    }
    const _: () =
        assert!(offset_of!(Rename, name) == offset_of!(FILE_RENAME_INFORMATION, FileName));
    let mut rename = Rename {
        flags: 0,
        root: handle(parent),
        length: 0,
        name: [0; 255],
    };
    for (i, unit) in name.encode_utf16().enumerate() {
        *rename.name.get_mut(i).ok_or("invalid_name")? = unit;
        rename.length += 2;
    }
    let mut iosb = IO_STATUS_BLOCK::default();
    // SAFETY: the buffer is initialized and aligned. Both handles stay open.
    // flags=0 never replaces another object, including a racing junction or link.
    status(unsafe {
        NtSetInformationFile(
            handle(file),
            &mut iosb,
            (&rename as *const Rename).cast(),
            size_of::<Rename>() as u32,
            FileRenameInformation,
        )
    })
}

fn private_name(kind: &str) -> Result<String> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| "io_error")?;
    Ok(format!(
        "{INTERNAL}{kind}-{:032x}",
        u128::from_le_bytes(random)
    ))
}

pub struct Staging {
    pub file: File,
    parent: Folder,
    name: String,
    pub(super) replacement: Option<String>,
    committed: bool,
}

impl Staging {
    pub fn new(
        parent: Folder,
        name: &str,
        replacement: Option<String>,
        authorized: impl Fn() -> bool,
    ) -> Result<Self> {
        if !valid_name(name) {
            return Err("invalid_name");
        }
        // A non-existent destination is not reserved: rename_new performs the definitive check.
        match relative(
            parent.dir(),
            name,
            false,
            FILE_READ_ATTRIBUTES,
            FILE_OPEN,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
        ) {
            Ok(old) => {
                if replacement.is_none() {
                    return Err("conflict");
                }
                if replacement.as_ref() != Some(&revision(&old)?.1) {
                    return Err("changed");
                }
            }
            Err("not_found") if replacement.is_none() => {}
            Err("not_found") => return Err("changed"),
            Err(e) => return Err(e),
        }
        if !authorized() {
            return Err("denied");
        }
        let file = relative(
            parent.dir(),
            &private_name("part")?,
            false,
            FILE_GENERIC_WRITE | DELETE,
            FILE_CREATE,
            FILE_SHARE_NONE,
        )?;
        let upload = Self {
            file,
            parent,
            name: name.to_owned(),
            replacement,
            committed: false,
        };
        // NTFS removes this file on last handle close, including process termination.
        dispose(&upload.file, true)?;
        Ok(upload)
    }

    pub fn commit(mut self, authorized: impl Fn() -> bool) -> Result<()> {
        self.file.sync_all().map_err(io_code)?;
        if !authorized() {
            return Err("denied");
        }
        let parent = self.parent.dir();
        let backup = if let Some(expected) = &self.replacement {
            // Lock and move only the exact revision the viewer selected. A concurrent
            // creator cannot be silently overwritten during publication or rollback.
            let old = relative(
                parent,
                &self.name,
                false,
                DELETE | FILE_WRITE_DATA,
                FILE_OPEN,
                FILE_SHARE_NONE,
            )?;
            if &revision(&old)?.1 != expected {
                return Err("changed");
            }
            if !authorized() {
                return Err("denied");
            }
            rename_new(&old, parent, &private_name("backup")?)?;
            Some(old)
        } else {
            None
        };
        let publish = || {
            dispose(&self.file, false)?;
            // A delete-pending temporary can report zero links until unmarked.
            info(&self.file)?;
            if !authorized() {
                return Err("denied");
            }
            rename_new(&self.file, parent, &self.name)
        };
        if let Err(error) = publish() {
            if let Some(old) = backup
                && rename_new(&old, parent, &self.name).is_err()
            {
                return Err("backup_retained");
            }
            return Err(error);
        }
        self.committed = true;
        if let Some(old) = backup {
            dispose(&old, true).map_err(|_| "saved_with_backup")?
        }
        Ok(())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.committed {
            let _ = dispose(&self.file, true);
        }
    }
}

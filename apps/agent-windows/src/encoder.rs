use std::{error::Error, ptr};
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
    },
    core::GUID,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub struct Com;
impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: only created after successful CoInitializeEx on this thread.
        unsafe { CoUninitialize() };
    }
}
pub struct MediaFoundation;
impl Drop for MediaFoundation {
    fn drop(&mut self) {
        // SAFETY: paired with successful MFStartup.
        unsafe {
            let _ = MFShutdown();
        }
    }
}

struct Activations {
    ptr: *mut Option<IMFActivate>,
    len: usize,
}
impl Drop for Activations {
    fn drop(&mut self) {
        if self.ptr.is_null() {
            return;
        }
        // SAFETY: MFTEnumEx returns len initialized COM references in a
        // CoTaskMemAlloc array. Drop each reference then release the array.
        unsafe {
            for i in 0..self.len {
                ptr::drop_in_place(self.ptr.add(i));
            }
            CoTaskMemFree(Some(self.ptr.cast()));
        }
    }
}

fn activations(codec: GUID, flags: MFT_ENUM_FLAG) -> Result<Activations> {
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: codec,
    };
    let mut raw = ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: pointers are valid out parameters; the returned allocation is
    // owned by Activations and released exactly once.
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            flags,
            None,
            Some(&output),
            &mut raw,
            &mut count,
        )?
    };
    let list = Activations {
        ptr: raw,
        len: count as usize,
    };
    if count != 0 && raw.is_null() {
        return Err("encoder enumeration returned a null array".into());
    }
    Ok(list)
}

impl Activations {
    fn entries(&self) -> &[Option<IMFActivate>] {
        if self.len == 0 {
            return &[];
        }
        // SAFETY: MFTEnumEx returned this initialized array; self owns it.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

pub fn hardware_h264_candidates() -> Result<Vec<IMFActivate>> {
    let list = activations(
        MFVideoFormat_H264,
        MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
    )?;
    // Clone COM references before freeing the enumeration array.
    Ok(list.entries().iter().flatten().take(8).cloned().collect())
}

fn enumerate(codec: GUID, flags: MFT_ENUM_FLAG) -> Result<Vec<String>> {
    let list = activations(codec, flags)?;
    let mut names = Vec::new();
    let entries = list.entries();
    for item in entries.iter().flatten() {
        let name = (|| -> Result<String> {
            // SAFETY: the string buffer is allocated by us and its size is passed by the binding.
            let length = unsafe { item.GetStringLength(&MFT_FRIENDLY_NAME_Attribute)? };
            if length > 4096 {
                return Err("encoder name too long".into());
            }
            let mut buffer = vec![0u16; length as usize + 1];
            unsafe { item.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut buffer, None)? };
            Ok(String::from_utf16_lossy(&buffer[..length as usize]))
        })()
        .unwrap_or_else(|_| "Unnamed encoder".into());
        names.push(name);
    }
    Ok(names)
}

pub fn initialize_com() -> Result<Com> {
    // SAFETY: paired with CoUninitialize on this thread by Com.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    Ok(Com)
}

pub fn initialize() -> Result<(Com, MediaFoundation)> {
    let _com = initialize_com()?;
    // SAFETY: MF shutdown precedes dropping the thread-local COM guard.
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE)? };
    let _mf = MediaFoundation;
    Ok((_com, _mf))
}

pub fn probe() -> Result<()> {
    let (_com, _mf) = initialize()?;
    for (name, codec) in [
        ("H264", MFVideoFormat_H264),
        ("HEVC", MFVideoFormat_HEVC),
        ("AV1", MFVideoFormat_AV1),
    ] {
        let hardware = enumerate(codec, MFT_ENUM_FLAG_HARDWARE)?;
        let software = enumerate(codec, MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_ASYNCMFT)?;
        println!(
            "codec={name} hardware_candidates={} software_candidates={}",
            hardware.len(),
            software.len()
        );
        for item in hardware {
            println!("  hardware={item:?}");
        }
        for item in software {
            println!("  software={item:?}");
        }
    }
    println!("Enumeration only; encoding throughput and availability are not verified.");
    Ok(())
}

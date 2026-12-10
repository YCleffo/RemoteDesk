use windows::{
    Win32::{
        Foundation::E_FAIL,
        UI::WindowsAndMessaging::{
            CreateIconFromResourceEx, DestroyIcon, GetSystemMetrics, HICON, IMAGE_FLAGS,
            SM_CXSMICON,
        },
    },
    core::Error,
};

const ICO: &[u8] = include_bytes!("../assets/tray.ico");
#[repr(align(4))]
struct Aligned([u8; ICO.len()]);
static ICON_DATA: Aligned = Aligned(*include_bytes!("../assets/tray.ico"));

fn payload_for(size: i32) -> Option<&'static [u8]> {
    let data = &ICON_DATA.0;
    let entries = u16::from_le_bytes(data.get(4..6)?.try_into().ok()?) as usize;
    let entry = data
        .get(6..6 + 16 * entries)?
        .as_chunks::<16>()
        .0
        .iter()
        .min_by_key(|row| {
            let width = i32::from(row[0]);
            // Prefer downscaling if two entries are equally close.
            ((width - size).abs(), width < size)
        })?;
    let length = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
    let offset = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
    if !offset.is_multiple_of(4) {
        return None;
    }
    data.get(offset..offset.checked_add(length)?)
}

pub(crate) struct TrayIcon(pub HICON);

impl TrayIcon {
    pub(crate) fn load() -> windows::core::Result<Self> {
        // SAFETY: this reads a documented small-icon metric without mutating UI.
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);
        Self::at_size(size)
    }

    fn at_size(size: i32) -> windows::core::Result<Self> {
        let payload = payload_for(size).ok_or_else(|| Error::from_hresult(E_FAIL))?;
        // SAFETY: the aligned bytes are a bounded, embedded RT_ICON payload. With
        // no LR_SHARED flag the resulting icon is owned by this guard.
        unsafe { CreateIconFromResourceEx(payload, true, 0x0003_0000, size, size, IMAGE_FLAGS(0)) }
            .map(Self)
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        // SAFETY: this handle is owned, not a shared shell resource.
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_loads_embedded_tray_art_at_small_icon_sizes() {
        for size in [16, 20, 24, 32, 40, 48, 64] {
            let payload = payload_for(size).unwrap();
            assert_eq!(
                u32::from_be_bytes(payload[16..20].try_into().unwrap()),
                size as u32
            );
            assert!(!TrayIcon::at_size(size).unwrap().0.is_invalid());
        }
    }
}

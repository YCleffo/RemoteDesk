use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    mem::size_of,
    sync::OnceLock,
};
use windows::Win32::{
    Foundation::RECT,
    UI::{
        Input::KeyboardAndMouse::*,
        WindowsAndMessaging::{
            GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN, SetCursorPos,
        },
    },
};

#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase", deny_unknown_fields)]
pub enum Input {
    Move { x: u16, y: u16 },
    Button { button: u8, down: bool },
    Wheel { x: i8, y: i8 },
    Key { code: String, down: bool },
    Text { text: String },
    Release {},
}

impl Input {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > 256 {
            return None;
        }
        let value: Self = serde_json::from_slice(bytes).ok()?;
        match &value {
            Self::Button { button, .. } if *button > 2 => None,
            Self::Wheel { x, y } if !(-4..=4).contains(x) || !(-4..=4).contains(y) => None,
            Self::Key { code, .. } if key(code).is_none() => None,
            Self::Text { text }
                if text.is_empty()
                    || text.chars().any(char::is_control)
                    || text.encode_utf16().count() > 48 =>
            {
                None
            }
            _ => Some(value),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
struct PhysicalKey {
    scan: u16,
    #[serde(default)]
    extended: bool,
    #[serde(default, rename = "virtual")]
    pause: bool,
    #[serde(default)]
    repeat: bool,
}

fn keymap() -> &'static BTreeMap<String, PhysicalKey> {
    static KEYS: OnceLock<BTreeMap<String, PhysicalKey>> = OnceLock::new();
    KEYS.get_or_init(|| {
        serde_json::from_str(include_str!("../../../packages/protocol/keys.json"))
            .expect("compiled physical key table")
    })
}

fn key(code: &str) -> Option<PhysicalKey> {
    keymap().get(code).copied()
}

fn inject(elements: &[INPUT]) -> Result<(), &'static str> {
    super::session::require_default_desktop().map_err(|_| "input desktop changed")?;
    // SAFETY: elements are initialized INPUT values with type matching their union member.
    if unsafe { SendInput(elements, size_of::<INPUT>() as i32) } != elements.len() as u32 {
        return Err("Windows rejected remote input");
    }
    Ok(())
}

fn keyboard(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}
fn physical_event(key: PhysicalKey, down: bool) -> INPUT {
    let mut flags = if down {
        KEYBD_EVENT_FLAGS(0)
    } else {
        KEYEVENTF_KEYUP
    };
    // Pause has an E1 sequence that KEYEVENTF_EXTENDEDKEY (E0) cannot express.
    if key.pause {
        return keyboard(VK_PAUSE.0, 0, flags);
    }
    if key.extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    keyboard(0, key.scan, flags | KEYEVENTF_SCANCODE)
}
fn mouse(
    mut flags: MOUSE_EVENT_FLAGS,
    data: i32,
    at: Option<(i32, i32)>,
) -> Result<(), &'static str> {
    let (dx, dy) = if let Some((x, y)) = at {
        // SAFETY: read-only physical virtual desktop metrics in the DPI-aware host.
        let (left, top, width, height) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        let normalize = |value: i32, start: i32, length: i32| {
            let delta = i64::from(value) - i64::from(start);
            (length > 0 && delta >= 0 && delta < i64::from(length))
                .then(|| ((delta * 65_536 + i64::from(length) - 1) / i64::from(length)) as i32)
        };
        flags |= MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
        (
            normalize(x, left, width).ok_or("virtual desktop changed")?,
            normalize(y, top, height).ok_or("virtual desktop changed")?,
        )
    } else {
        (0, 0)
    };
    inject(&[INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as u32,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }])
}
fn button_flag(button: u8, down: bool) -> MOUSE_EVENT_FLAGS {
    match (button, down) {
        (0, true) => MOUSEEVENTF_LEFTDOWN,
        (0, false) => MOUSEEVENTF_LEFTUP,
        (1, true) => MOUSEEVENTF_MIDDLEDOWN,
        (1, false) => MOUSEEVENTF_MIDDLEUP,
        (2, true) => MOUSEEVENTF_RIGHTDOWN,
        _ => MOUSEEVENTF_RIGHTUP,
    }
}
fn coordinate(sample: u16, start: i32, end: i32) -> i32 {
    start + ((i64::from(sample) * (i64::from(end) - i64::from(start) - 1) + 32767) / 65535) as i32
}

#[derive(Default)]
pub struct Injector {
    keys: BTreeSet<PhysicalKey>,
    buttons: BTreeSet<u8>,
    pointer: Option<(i32, i32)>,
}
impl Injector {
    pub fn release(&mut self) {
        self.pointer = None;
        for pressed in std::mem::take(&mut self.keys) {
            let _ = inject(&[physical_event(pressed, false)]);
        }
        for b in std::mem::take(&mut self.buttons) {
            let _ = mouse(button_flag(b, false), 0, None);
        }
    }

    pub fn apply(&mut self, event: Input, rect: RECT) -> Result<(), &'static str> {
        match event {
            Input::Move { x, y } => {
                super::session::require_default_desktop().map_err(|_| "input desktop changed")?;
                // SAFETY: physical coordinates within the DXGI monitor, in a DPI-aware process.
                let at = (
                    coordinate(x, rect.left, rect.right),
                    coordinate(y, rect.top, rect.bottom),
                );
                unsafe { SetCursorPos(at.0, at.1) }.map_err(|_| "Windows rejected cursor move")?;
                self.pointer = Some(at);
            }
            Input::Button { button, down } => {
                if self.buttons.contains(&button) == down {
                    return Ok(());
                }
                if down && self.pointer.is_none() {
                    return Ok(());
                }
                mouse(button_flag(button, down), 0, self.pointer)?;
                if down {
                    self.buttons.insert(button);
                } else {
                    self.buttons.remove(&button);
                }
            }
            Input::Key { code, down } => {
                let physical = key(&code).ok_or("unsupported key")?;
                let held = self.keys.contains(&physical);
                if held == down && !(down && physical.repeat) {
                    return Ok(());
                }
                if down && !held && self.keys.len() >= 16 {
                    self.release();
                    return Err("pressed key limit");
                }
                inject(&[physical_event(physical, down)])?;
                if down {
                    self.keys.insert(physical);
                } else {
                    self.keys.remove(&physical);
                }
            }
            Input::Text { text } => {
                self.release();
                for unit in text.encode_utf16() {
                    if inject(&[
                        keyboard(0, unit, KEYEVENTF_UNICODE),
                        keyboard(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
                    ])
                    .is_err()
                    {
                        let _ = inject(&[keyboard(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)]);
                        return Err("Windows rejected Unicode input");
                    }
                }
            }
            Input::Wheel { x, y } => {
                if self.pointer.is_none() {
                    return Ok(());
                }
                if x != 0 {
                    mouse(MOUSEEVENTF_HWHEEL, i32::from(x) * 120, self.pointer)?;
                }
                if y != 0 {
                    mouse(MOUSEEVENTF_WHEEL, i32::from(y) * 120, self.pointer)?;
                }
            }
            Input::Release {} => self.release(),
        }
        Ok(())
    }
}
impl Drop for Injector {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strictly_bounded_v1_and_scope_of_input() {
        assert!(Input::parse(br#"{"t":"key","code":"ControlLeft","down":true}"#).is_some());
        assert!(Input::parse(br#"{"t":"key","code":"Fn","down":true}"#).is_none());
        assert!(Input::parse(br#"{"t":"move","x":0,"y":65536}"#).is_none());
        assert!(Input::parse(br#"{"t":"wheel","x":4,"y":-5}"#).is_none());
        assert!(Input::parse(br#"{"t":"release","extra":true}"#).is_none());
        assert!(Input::parse(br#"{"t":"text","text":"\u0001"}"#).is_none());
    }
    #[test]
    fn physical_keyboard_is_complete_and_has_distinct_scan_codes() {
        assert_eq!(keymap().len(), 104);
        let mut seen = BTreeSet::new();
        for (code, key) in keymap() {
            let msg = serde_json::json!({"t":"key", "code":code, "down":true});
            assert!(Input::parse(msg.to_string().as_bytes()).is_some());
            assert!(seen.insert((key.scan, key.extended, key.pause)));
            for down in [true, false] {
                // SAFETY: physical_event initializes the keyboard variant for every key.
                let k = unsafe { physical_event(*key, down).Anonymous.ki };
                assert_eq!(k.dwFlags.contains(KEYEVENTF_KEYUP), !down);
                assert_eq!(k.dwFlags.contains(KEYEVENTF_EXTENDEDKEY), key.extended);
                if code == "Pause" {
                    assert_eq!(k.wVk, VK_PAUSE);
                } else {
                    assert_eq!(k.wVk.0, 0);
                    assert!(k.dwFlags.contains(KEYEVENTF_SCANCODE));
                    assert_eq!(k.wScan, key.scan);
                }
            }
        }
        for (code, scan, extended) in [
            ("Enter", 0x1c, false),
            ("NumpadEnter", 0x1c, true),
            ("Digit1", 0x02, false),
            ("Numpad1", 0x4f, false),
            ("End", 0x4f, true),
            ("NumpadDivide", 0x35, true),
            ("NumpadDecimal", 0x53, false),
            ("Delete", 0x53, true),
            ("MetaRight", 0x5c, true),
            ("ShiftRight", 0x36, false),
            ("ControlRight", 0x1d, true),
            ("NumLock", 0x45, false),
            ("PrintScreen", 0x37, true),
            ("ContextMenu", 0x5d, true),
        ] {
            let k = key(code).unwrap();
            assert_eq!((k.scan, k.extended), (scan, extended), "{code}");
        }
    }
    #[test]
    fn windows_maps_special_keys_without_changing_the_desktop() {
        // MAPVK_VSC_TO_VK_EX distinguishes E0 from non-prefixed keys. Unlike
        // Pause (E1), NumLock maps to a plain 0x45. Digits on the keypad depend
        // on NumLock state, so check their physical positions in reverse.
        for (code, vk) in [
            ("Enter", VK_RETURN),
            ("NumpadEnter", VK_RETURN),
            ("PrintScreen", VK_SNAPSHOT),
            ("ScrollLock", VK_SCROLL),
            ("NumLock", VK_NUMLOCK),
            ("ControlLeft", VK_LCONTROL),
            ("ControlRight", VK_RCONTROL),
            ("ShiftLeft", VK_LSHIFT),
            ("ShiftRight", VK_RSHIFT),
            ("AltLeft", VK_LMENU),
            ("AltRight", VK_RMENU),
            ("MetaLeft", VK_LWIN),
            ("MetaRight", VK_RWIN),
            ("ContextMenu", VK_APPS),
            ("Insert", VK_INSERT),
            ("Home", VK_HOME),
            ("End", VK_END),
            ("Delete", VK_DELETE),
            ("PageUp", VK_PRIOR),
            ("PageDown", VK_NEXT),
            ("ArrowUp", VK_UP),
            ("ArrowDown", VK_DOWN),
            ("ArrowLeft", VK_LEFT),
            ("ArrowRight", VK_RIGHT),
            ("NumpadDivide", VK_DIVIDE),
            ("NumpadAdd", VK_ADD),
            ("NumpadSubtract", VK_SUBTRACT),
            ("NumpadMultiply", VK_MULTIPLY),
        ] {
            let k = key(code).unwrap();
            let scan = u32::from(k.scan) | if k.extended { 0xe000 } else { 0 };
            // SAFETY: read-only translation of an integer scan code.
            assert_eq!(
                unsafe { MapVirtualKeyW(scan, MAPVK_VSC_TO_VK_EX) },
                u32::from(vk.0),
                "{code}"
            );
        }
        for digit in 0..10 {
            let code = format!("Numpad{digit}");
            // SAFETY: same read-only translation in the other direction.
            let scan =
                unsafe { MapVirtualKeyW(u32::from(VK_NUMPAD0.0) + digit, MAPVK_VK_TO_VSC_EX) };
            assert_eq!(scan, u32::from(key(&code).unwrap().scan), "{code}");
        }
    }

    #[test]
    fn physical_pixel_mapping_includes_negative_monitor_origin() {
        assert_eq!(coordinate(0, -1920, 0), -1920);
        assert_eq!(coordinate(65535, -1920, 0), -1);
        assert_eq!(coordinate(65535, 0, 1080), 1079);
    }
}

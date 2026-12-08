use serde::Deserialize;
use std::{collections::BTreeSet, mem::size_of};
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

fn key(code: &str) -> Option<(u16, bool)> {
    let b = code.as_bytes();
    if let [b'K', b'e', b'y', a @ b'A'..=b'Z'] = b {
        return Some((u16::from(*a), false));
    }
    if let [b'D', b'i', b'g', b'i', b't', a @ b'0'..=b'9'] = b {
        return Some((u16::from(*a), false));
    }
    if let Some(s) = code.strip_prefix('F')
        && let Ok(n) = s.parse::<u16>()
        && (1..=12).contains(&n)
        && s.len() == n.to_string().len()
    {
        return Some((VK_F1.0 + n - 1, false));
    }
    Some(match code {
        "AltLeft" => (VK_LMENU.0, false),
        "AltRight" => (VK_RMENU.0, true),
        "ShiftLeft" => (VK_LSHIFT.0, false),
        "ShiftRight" => (VK_RSHIFT.0, false),
        "ControlLeft" => (VK_LCONTROL.0, false),
        "ControlRight" => (VK_RCONTROL.0, true),
        "ArrowLeft" => (VK_LEFT.0, true),
        "ArrowRight" => (VK_RIGHT.0, true),
        "ArrowUp" => (VK_UP.0, true),
        "ArrowDown" => (VK_DOWN.0, true),
        "Home" => (VK_HOME.0, true),
        "End" => (VK_END.0, true),
        "PageUp" => (VK_PRIOR.0, true),
        "PageDown" => (VK_NEXT.0, true),
        "Insert" => (VK_INSERT.0, true),
        "Delete" => (VK_DELETE.0, true),
        "Enter" => (VK_RETURN.0, false),
        "Backspace" => (VK_BACK.0, false),
        "Escape" => (VK_ESCAPE.0, false),
        "Tab" => (VK_TAB.0, false),
        "Space" => (VK_SPACE.0, false),
        "Minus" => (VK_OEM_MINUS.0, false),
        "Equal" => (VK_OEM_PLUS.0, false),
        "BracketLeft" => (VK_OEM_4.0, false),
        "BracketRight" => (VK_OEM_6.0, false),
        "Backslash" => (VK_OEM_5.0, false),
        "Semicolon" => (VK_OEM_1.0, false),
        "Quote" => (VK_OEM_7.0, false),
        "Backquote" => (VK_OEM_3.0, false),
        "Comma" => (VK_OEM_COMMA.0, false),
        "Period" => (VK_OEM_PERIOD.0, false),
        "Slash" => (VK_OEM_2.0, false),
        _ => return None,
    })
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
fn keys(vk: u16, extended: bool, down: bool) -> Result<(), &'static str> {
    let flags = if down {
        KEYBD_EVENT_FLAGS(0)
    } else {
        KEYEVENTF_KEYUP
    } | if extended {
        KEYEVENTF_EXTENDEDKEY
    } else {
        KEYBD_EVENT_FLAGS(0)
    };
    inject(&[keyboard(vk, 0, flags)])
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
    keys: BTreeSet<(u16, bool)>,
    buttons: BTreeSet<u8>,
    pointer: Option<(i32, i32)>,
}
impl Injector {
    pub fn release(&mut self) {
        self.pointer = None;
        for (vk, ext) in std::mem::take(&mut self.keys) {
            let _ = keys(vk, ext, false);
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
                let (vk, ext) = key(&code).ok_or("unsupported key")?;
                if self.keys.contains(&(vk, ext)) == down {
                    return Ok(());
                }
                if down && self.keys.len() >= 16 {
                    self.release();
                    return Err("pressed key limit");
                }
                keys(vk, ext, down)?;
                if down {
                    self.keys.insert((vk, ext));
                } else {
                    self.keys.remove(&(vk, ext));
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
        assert!(Input::parse(br#"{"t":"key","code":"MetaLeft","down":true}"#).is_none());
        assert!(Input::parse(br#"{"t":"move","x":0,"y":65536}"#).is_none());
        assert!(Input::parse(br#"{"t":"wheel","x":4,"y":-5}"#).is_none());
        assert!(Input::parse(br#"{"t":"release","extra":true}"#).is_none());
        assert!(Input::parse(br#"{"t":"text","text":"\u0001"}"#).is_none());
    }
    #[test]
    fn physical_pixel_mapping_includes_negative_monitor_origin() {
        assert_eq!(coordinate(0, -1920, 0), -1920);
        assert_eq!(coordinate(65535, -1920, 0), -1);
        assert_eq!(coordinate(65535, 0, 1080), 1079);
    }
}

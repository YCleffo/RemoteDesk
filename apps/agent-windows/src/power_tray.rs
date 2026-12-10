//! Explicit local tray-only timer. No remote endpoint or background persistence.
use super::power_timer::{Action, PRESETS, Scheduler, Tick};
use std::{
    cell::RefCell,
    ffi::OsString,
    mem::size_of,
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::Instant,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, POINT},
        System::{
            Power::{GetPwrCapabilities, SYSTEM_POWER_CAPABILITIES},
            SystemInformation::GetSystemDirectoryW,
            Threading::CreateMutexW,
        },
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{PCWSTR, w},
};

pub const SCHEDULE: i32 = 2;
pub const CANCEL: i32 = 3;

pub struct Instance(HANDLE);
impl Instance {
    pub fn acquire() -> windows::core::Result<Self> {
        // SAFETY: this is a local session mutex; keep the handle for the tray lifetime.
        unsafe {
            let handle = CreateMutexW(None, false, w!("Local\\RemoteDesk.Tray"))?;
            let exists = GetLastError() == ERROR_ALREADY_EXISTS;
            let instance = Self(handle);
            if exists {
                return Err(windows::core::Error::from_hresult(
                    windows::core::HRESULT::from_win32(ERROR_ALREADY_EXISTS.0),
                ));
            }
            Ok(instance)
        }
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[derive(Default)]
struct Ui {
    enabled: bool,
    scheduler: Scheduler,
    message: String,
    child: Option<Child>,
    prompting: bool,
}
thread_local! { static STATE: RefCell<Ui> = RefCell::new(Ui::default()); }
pub fn configure(enabled: bool) {
    STATE.with_borrow_mut(|s| {
        *s = Ui {
            enabled,
            ..Default::default()
        };
    });
}
pub fn disable() {
    STATE.with_borrow_mut(|s| {
        s.enabled = false;
        s.scheduler.cancel();
    });
}
pub fn cancel_for_transition() {
    STATE.with_borrow_mut(|s| {
        if s.scheduler.cancel() {
            s.message = "Таймер отменён при изменении состояния питания".into();
        }
    });
}
fn hibernate_available() -> bool {
    // SAFETY: fixed-size documented Windows capability structure, no changes to settings.
    let mut caps = SYSTEM_POWER_CAPABILITIES::default();
    (unsafe { GetPwrCapabilities(&mut caps) }) && caps.SystemS4 && caps.HiberFilePresent
}
fn status(s: &Ui) -> String {
    if let Some((action, left)) = s.scheduler.remaining(Instant::now()) {
        let seconds = left.as_secs() + u64::from(left.subsec_nanos() != 0);
        format!(
            "{} через {:02}:{:02}:{:02}",
            action.label(),
            seconds / 3600,
            (seconds / 60) % 60,
            seconds % 60
        )
    } else if s.child.is_some() {
        "Команда питания отправлена в Windows".into()
    } else if !s.message.is_empty() {
        s.message.clone()
    } else {
        "Таймер питания не задан".into()
    }
}
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
fn append(menu: HMENU, id: usize, text: &str, enabled: bool) -> windows::core::Result<()> {
    let text = wide(text);
    // SAFETY: AppendMenuW copies the temporary NUL-terminated menu string.
    unsafe {
        AppendMenuW(
            menu,
            MF_STRING | if enabled { MF_ENABLED } else { MF_GRAYED },
            id,
            PCWSTR(text.as_ptr()),
        )
    }
}
pub fn append_items(menu: HMENU) -> windows::core::Result<()> {
    STATE.with_borrow(|s| {
        if !s.enabled {
            return Ok(());
        }
        append(menu, 0, &status(s), false)?;
        append(
            menu,
            SCHEDULE as usize,
            "Настроить таймер питания…",
            s.scheduler.remaining(Instant::now()).is_none() && s.child.is_none() && !s.prompting,
        )?;
        append(
            menu,
            CANCEL as usize,
            "Отменить таймер питания",
            s.scheduler.remaining(Instant::now()).is_some(),
        )
    })
}
struct Menu(HMENU);
impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}
fn choose(hwnd: HWND, items: &[(usize, String, bool)]) -> Option<usize> {
    // SAFETY: local popup menu and cursor position, all resources are thread-local.
    unsafe {
        let menu = Menu(CreatePopupMenu().ok()?);
        for (id, text, enabled) in items {
            append(menu.0, *id, text, *enabled).ok()?;
        }
        let mut pt = POINT::default();
        GetCursorPos(&mut pt).ok()?;
        let _ = SetForegroundWindow(hwnd);
        let id = TrackPopupMenu(
            menu.0,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            None,
        )
        .0;
        (id > 0).then_some(id as usize)
    }
}
fn prompt(hwnd: HWND) -> Option<(Action, u64)> {
    let action = match choose(
        hwnd,
        &[
            (10, "Выключение".into(), true),
            (11, "Перезагрузка".into(), true),
            (12, "Гибернация".into(), hibernate_available()),
        ],
    )? {
        10 => Action::Shutdown,
        11 => Action::Restart,
        12 if hibernate_available() => Action::Hibernate,
        _ => return None,
    };
    let durations = PRESETS
        .iter()
        .map(|m| (*m as usize, format!("{m} мин"), true))
        .collect::<Vec<_>>();
    let minutes = choose(hwnd, &durations)? as u64;
    if !PRESETS.contains(&minutes) {
        return None;
    }
    let text = wide(&format!(
        "{} через {minutes} мин? Сохраните работу. Таймер можно отменить в трее. При выходе из RemoteDesk или блокировке Windows он отменится.",
        action.label()
    ));
    // SAFETY: visible local confirmation with No selected by default.
    let confirmed = unsafe {
        MessageBoxW(
            Some(hwnd),
            PCWSTR(text.as_ptr()),
            w!("RemoteDesk — таймер питания"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        )
    } == IDYES;
    confirmed.then_some((action, minutes))
}
pub fn handle(hwnd: HWND, selection: i32) {
    if selection == CANCEL {
        STATE.with_borrow_mut(|s| {
            if s.enabled && s.scheduler.cancel() {
                s.message = "Таймер питания отменён".into();
            }
        });
    } else if selection == SCHEDULE {
        let can_prompt = STATE.with_borrow_mut(|s| {
            if !s.enabled
                || s.prompting
                || s.child.is_some()
                || s.scheduler.remaining(Instant::now()).is_some()
            {
                return false;
            }
            s.prompting = true;
            true
        });
        if !can_prompt {
            return;
        }
        let choice = prompt(hwnd);
        let valid = super::session::require_console().is_ok();
        STATE.with_borrow_mut(|s| {
            s.prompting = false;
            if s.enabled
                && valid
                && let Some((action, minutes)) = choice
            {
                s.scheduler.schedule(Instant::now(), action, minutes);
                s.message.clear();
            }
        });
    }
}
fn args(action: Action) -> &'static [&'static str] {
    // The delay belongs to our scheduler. A nonzero Windows shutdown timeout
    // implies forced closure, so use zero and never pass /f.
    match action {
        Action::Shutdown => &["/s", "/t", "0"],
        Action::Restart => &["/r", "/t", "0"],
        Action::Hibernate => &["/h"],
    }
}
fn dispatch(action: Action) -> std::io::Result<Child> {
    if super::session::require_console().is_err()
        || (action == Action::Hibernate && !hibernate_available())
    {
        return Err(std::io::Error::other("power action unavailable"));
    }
    // SAFETY: GetSystemDirectoryW fills our bounded UTF-16 buffer.
    let mut buffer = [0u16; 32768];
    let len = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    if len == 0 || len >= buffer.len() {
        return Err(std::io::Error::other("system directory unavailable"));
    }
    let program = PathBuf::from(OsString::from_wide(&buffer[..len])).join("shutdown.exe");
    // Only the fixed local Windows utility and enumerated arguments are used.
    // No shell, arbitrary arguments, remote target, elevation or forced close.
    Command::new(program)
        .args(args(action))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x08000000)
        .spawn()
}
pub fn tick(hwnd: HWND) {
    let tooltip = STATE.with_borrow_mut(|s| {
        if !s.enabled {
            return None;
        }
        if let Some(child) = &mut s.child {
            match child.try_wait() {
                Ok(Some(result)) => {
                    s.child = None;
                    s.message = if result.success() {
                        "Windows приняла команду питания"
                    } else {
                        "Не удалось выполнить команду питания"
                    }
                    .into();
                }
                Ok(None) => {}
                Err(_) => {
                    s.child = None;
                    s.message = "Состояние команды питания неизвестно".into();
                }
            }
        }
        match s.scheduler.tick(Instant::now()) {
            Tick::Due(action) => match dispatch(action) {
                Ok(child) => {
                    s.child = Some(child);
                    s.message = "Команда питания отправлена в Windows".into();
                }
                Err(_) => s.message = "Не удалось выполнить команду питания".into(),
            },
            Tick::Expired => s.message = "Просроченный таймер отменён".into(),
            _ => {}
        }
        Some(format!("RemoteDesk · доступ выключен · {}", status(s)))
    });
    if let Some(tooltip) = tooltip {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_TIP,
            ..Default::default()
        };
        for (dst, src) in data.szTip.iter_mut().take(127).zip(tooltip.encode_utf16()) {
            *dst = src;
        }
        // SAFETY: update only the visible local tray icon.
        unsafe {
            if !Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() {
                disable();
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_local_non_forced_actions() {
        assert_eq!(args(Action::Shutdown), &["/s", "/t", "0"]);
        assert_eq!(args(Action::Restart), &["/r", "/t", "0"]);
        assert_eq!(args(Action::Hibernate), &["/h"]);
    }
}

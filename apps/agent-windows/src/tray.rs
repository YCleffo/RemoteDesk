use crate::desktop_host::{Host, HostApi};
use std::{cell::RefCell, mem::size_of, sync::Arc, time::Duration};
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::{
            LibraryLoader::GetModuleHandleW,
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
                WTSUnRegisterSessionNotification,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{
                MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_F10,
            },
            Shell::*,
            WindowsAndMessaging::*,
        },
    },
    core::{Error, w},
};

const TRAY_MESSAGE: u32 = WM_APP + 1;
const CLASS: windows::core::PCWSTR = w!("RemoteDeskLocalStatus");
const ICON_ID: u32 = 1;
const CLOSE_TIMER: usize = 1;
const SESSION_TIMER: usize = 2;
const STOP_HOTKEY: i32 = 1;
thread_local! { static HOST: RefCell<Option<Arc<Host>>> = const { RefCell::new(None) }; }
fn active_host() -> Option<Arc<Host>> {
    HOST.with(|h| h.borrow().clone())
}
fn stop_host() {
    if let Some(host) = active_host() {
        host.stop();
    }
}

fn stop_on_session_event(event: u32) -> bool {
    matches!(
        event,
        WTS_SESSION_LOCK
            | WTS_SESSION_LOGOFF
            | WTS_CONSOLE_DISCONNECT
            | WTS_REMOTE_DISCONNECT
            | WTS_SESSION_TERMINATE
    )
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: this is called by the Win32 message loop with a valid window handle.
    unsafe {
        match msg {
            WM_HOTKEY if wp.0 == STOP_HOTKEY as usize => {
                if let Some(host) = active_host() {
                    host.stop_session();
                }
                LRESULT(0)
            }
            WM_CLOSE | WM_DESTROY => {
                stop_host();
                super::power_tray::disable();
                PostQuitMessage(0);
                LRESULT(0)
            }
            WM_TIMER => {
                if wp.0 == CLOSE_TIMER
                    || (wp.0 == SESSION_TIMER && super::session::require_console().is_err())
                {
                    stop_host();
                    super::power_tray::disable();
                    PostQuitMessage(0);
                } else if wp.0 == SESSION_TIMER {
                    super::power_tray::tick(hwnd);
                    if let Some(host) = active_host() {
                        let mut tip = NOTIFYICONDATAW {
                            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                            hWnd: hwnd,
                            uID: ICON_ID,
                            uFlags: NIF_TIP,
                            ..Default::default()
                        };
                        for (dst, src) in tip.szTip.iter_mut().zip(host.tooltip().encode_utf16()) {
                            *dst = src;
                        }
                        if !Shell_NotifyIconW(NIM_MODIFY, &tip).as_bool() {
                            host.stop();
                            PostQuitMessage(0);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_POWERBROADCAST => {
                if matches!(
                    wp.0 as u32,
                    PBT_APMSUSPEND | PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND
                ) {
                    super::power_tray::cancel_for_transition();
                    if active_host().is_some() {
                        stop_host();
                        PostQuitMessage(0);
                    }
                }
                LRESULT(1)
            }
            WM_WTSSESSION_CHANGE => {
                if stop_on_session_event(wp.0 as u32) {
                    stop_host();
                    super::power_tray::disable();
                    PostQuitMessage(0);
                }
                LRESULT(0)
            }
            WM_QUERYENDSESSION => LRESULT(1),
            WM_ENDSESSION => {
                if wp.0 != 0 {
                    stop_host();
                    super::power_tray::disable();
                    PostQuitMessage(0);
                }
                LRESULT(0)
            }
            TRAY_MESSAGE => {
                if matches!(lp.0 as u32, WM_RBUTTONUP | WM_LBUTTONUP)
                    && let Ok(menu) = CreatePopupMenu()
                {
                    let host = active_host();
                    let host_state = host.as_ref().map(|host| host.menu(menu));
                    if host_state.is_none() {
                        let _ = AppendMenuW(
                            menu,
                            MF_STRING | MF_GRAYED,
                            0,
                            w!("Remote access disabled"),
                        );
                    }
                    let _ = super::power_tray::append_items(menu);
                    let _ = AppendMenuW(menu, MF_STRING, 1, w!("Exit RemoteDesk"));
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt).is_ok() {
                        let _ = SetForegroundWindow(hwnd);
                        let selection = TrackPopupMenu(
                            menu,
                            TPM_RETURNCMD | TPM_RIGHTBUTTON,
                            pt.x,
                            pt.y,
                            Some(0),
                            hwnd,
                            None,
                        );
                        if selection.0 == 1 {
                            stop_host();
                            super::power_tray::disable();
                            PostQuitMessage(0);
                        } else {
                            if let (Some(host), Some(state)) = (host, host_state) {
                                host.select(state, selection.0);
                            }
                            super::power_tray::handle(hwnd, selection.0);
                        }
                        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
                    }
                    let _ = DestroyMenu(menu);
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

pub fn run(
    auto_close: Option<Duration>,
    host: Option<(Arc<Host>, HostApi)>,
) -> windows::core::Result<()> {
    let _instance = super::power_tray::Instance::acquire()?;
    // Bounded tray tests never expose power scheduling actions.
    super::power_tray::configure(auto_close.is_none());
    // SAFETY: all window and shell resources are created and destroyed on
    // this thread. The tray performs no capture, network or input operation.
    unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let class = WNDCLASSW {
            hInstance: instance,
            lpfnWndProc: Some(window_proc),
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(Error::from_thread());
        }
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("RemoteDesk"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        ) {
            Ok(hwnd) => hwnd,
            Err(e) => {
                let _ = UnregisterClassW(CLASS, Some(instance));
                return Err(e);
            }
        };
        let mut worker = None;
        let mut hotkey = false;
        let result = (|| {
            let icon = LoadIconW(None, IDI_APPLICATION)?;
            let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
            if taskbar_created == 0 {
                return Err(Error::from_thread());
            }
            let mut data = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: ICON_ID,
                uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                uCallbackMessage: TRAY_MESSAGE,
                hIcon: icon,
                ..Default::default()
            };
            for (dst, src) in data.szTip.iter_mut().zip(
                host.as_ref()
                    .map_or("RemoteDesk - remote access disabled", |(h, _)| h.tooltip())
                    .encode_utf16(),
            ) {
                *dst = src;
            }
            if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                return Err(Error::from_thread());
            }
            let loop_result = (|| {
                // Refuse to run without session change notifications.
                WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION)?;
                let session_result = (|| {
                    if SetTimer(Some(hwnd), SESSION_TIMER, 1000, None) == 0 {
                        return Err(Error::from_thread());
                    }
                    if let Some(duration) = auto_close
                        && SetTimer(Some(hwnd), CLOSE_TIMER, duration.as_millis() as u32, None) == 0
                    {
                        return Err(Error::from_thread());
                    }
                    if let Some((host, api)) = host {
                        hotkey = RegisterHotKey(
                            Some(hwnd),
                            STOP_HOTKEY,
                            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                            u32::from(VK_F10.0),
                        )
                        .is_ok();
                        HOST.with(|slot| *slot.borrow_mut() = Some(host.clone()));
                        worker = Some(std::thread::spawn(move || host.serve(api)));
                        println!(
                            "RemoteDesk Host is visible in the tray. Open its menu to approve or stop a session."
                        );
                        if hotkey {
                            println!("Ctrl+Alt+F10 stops the current session.");
                        }
                    } else {
                        println!(
                            "RemoteDesk tray active; remote access disabled. Use tray menu to exit."
                        );
                    }
                    let mut msg = MSG::default();
                    loop {
                        let status = GetMessageW(&mut msg, None, 0, 0).0;
                        if status == -1 {
                            return Err(Error::from_thread());
                        }
                        if status == 0 || msg.message == taskbar_created {
                            break;
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    Ok(())
                })();
                stop_host();
                if hotkey {
                    let _ = UnregisterHotKey(Some(hwnd), STOP_HOTKEY);
                }
                if let Some(worker) = worker.take() {
                    let _ = worker.join();
                }
                HOST.with(|slot| slot.borrow_mut().take());
                let _ = KillTimer(Some(hwnd), SESSION_TIMER);
                let _ = KillTimer(Some(hwnd), CLOSE_TIMER);
                let _ = WTSUnRegisterSessionNotification(hwnd);
                session_result
            })();
            super::power_tray::disable();
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            loop_result
        })();
        let _ = DestroyWindow(hwnd);
        let _ = UnregisterClassW(CLASS, Some(instance));
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stop_on_unsafe_session_transition() {
        for event in [
            WTS_SESSION_LOCK,
            WTS_SESSION_LOGOFF,
            WTS_CONSOLE_DISCONNECT,
            WTS_REMOTE_DISCONNECT,
            WTS_SESSION_TERMINATE,
        ] {
            assert!(stop_on_session_event(event));
        }
        assert!(!stop_on_session_event(WTS_SESSION_UNLOCK));
        assert!(!stop_on_session_event(WTS_CONSOLE_CONNECT));
    }
}

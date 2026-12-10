use crate::{
    desktop_host::{Host, HostApi},
    tray_icon::TrayIcon,
    tray_notice::{Notice, Notices},
};
use std::{
    cell::RefCell,
    mem::size_of,
    sync::Arc,
    thread::JoinHandle,
    time::{Duration, Instant},
};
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
    core::{Error, HSTRING, PCWSTR, w},
};

const TRAY_MESSAGE: u32 = WM_APP + 1;
const CLASS: windows::core::PCWSTR = w!("RemoteDeskLocalStatus");
const ICON_ID: u32 = 1;
const CLOSE_TIMER: usize = 1;
const SESSION_TIMER: usize = 2;
const STOP_HOTKEY: i32 = 1;
const TEST_NOTICE: i32 = 4;
const OPEN_SITE: i32 = 5;
struct BrowserLaunch {
    api: HostApi,
    task: Option<JoinHandle<String>>,
}
thread_local! {
    static HOST: RefCell<Option<Arc<Host>>> = const { RefCell::new(None) };
    static SITE: RefCell<Option<BrowserLaunch>> = const { RefCell::new(None) };
    static NOTICES: RefCell<Notices> = RefCell::new(Notices::default());
}
fn request_browser() {
    SITE.with_borrow_mut(|slot| {
        if let Some(launch) = slot
            && launch.task.is_none()
        {
            let api = launch.api.clone();
            launch.task = Some(std::thread::spawn(move || api.browser_link()));
        }
    });
}
fn open_requested_browser(hwnd: HWND) {
    let task = SITE.with_borrow_mut(|slot| {
        let launch = slot.as_mut()?;
        launch
            .task
            .as_ref()?
            .is_finished()
            .then(|| launch.task.take())
            .flatten()
    });
    let Some(url) = task.and_then(|worker| worker.join().ok()) else {
        return;
    };
    if super::session::require_default_desktop().is_err() {
        return;
    }
    let url = HSTRING::from(url);
    // SAFETY: hwnd belongs to the tray and the NUL-terminated URL is restricted to
    // the configured origin and an optional bounded browser proof fragment.
    unsafe {
        if ShellExecuteW(
            Some(hwnd),
            w!("open"),
            PCWSTR(url.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
        .0 as isize
            <= 32
        {
            MessageBoxW(
                Some(hwnd),
                w!("Не удалось открыть браузер."),
                w!("RemoteDesk"),
                MB_OK | MB_ICONWARNING,
            );
        }
    }
}
fn tooltip(host: Option<&Host>) -> String {
    format!(
        "RemoteDesk · {}",
        host.map_or("Удалённый доступ выключен", Host::tooltip)
    )
}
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
                    open_requested_browser(hwnd);
                    if let Some(host) = active_host() {
                        let mut tip = NOTIFYICONDATAW {
                            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                            hWnd: hwnd,
                            uID: ICON_ID,
                            uFlags: NIF_TIP,
                            ..Default::default()
                        };
                        for (dst, src) in tip
                            .szTip
                            .iter_mut()
                            .take(127)
                            .zip(tooltip(Some(&host)).encode_utf16())
                        {
                            *dst = src;
                        }
                        if !Shell_NotifyIconW(NIM_MODIFY, &tip).as_bool() {
                            host.stop();
                            PostQuitMessage(0);
                        } else if let Some(notice) =
                            NOTICES.with_borrow_mut(|n| n.update(Instant::now(), &host.state()))
                        {
                            notice.show(hwnd, ICON_ID);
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
                if matches!(
                    lp.0 as u32,
                    WM_RBUTTONUP | WM_LBUTTONUP | NIN_BALLOONUSERCLICK
                ) && let Ok(menu) = CreatePopupMenu()
                {
                    let host = active_host();
                    let host_state = host.as_ref().map(|host| host.menu(menu));
                    if host_state.is_none() {
                        let _ = AppendMenuW(
                            menu,
                            MF_STRING | MF_GRAYED,
                            0,
                            w!("Удалённый доступ выключен"),
                        );
                    }
                    if host.is_some() {
                        let _ = AppendMenuW(
                            menu,
                            MF_STRING,
                            OPEN_SITE as usize,
                            w!("Открыть RemoteDesk в браузере"),
                        );
                    }
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = super::power_tray::append_items(menu);
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(
                        menu,
                        MF_STRING,
                        TEST_NOTICE as usize,
                        w!("Проверить уведомления"),
                    );
                    let _ = AppendMenuW(menu, MF_STRING, 1, w!("Выход из RemoteDesk"));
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
                        } else if selection.0 == TEST_NOTICE {
                            Notice::Test.show(hwnd, ICON_ID);
                        } else if selection.0 == OPEN_SITE {
                            request_browser();
                        } else {
                            if let (Some(host), Some(state)) = (host, host_state) {
                                host.select(hwnd, state, selection.0);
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
            let icon = TrayIcon::load()?;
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
                hIcon: icon.0,
                ..Default::default()
            };
            for (dst, src) in data
                .szTip
                .iter_mut()
                .take(127)
                .zip(tooltip(host.as_ref().map(|(h, _)| h.as_ref())).encode_utf16())
            {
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
                        SITE.with_borrow_mut(|slot| {
                            *slot = Some(BrowserLaunch {
                                api: api.clone(),
                                task: None,
                            })
                        });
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
                if let Some(task) = SITE
                    .with_borrow_mut(Option::take)
                    .and_then(|launch| launch.task)
                {
                    let _ = task.join();
                }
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

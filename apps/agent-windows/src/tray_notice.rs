use super::desktop_host::{Scope, State};
use std::{
    mem::size_of,
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};
use windows::Win32::{Foundation::HWND, UI::Shell::*};

const OFFLINE_DELAY: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Notice {
    Approval(Scope, bool),
    Sharing(Scope, bool),
    Offline,
    Revoked,
    Test,
}

#[derive(Default)]
pub(crate) struct Notices {
    request: Option<String>,
    sharing: Option<Arc<AtomicBool>>,
    offline_at: Option<Instant>,
    offline_notified: bool,
    revoked_notified: bool,
}

impl Notices {
    pub(crate) fn update(&mut self, now: Instant, state: &State) -> Option<Notice> {
        if !matches!(state, State::Offline) {
            self.offline_at = None;
            self.offline_notified = false;
        }
        match state {
            State::Pending {
                id,
                scope,
                rights,
                decision: None,
                ..
            } if self.request.as_ref() != Some(id) => {
                self.request = Some(id.clone());
                Some(Notice::Approval(*scope, rights.any()))
            }
            State::Sharing {
                scope,
                automatic,
                cancel,
                ..
            } if self
                .sharing
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, cancel)) =>
            {
                self.sharing = Some(cancel.clone());
                Some(Notice::Sharing(*scope, *automatic))
            }
            State::Offline if !self.offline_notified => {
                let since = *self.offline_at.get_or_insert(now);
                if now.saturating_duration_since(since) < OFFLINE_DELAY {
                    return None;
                }
                self.offline_notified = true;
                Some(Notice::Offline)
            }
            State::Revoked if !self.revoked_notified => {
                self.revoked_notified = true;
                Some(Notice::Revoked)
            }
            _ => None,
        }
    }
}

impl Notice {
    fn text(self) -> (&'static str, NOTIFY_ICON_INFOTIP_FLAGS) {
        match self {
            Self::Approval(_, true) => (
                "Запрошено подключение с дополнительными правами. Проверьте разрешения в меню RemoteDesk перед подтверждением.",
                NIIF_WARNING,
            ),
            Self::Approval(Scope::View, false) => (
                "Запрошен просмотр экрана. Нажмите уведомление или откройте меню RemoteDesk, чтобы разрешить или отклонить запрос.",
                NIIF_INFO,
            ),
            Self::Approval(Scope::Control, false) => (
                "Запрошено управление компьютером. Нажмите уведомление или откройте меню RemoteDesk, чтобы разрешить или отклонить запрос.",
                NIIF_INFO,
            ),
            Self::Sharing(Scope::View, true) => (
                "Просмотр экрана разрешён автоматически. Остановить сеанс можно в трее RemoteDesk.",
                NIIF_INFO,
            ),
            Self::Sharing(Scope::Control, true) => (
                "Управление компьютером разрешено автоматически. Остановить сеанс можно в трее RemoteDesk.",
                NIIF_INFO,
            ),
            Self::Sharing(_, false) => (
                "Вы разрешили удалённое подключение. Остановить сеанс можно в трее RemoteDesk.",
                NIIF_INFO,
            ),
            Self::Offline => (
                "Сервер RemoteDesk недоступен. Проверьте сеть и запуск Docker.",
                NIIF_WARNING,
            ),
            Self::Revoked => (
                "Сервер не принял привязку компьютера. Проверьте устройство в RemoteDesk.",
                NIIF_WARNING,
            ),
            Self::Test => (
                "Проверка уведомлений RemoteDesk. Подключение не запускается.",
                NIIF_INFO,
            ),
        }
    }

    pub(crate) fn show(self, window: HWND, icon_id: u32) {
        let (body, severity) = self.text();
        let mut info = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: icon_id,
            uFlags: NIF_INFO,
            dwInfoFlags: severity | NIIF_RESPECT_QUIET_TIME,
            ..Default::default()
        };
        for (dst, src) in info.szInfoTitle.iter_mut().zip("RemoteDesk".encode_utf16()) {
            *dst = src;
        }
        for (dst, src) in info.szInfo.iter_mut().take(255).zip(body.encode_utf16()) {
            *dst = src;
        }
        // SAFETY: window/icon ID refer to our tray icon and the buffers stay live
        // for the full Win32 call. Windows may suppress banner delivery.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &info) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alerts_once_per_request_and_sharing_session() {
        let mut notices = Notices::default();
        let now = Instant::now();
        let pending = State::Pending {
            rights: Default::default(),
            id: "first".into(),
            scope: Scope::Control,
            decision: None,
        };
        assert_eq!(
            notices.update(now, &pending),
            Some(Notice::Approval(Scope::Control, false))
        );
        assert_eq!(notices.update(now, &pending), None);
        let sharing = State::Sharing {
            rights: Default::default(),
            scope: Scope::Control,
            cancel: Arc::new(AtomicBool::new(false)),
            automatic: true,
        };
        assert_eq!(
            notices.update(now, &sharing),
            Some(Notice::Sharing(Scope::Control, true))
        );
        assert_eq!(notices.update(now, &sharing), None);
    }

    #[test]
    fn offline_is_debounced_and_revocation_notifies_once() {
        let mut notices = Notices::default();
        let now = Instant::now();
        assert_eq!(notices.update(now, &State::Offline), None);
        assert_eq!(notices.update(now + OFFLINE_DELAY, &State::Waiting), None);
        assert_eq!(notices.update(now + OFFLINE_DELAY, &State::Offline), None);
        assert_eq!(
            notices.update(now + 2 * OFFLINE_DELAY, &State::Offline),
            Some(Notice::Offline)
        );
        assert_eq!(
            notices.update(now + 3 * OFFLINE_DELAY, &State::Offline),
            None
        );
        assert_eq!(notices.update(now, &State::Revoked), Some(Notice::Revoked));
        assert_eq!(notices.update(now, &State::Revoked), None);
    }
}

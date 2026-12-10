use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};
use windows::core::{HSTRING, PCWSTR, w};
use zeroize::Zeroizing;

const ALLOW: i32 = 10;
const DENY: i32 = 11;
const STOP: i32 = 12;
const ENABLE_AUTO: i32 = 13;
const DISABLE_AUTO: i32 = 14;
const STATUS: i32 = 15;
const PAUSE: i32 = 16;
const RESUME: i32 = 17;
const RECONNECT: i32 = 18;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    View,
    Control,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub candidate: String,
    pub sdp_mid: String,
    #[serde(rename = "sdpMLineIndex")]
    pub index: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub id: String,
    pub scope: Scope,
    pub phase: String,
    pub offer: Option<String>,
    #[serde(default)]
    pub candidates: Vec<Candidate>,
    pub lease_ms: Option<u64>,
}

#[derive(Deserialize)]
pub struct IceServer {
    pub urls: Vec<String>,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub credential: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IceConfig {
    pub ice_servers: Vec<IceServer>,
}

#[derive(Clone)]
pub struct HostApi {
    client: ureq::Agent,
    base: Arc<str>,
    token: Arc<Zeroizing<String>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ApiFailure {
    Ended,
    Unauthorized,
    Temporary,
    Invalid,
}

impl HostApi {
    pub fn new(origin: Option<&str>) -> Result<Self, String> {
        let (base, token) = super::identity::host_identity(origin)?;
        let client = super::identity::http_client(Duration::from_millis(2000), false);
        Ok(Self {
            client,
            token: Arc::new(token),
            base: base.into(),
        })
    }

    fn browser_site(&self) -> &str {
        match self.base.trim_end_matches("/api/v1") {
            "http://127.0.0.1:8080" => "http://127.0.0.1:5173",
            https => https,
        }
    }

    pub(crate) fn browser_link(&self) -> String {
        #[derive(Deserialize)]
        struct Proof {
            proof: String,
        }
        match self.call::<Proof>("/agent/browser-proof", "POST", json!({})) {
            Ok(Some(reply)) if super::identity::valid_token(&reply.proof) => {
                format!("{}/#devices?local={}", self.browser_site(), reply.proof)
            }
            _ => self.browser_site().to_owned(),
        }
    }

    fn reconnect(&mut self) {
        self.client = super::identity::http_client(Duration::from_millis(2000), false);
    }

    fn call<T: DeserializeOwned>(
        &self,
        path: &str,
        method: &str,
        body: Value,
    ) -> Result<Option<T>, ApiFailure> {
        let target = format!("{}{path}", self.base);
        let auth = Zeroizing::new(format!("Bearer {}", self.token.as_str()));
        let mut res = match method {
            "GET" => self
                .client
                .get(target)
                .header("Authorization", auth.as_str())
                .call(),
            "DELETE" => self
                .client
                .delete(target)
                .header("Authorization", auth.as_str())
                .header("X-RemoteDesk-Request", "1")
                .call(),
            _ => self
                .client
                .post(target)
                .header("Authorization", auth.as_str())
                .header("X-RemoteDesk-Request", "1")
                .send_json(body),
        }
        .map_err(|_| ApiFailure::Temporary)?;
        match res.status().as_u16() {
            204 => Ok(None),
            200 => res
                .body_mut()
                .with_config()
                .limit(24 * 1024)
                .read_json()
                .map(Some)
                .map_err(|_| ApiFailure::Invalid),
            401 => Err(ApiFailure::Unauthorized),
            404 => Err(ApiFailure::Ended),
            429 | 502 | 503 | 504 => Err(ApiFailure::Temporary),
            _ => Err(ApiFailure::Invalid),
        }
    }

    fn discover(&self) -> Result<Option<Snapshot>, ApiFailure> {
        self.call("/agent/desktop", "POST", json!({}))
    }

    pub async fn ice(&self, path: String) -> Result<IceConfig, ApiFailure> {
        let api = self.clone();
        tokio::task::spawn_blocking(move || {
            api.call::<IceConfig>(&path, "GET", Value::Null)
                .and_then(|x| x.ok_or(ApiFailure::Invalid))
        })
        .await
        .map_err(|_| ApiFailure::Invalid)?
    }

    pub async fn update(&self, path: String, payload: Value) -> Result<Snapshot, ApiFailure> {
        let api = self.clone();
        tokio::task::spawn_blocking(move || {
            api.call::<Snapshot>(&path, "POST", payload)
                .and_then(|x| x.ok_or(ApiFailure::Invalid))
        })
        .await
        .map_err(|_| ApiFailure::Invalid)?
    }

    fn end(&self, id: &str) {
        let _ = self.call::<Value>(&format!("/agent/desktop/{id}"), "DELETE", Value::Null);
    }
}

#[derive(Clone)]
pub enum State {
    Connecting,
    Paused,
    DesktopUnavailable,
    Waiting,
    Offline,
    Revoked,
    Pending {
        id: String,
        scope: Scope,
        decision: Option<bool>,
    },
    Sharing {
        scope: Scope,
        cancel: Arc<AtomicBool>,
        automatic: bool,
    },
}

struct Lifecycle {
    phase: State,
    generation: u64,
    rejected: Option<String>,
}

pub struct Host {
    stopped: AtomicBool,
    lifecycle: Mutex<Lifecycle>,
    automatic: AtomicBool,
    editing_policy: AtomicBool,
    display: usize,
}

impl Host {
    pub fn new(display: usize) -> Arc<Self> {
        Arc::new(Self {
            stopped: AtomicBool::new(false),
            lifecycle: Mutex::new(Lifecycle {
                phase: State::Connecting,
                generation: 0,
                rejected: None,
            }),
            automatic: AtomicBool::new(false),
            editing_policy: AtomicBool::new(false),
            display,
        })
    }
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.stop_session();
    }
    pub fn stop_session(&self) {
        if let State::Sharing { cancel, .. } = &self.lifecycle.lock().unwrap().phase {
            cancel.store(true, Ordering::Release);
        }
    }
    pub(crate) fn state(&self) -> State {
        self.lifecycle.lock().unwrap().phase.clone()
    }
    fn show(&self, generation: u64, state: State) {
        let mut lifecycle = self.lifecycle.lock().unwrap();
        if lifecycle.generation == generation {
            lifecycle.phase = state;
        }
    }
    fn control(&self, command: i32) {
        let mut lifecycle = self.lifecycle.lock().unwrap();
        if self.stopped.load(Ordering::Acquire) || self.editing_policy.load(Ordering::Acquire) {
            return;
        }
        let paused = matches!(lifecycle.phase, State::Paused);
        if !(command == PAUSE && !paused
            || command == RESUME && paused
            || command == RECONNECT && !paused)
        {
            return;
        }
        match &lifecycle.phase {
            State::Sharing { cancel, .. } => cancel.store(true, Ordering::Release),
            State::Pending { id, .. } => lifecycle.rejected = Some(id.clone()),
            _ => {}
        }
        self.automatic.store(false, Ordering::Release);
        lifecycle.generation = lifecycle.generation.wrapping_add(1);
        lifecycle.phase = if command == PAUSE {
            State::Paused
        } else {
            State::Connecting
        };
    }
    pub fn tooltip(&self) -> &'static str {
        self.status(&self.state())
    }
    fn status(&self, state: &State) -> &'static str {
        match state {
            State::Connecting => "Подключение к серверу",
            State::Paused => "Удалённый доступ приостановлен",
            State::DesktopUnavailable => "Рабочий стол Windows недоступен",
            State::Waiting if self.automatic.load(Ordering::Acquire) => {
                "Ожидание запросов · доступ без подтверждения включён"
            }
            State::Waiting => "Ожидание запросов",
            State::Offline => "Сервер RemoteDesk недоступен",
            State::Revoked => "Сервер отклонил привязку компьютера",
            State::Pending { .. } => "Входящий запрос · откройте меню",
            State::Sharing {
                scope: Scope::View, ..
            } => "Идёт просмотр экрана",
            State::Sharing {
                scope: Scope::Control,
                ..
            } => "Идёт удалённое управление",
        }
    }
    pub fn menu(&self, menu: HMENU) -> State {
        let state = self.state();
        let add = |flag, id, text: &str| {
            let wide = HSTRING::from(text);
            // SAFETY: caller owns the popup menu and Win32 copies the label.
            let _ = unsafe { AppendMenuW(menu, flag, id, PCWSTR(wide.as_ptr())) };
        };
        add(MF_STRING | MF_GRAYED, 0, self.status(&state));
        match &state {
            State::Pending {
                scope,
                decision: None,
                ..
            } => {
                add(
                    MF_STRING,
                    ALLOW as usize,
                    match scope {
                        Scope::View => "Разрешить просмотр один раз",
                        Scope::Control => "Разрешить управление один раз",
                    },
                );
                add(MF_STRING, DENY as usize, "Отклонить запрос");
            }
            State::Sharing { .. } => add(MF_STRING, STOP as usize, "Завершить сеанс"),
            _ => {}
        }
        if self.automatic.load(Ordering::Acquire) {
            add(
                MF_STRING,
                DISABLE_AUTO as usize,
                "Отключить доступ без подтверждения",
            );
        } else if matches!(state, State::Waiting) && !self.editing_policy.load(Ordering::Acquire) {
            add(
                MF_STRING,
                ENABLE_AUTO as usize,
                "Разрешить доступ без подтверждения…",
            );
        }
        add(MF_SEPARATOR, 0, "");
        add(MF_STRING, STATUS as usize, "Состояние агента…");
        if matches!(state, State::Paused) {
            add(MF_STRING, RESUME as usize, "Возобновить доступ");
        } else {
            add(MF_STRING, PAUSE as usize, "Приостановить доступ");
            add(MF_STRING, RECONNECT as usize, "Переподключиться к серверу");
        }
        state
    }
    pub fn select(&self, hwnd: HWND, menu_state: State, selection: i32) {
        if matches!(selection, PAUSE | RESUME | RECONNECT) {
            self.control(selection);
            return;
        }
        if selection == STATUS {
            let note = HSTRING::from(format!(
                "{}\nМонитор: {}\nДоступ без подтверждения: {}",
                self.tooltip(),
                self.display,
                if self.automatic.load(Ordering::Acquire) {
                    "включён"
                } else {
                    "выключен"
                }
            ));
            // SAFETY: hwnd is owned by the tray and the NUL-terminated text lives through the dialog.
            unsafe {
                MessageBoxW(
                    Some(hwnd),
                    PCWSTR(note.as_ptr()),
                    w!("RemoteDesk — состояние"),
                    MB_OK | MB_ICONINFORMATION,
                );
            }
            return;
        }
        let mut lifecycle = self.lifecycle.lock().unwrap();
        let state = &mut lifecycle.phase;
        if selection == DISABLE_AUTO {
            self.automatic.store(false, Ordering::Release);
            if let State::Sharing {
                automatic: true,
                cancel,
                ..
            } = &*state
            {
                cancel.store(true, Ordering::Release);
            }
            return;
        }
        if selection == ENABLE_AUTO {
            // Policy can only be enabled when no remote input is active. Block
            // approval while the local dialog is open, including its message loop.
            if !matches!(menu_state, State::Waiting)
                || !matches!(*state, State::Waiting)
                || self.stopped.load(Ordering::Acquire)
                || super::session::require_default_desktop().is_err()
                || self.editing_policy.swap(true, Ordering::AcqRel)
            {
                return;
            }
            drop(lifecycle);
            // SAFETY: hwnd owns the visible tray; strings are static and No is the default.
            let confirmed = unsafe {
                MessageBoxW(
                    Some(hwnd),
                    w!(
                        "Разрешить вашему аккаунту просмотр и управление этим монитором без нажатия кнопки на ПК? Режим действует до закрытия агента или блокировки Windows. Его можно отключить в меню RemoteDesk."
                    ),
                    w!("RemoteDesk — доступ без подтверждения"),
                    MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
                )
            } == IDYES;
            let lifecycle = self.lifecycle.lock().unwrap();
            if confirmed
                && matches!(lifecycle.phase, State::Waiting | State::Offline)
                && !self.stopped.load(Ordering::Acquire)
                && super::session::require_default_desktop().is_ok()
            {
                self.automatic.store(true, Ordering::Release);
            }
            self.editing_policy.store(false, Ordering::Release);
            return;
        }
        match (menu_state, state) {
            (State::Pending { id: shown, .. }, State::Pending { id, decision, .. })
                if shown == *id && decision.is_none() && matches!(selection, ALLOW | DENY) =>
            {
                *decision = Some(selection == ALLOW)
            }
            (State::Sharing { cancel: shown, .. }, State::Sharing { cancel, .. })
                if selection == STOP && Arc::ptr_eq(&shown, cancel) =>
            {
                cancel.store(true, Ordering::Release)
            }
            _ => {}
        }
    }

    pub fn serve(&self, mut api: HostApi) {
        let mut api_generation = 0;
        while !self.stopped.load(Ordering::Acquire) {
            let (generation, suspended, rejected) = {
                let mut lifecycle = self.lifecycle.lock().unwrap();
                (
                    lifecycle.generation,
                    matches!(lifecycle.phase, State::Paused | State::Revoked),
                    lifecycle.rejected.take(),
                )
            };
            if let Some(id) = rejected {
                api.end(&id);
            }
            if suspended {
                self.wait_for_poll(generation);
                continue;
            }
            if super::session::require_default_desktop().is_err() {
                self.show(generation, State::DesktopUnavailable);
                self.wait_for_poll(generation);
                continue;
            }
            if api_generation != generation {
                api.reconnect();
                api_generation = generation;
            }
            let reply = api.discover();
            if self.lifecycle.lock().unwrap().generation != generation {
                if let Ok(Some(req)) = reply
                    && uuid(&req.id)
                {
                    api.end(&req.id);
                }
                continue;
            }
            match reply {
                Ok(Some(req)) if req.phase == "awaiting-approval" && uuid(&req.id) => {
                    if let Some(cancel) = self.approval(generation, &req) {
                        if let Err(reason) =
                            super::desktop_peer::serve(&api, &req, self.display, cancel)
                        {
                            eprintln!("RemoteDesk Host: {reason}");
                        }
                        api.end(&req.id);
                        self.show(generation, State::Waiting);
                    } else if matches!(
                        self.state(),
                        State::Pending {
                            decision: Some(false),
                            ..
                        }
                    ) {
                        api.end(&req.id);
                        self.show(generation, State::Waiting);
                    }
                }
                Ok(_) | Err(ApiFailure::Ended) => self.show(generation, State::Waiting),
                Err(ApiFailure::Unauthorized) => self.show(generation, State::Revoked),
                Err(_) => self.show(generation, State::Offline),
            }
            self.wait_for_poll(generation);
        }
    }

    fn wait_for_poll(&self, generation: u64) {
        for _ in 0..4 {
            if self.stopped.load(Ordering::Acquire)
                || self.lifecycle.lock().unwrap().generation != generation
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn approval(&self, generation: u64, req: &Snapshot) -> Option<Arc<AtomicBool>> {
        let mut lifecycle = self.lifecycle.lock().unwrap();
        if self.stopped.load(Ordering::Acquire)
            || self.editing_policy.load(Ordering::Acquire)
            || lifecycle.generation != generation
            || matches!(lifecycle.phase, State::Paused | State::Revoked)
        {
            return None;
        }
        let state = &mut lifecycle.phase;
        let automatic = self.automatic.load(Ordering::Acquire);
        let mut approved = false;
        if let State::Pending {
            id,
            scope,
            decision,
        } = &*state
            && *id == req.id
            && *scope == req.scope
        {
            if *decision == Some(false) {
                return None;
            }
            approved = *decision == Some(true);
        }
        if automatic || approved {
            let cancel = Arc::new(AtomicBool::new(false));
            *state = State::Sharing {
                scope: req.scope,
                cancel: cancel.clone(),
                automatic: automatic && !approved,
            };
            return Some(cancel);
        }
        if !matches!(&*state, State::Pending { id, scope, .. } if *id == req.id && *scope == req.scope)
        {
            *state = State::Pending {
                id: req.id.clone(),
                scope: req.scope,
                decision: None,
            };
        }
        None
    }
}

fn uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Snapshot {
        Snapshot {
            id: "00000000-0000-0000-0000-000000000001".into(),
            scope: Scope::Control,
            phase: "awaiting-approval".into(),
            offer: None,
            candidates: vec![],
            lease_ms: None,
        }
    }

    #[test]
    fn automatic_access_is_off_by_default_and_revocation_stops_that_session() {
        let host = Host::new(0);
        let req = request();
        assert!(host.approval(0, &req).is_none());
        let pending = host.state();
        assert!(matches!(pending, State::Pending { decision: None, .. }));
        host.automatic.store(true, Ordering::Release);
        let stop = host
            .approval(0, &req)
            .expect("owner enabled automatic access");
        assert!(!stop.load(Ordering::Acquire));
        host.select(HWND::default(), host.state(), DISABLE_AUTO);
        assert!(stop.load(Ordering::Acquire));
        host.show(0, State::Waiting);
        assert!(host.approval(0, &req).is_none());
    }

    #[test]
    fn remote_request_cannot_start_during_local_policy_confirmation() {
        let host = Host::new(0);
        host.editing_policy.store(true, Ordering::Release);
        assert!(host.approval(0, &request()).is_none());
        assert!(matches!(host.state(), State::Connecting));
    }

    #[test]
    fn pause_ends_sharing_and_rejects_stale_results() {
        let host = Host::new(0);
        let req = request();
        host.automatic.store(true, Ordering::Release);
        let stop = host.approval(0, &req).unwrap();
        host.control(PAUSE);
        assert!(stop.load(Ordering::Acquire));
        assert!(matches!(host.state(), State::Paused));
        host.show(0, State::Waiting);
        assert!(matches!(host.state(), State::Paused));
        assert!(host.approval(1, &req).is_none());
        host.control(RESUME);
        assert!(matches!(host.state(), State::Connecting));
        assert!(!host.automatic.load(Ordering::Acquire));
        assert!(host.approval(2, &req).is_none());
        assert!(matches!(
            host.state(),
            State::Pending { decision: None, .. }
        ));
    }

    #[test]
    fn reconnect_invalidates_the_pending_request_and_old_menu() {
        let host = Host::new(0);
        assert!(host.approval(0, &request()).is_none());
        let menu = host.state();
        host.control(RECONNECT);
        host.select(HWND::default(), menu, ALLOW);
        assert!(matches!(host.state(), State::Connecting));
        assert!(host.approval(0, &request()).is_none());
        assert_eq!(
            host.lifecycle.lock().unwrap().rejected.as_deref(),
            Some(request().id.as_str())
        );
    }
}

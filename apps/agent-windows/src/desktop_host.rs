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

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DataRights {
    pub list: bool,
    pub read: bool,
    pub write: bool,
    pub folders: bool,
    pub replace: bool,
    pub clipboard: bool,
}

impl DataRights {
    pub fn any(self) -> bool {
        self != Self::default()
    }

    pub fn valid(self, scope: Scope) -> bool {
        !self.any()
            || (scope == Scope::Control
                && (!(self.read || self.write) || self.list)
                && (!(self.folders || self.replace) || self.write))
    }

    fn labels(self) -> impl Iterator<Item = &'static str> {
        [
            (self.list, "Папка обмена: %USERPROFILE%\\RemoteDesk Share"),
            (self.list, "Показывать список файлов и папок"),
            (self.read, "Читать файлы с ПК"),
            (self.write, "Записывать новые файлы на ПК"),
            (self.folders, "Создавать папки"),
            (self.replace, "Заменять существующие файлы"),
            (self.clipboard, "Буфер обмена в обе стороны"),
        ]
        .into_iter()
        .filter_map(|(enabled, label)| enabled.then_some(label))
    }
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub candidate: String,
    pub sdp_mid: String,
    #[serde(rename = "sdpMLineIndex")]
    pub index: u16,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    #[default]
    #[serde(rename = "")]
    Balanced,
    Economy,
    Detail,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct VideoOptions {
    pub quality: Quality,
    pub fps: u8,
    pub max_kbps: u16,
    pub software: bool,
}

impl VideoOptions {
    pub fn valid(self, version: u8) -> bool {
        match version {
            0 => self == Self::default(),
            1 => {
                matches!(self.fps, 0 | 10 | 15 | 20 | 24 | 30)
                    && matches!(
                        self.max_kbps,
                        0 | 500 | 750 | 1000 | 1500 | 2000 | 2500 | 3000 | 4000
                    )
            }
            _ => false,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    #[serde(default)]
    pub poll_after_ms: u16,
    #[serde(default)]
    pub restart_capable: bool,
    #[serde(default)]
    pub ice_generation: u8,
    pub id: String,
    pub scope: Scope,
    #[serde(default)]
    pub data: DataRights,
    #[serde(default)]
    pub audio: bool,
    #[serde(default)]
    pub monitors: u8,
    #[serde(default)]
    pub monitor: u8,
    #[serde(default)]
    pub audio_muted: bool,
    #[serde(default)]
    pub direct_only: bool,
    #[serde(flatten)]
    pub video: VideoOptions,
    #[serde(default)]
    pub media_version: u8,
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
                .limit(32 * 1024)
                .read_json()
                .map(Some)
                .map_err(|_| ApiFailure::Invalid),
            401 => Err(ApiFailure::Unauthorized),
            404 => Err(ApiFailure::Ended),
            429 | 502 | 503 | 504 => Err(ApiFailure::Temporary),
            _ => Err(ApiFailure::Invalid),
        }
    }

    fn discover(&self, monitors: usize) -> Result<Option<Snapshot>, ApiFailure> {
        self.call(
            "/agent/desktop",
            "POST",
            json!({"dataVersion":1,"mediaVersion":1,"monitorCount":monitors}),
        )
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

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct ExtraRights {
    pub data: DataRights,
    pub audio: bool,
    pub monitors: u8,
}
impl ExtraRights {
    pub fn any(self) -> bool {
        self != Self::default()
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
        rights: ExtraRights,
        decision: Option<bool>,
    },
    Sharing {
        scope: Scope,
        rights: ExtraRights,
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
    displays: Vec<super::capture::Monitor>,
}

impl Host {
    pub fn new(displays: Vec<super::capture::Monitor>) -> Arc<Self> {
        assert!((1..=8).contains(&displays.len()));
        Arc::new(Self {
            stopped: AtomicBool::new(false),
            lifecycle: Mutex::new(Lifecycle {
                phase: State::Connecting,
                generation: 0,
                rejected: None,
            }),
            automatic: AtomicBool::new(false),
            editing_policy: AtomicBool::new(false),
            displays,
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
        if let State::Pending { rights, .. } | State::Sharing { rights, .. } = &state {
            if rights.monitors > 1 {
                add(
                    MF_STRING | MF_GRAYED,
                    0,
                    &format!("Переключение между мониторами ({})", rights.monitors),
                );
            } else {
                add(
                    MF_STRING | MF_GRAYED,
                    0,
                    &format!("Только монитор с индексом {}", self.displays[0].index),
                );
            }
            if rights.audio {
                add(
                    MF_STRING | MF_GRAYED,
                    0,
                    "Передавать весь звук воспроизведения ПК",
                );
            }
            for label in rights.data.labels() {
                add(MF_STRING | MF_GRAYED, 0, label);
            }
        }
        match &state {
            State::Pending {
                scope,
                rights,
                decision: None,
                ..
            } => {
                add(
                    MF_STRING,
                    ALLOW as usize,
                    match scope {
                        Scope::View if rights.any() => {
                            "Разрешить просмотр и указанные права один раз"
                        }
                        Scope::View => "Разрешить просмотр один раз",
                        Scope::Control if rights.any() => {
                            "Разрешить управление и указанные права один раз"
                        }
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
                self.displays[0].index,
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
                        "Разрешить вашему аккаунту просмотр и управление этим монитором без нажатия кнопки на ПК? Режим действует до закрытия агента или блокировки Windows. Другие мониторы, звук, файлы и буфер обмена всегда требуют подтверждения. Режим отключается в меню RemoteDesk."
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
            (
                State::Pending {
                    id: shown,
                    scope: shown_scope,
                    rights: shown_rights,
                    ..
                },
                State::Pending {
                    id,
                    scope,
                    rights,
                    decision,
                },
            ) if shown == *id
                && shown_scope == *scope
                && shown_rights == *rights
                && decision.is_none()
                && matches!(selection, ALLOW | DENY) =>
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
            let reply = api.discover(self.displays.len());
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
                            super::desktop_peer::serve(&api, &req, self.displays.clone(), cancel)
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
        if !req.video.valid(req.media_version)
            || req.ice_generation != 0
            || req.monitor != 0
            || (req.monitors != 0
                && (req.monitors < 2 || usize::from(req.monitors) != self.displays.len()))
            || !req.data.valid(req.scope)
            || !req.offer.as_deref().is_some_and(|offer| {
                super::desktop_peer::only_desktop_offer(offer, req.scope, req.audio)
            })
            || self.stopped.load(Ordering::Acquire)
            || self.editing_policy.load(Ordering::Acquire)
            || lifecycle.generation != generation
            || matches!(lifecycle.phase, State::Paused | State::Revoked)
        {
            return None;
        }
        let state = &mut lifecycle.phase;
        let requested = ExtraRights {
            data: req.data,
            audio: req.audio,
            monitors: req.monitors,
        };
        // A separate local approval is required for every additional right.
        let automatic = !requested.any() && self.automatic.load(Ordering::Acquire);
        let mut approved = false;
        if let State::Pending {
            id,
            scope,
            rights,
            decision,
        } = &*state
            && *id == req.id
            && *scope == req.scope
            && *rights == requested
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
                rights: requested,
                cancel: cancel.clone(),
                automatic: automatic && !approved,
            };
            return Some(cancel);
        }
        if !matches!(&*state, State::Pending { id, scope, rights, .. } if *id == req.id && *scope == req.scope && *rights == requested)
        {
            *state = State::Pending {
                id: req.id.clone(),
                scope: req.scope,
                rights: requested,
                decision: None,
            };
        }
        None
    }
}

pub(crate) fn uuid(value: &str) -> bool {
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
            poll_after_ms: 0,
            restart_capable: false,
            ice_generation: 0,
            id: "00000000-0000-0000-0000-000000000001".into(),
            scope: Scope::Control,
            data: DataRights::default(),
            audio: false,
            monitors: 0,
            monitor: 0,
            audio_muted: false,
            video: VideoOptions::default(),
            direct_only: false,
            media_version: 1,
            phase: "awaiting-approval".into(),
            offer: Some("v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 102\r\na=recvonly\r\na=rtpmap:102 H264/90000\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\n".into()),
            candidates: vec![],
            lease_ms: None,
        }
    }

    #[test]
    fn restart_cannot_create_or_reuse_tray_consent() {
        let host = Host::new(vec![Default::default()]);
        let mut req = request();
        req.restart_capable = true;
        assert!(host.approval(0, &req).is_none());
        host.select(HWND::default(), host.state(), ALLOW);
        req.ice_generation = 1;
        assert!(host.approval(0, &req).is_none());
        host.automatic.store(true, Ordering::Release);
        assert!(host.approval(0, &req).is_none());
    }

    #[test]
    fn video_preferences_are_versioned_and_bounded() {
        let req: Snapshot = serde_json::from_str(r#"{"id":"x","scope":"view","phase":"connecting","directOnly":true,"mediaVersion":1,"quality":"detail","maxKbps":1500,"fps":15,"software":true}"#).unwrap();
        assert_eq!(
            req.video,
            VideoOptions {
                quality: Quality::Detail,
                fps: 15,
                max_kbps: 1500,
                software: true
            }
        );
        assert!(req.direct_only && req.video.valid(req.media_version));
        assert!(!req.video.valid(0));
        assert!(VideoOptions::default().valid(0));
        for options in [
            VideoOptions {
                fps: 60,
                ..req.video
            },
            VideoOptions {
                fps: 1,
                ..req.video
            },
            VideoOptions {
                max_kbps: 5000,
                ..req.video
            },
            VideoOptions {
                max_kbps: 1,
                ..req.video
            },
        ] {
            assert!(!options.valid(1));
        }
    }

    #[test]
    fn monitor_selection_is_a_distinct_explicit_right() {
        let host = Host::new(vec![Default::default(); 2]);
        host.automatic.store(true, Ordering::Release);
        let mut req = request();
        req.monitors = 3;
        assert!(host.approval(0, &req).is_none());
        assert!(matches!(host.state(), State::Connecting));
        req.monitors = 2;
        assert!(host.approval(0, &req).is_none());
        let shown = host.state();
        req.data.list = true;
        assert!(host.approval(0, &req).is_none());
        host.select(HWND::default(), shown, ALLOW);
        assert!(host.approval(0, &req).is_none());
        host.select(HWND::default(), host.state(), ALLOW);
        assert!(host.approval(0, &req).is_some());
    }

    #[test]
    fn audio_requires_its_own_interactive_consent_even_for_view() {
        let host = Host::new(vec![Default::default()]);
        host.automatic.store(true, Ordering::Release);
        let mut req = request();
        req.scope = Scope::View;
        req.offer = Some("v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 102\r\na=recvonly\r\na=rtpmap:102 H264/90000\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=recvonly\r\na=rtpmap:111 opus/48000/2\r\n".into());
        assert!(host.approval(0, &req).is_none());
        assert!(matches!(host.state(), State::Connecting));
        req.audio = true;
        assert!(host.approval(0, &req).is_none());
        assert!(matches!(
            host.state(),
            State::Pending {
                rights: ExtraRights { audio: true, .. },
                ..
            }
        ));
        host.select(HWND::default(), host.state(), ALLOW);
        assert!(host.approval(0, &req).is_some());
        assert!(matches!(
            host.state(),
            State::Sharing {
                rights: ExtraRights { audio: true, .. },
                automatic: false,
                ..
            }
        ));
    }

    #[test]
    fn data_always_needs_exact_local_consent() {
        let host = Host::new(vec![Default::default()]);
        host.automatic.store(true, Ordering::Release);
        let mut req = request();
        req.data.list = true;
        assert!(host.approval(0, &req).is_none());
        let stale = host.state();
        req.data.read = true;
        assert!(host.approval(0, &req).is_none());
        host.select(HWND::default(), stale, ALLOW);
        assert!(host.approval(0, &req).is_none());
        host.select(HWND::default(), host.state(), ALLOW);
        assert!(host.approval(0, &req).is_some());
        assert!(matches!(
            host.state(),
            State::Sharing {
                automatic: false,
                ..
            }
        ));
        host.stop_session();
        req.scope = Scope::View;
        assert!(host.approval(0, &req).is_none());
        req.scope = Scope::Control;
        req.data.list = false;
        assert!(host.approval(0, &req).is_none());
    }
    #[test]
    fn automatic_access_is_off_by_default_and_revocation_stops_that_session() {
        let host = Host::new(vec![Default::default()]);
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
        let host = Host::new(vec![Default::default()]);
        host.editing_policy.store(true, Ordering::Release);
        assert!(host.approval(0, &request()).is_none());
        assert!(matches!(host.state(), State::Connecting));
    }

    #[test]
    fn pause_ends_sharing_and_rejects_stale_results() {
        let host = Host::new(vec![Default::default()]);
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
        let host = Host::new(vec![Default::default()]);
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

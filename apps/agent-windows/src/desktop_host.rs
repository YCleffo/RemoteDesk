use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR};
use zeroize::Zeroizing;

const ALLOW: i32 = 10;
const DENY: i32 = 11;
const STOP: i32 = 12;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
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
    pub fn new() -> Result<Self, String> {
        let token = Arc::new(super::identity::device_token()?);
        let client = super::identity::http_client(Duration::from_millis(2000), false);
        let base = super::identity::api_base()?.into();
        Ok(Self {
            client,
            token,
            base,
        })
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
    },
}

pub struct Host {
    stopped: AtomicBool,
    state: Mutex<State>,
    display: usize,
}

impl Host {
    pub fn new(display: usize) -> Arc<Self> {
        Arc::new(Self {
            stopped: AtomicBool::new(false),
            state: Mutex::new(State::Waiting),
            display,
        })
    }
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.stop_session();
    }
    pub fn stop_session(&self) {
        if let State::Sharing { cancel, .. } = &*self.state.lock().unwrap() {
            cancel.store(true, Ordering::Release);
        }
    }
    fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }
    fn show(&self, state: State) {
        *self.state.lock().unwrap() = state;
    }
    pub fn tooltip(&self) -> &'static str {
        match self.state() {
            State::Waiting => "RemoteDesk Host - waiting for requests",
            State::Offline => "RemoteDesk Host - API unavailable",
            State::Revoked => "RemoteDesk Host - pairing rejected",
            State::Pending { .. } => "RemoteDesk Host - approval requested (open menu)",
            State::Sharing {
                scope: Scope::View, ..
            } => "RemoteDesk Host - sharing screen (open menu to stop)",
            State::Sharing {
                scope: Scope::Control,
                ..
            } => "RemoteDesk Host - remote control (open menu to stop)",
        }
    }
    pub fn menu(&self, menu: HMENU) -> State {
        let state = self.state();
        let add = |flag, id, text: &str| {
            let wide = HSTRING::from(text);
            // SAFETY: caller owns the popup menu and Win32 copies the label.
            let _ = unsafe { AppendMenuW(menu, flag, id, PCWSTR(wide.as_ptr())) };
        };
        add(MF_STRING | MF_GRAYED, 0, self.tooltip());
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
                        Scope::View => "Allow viewing this display once",
                        Scope::Control => "Allow viewing and controlling this display once",
                    },
                );
                add(MF_STRING, DENY as usize, "Decline request");
            }
            State::Sharing { .. } => add(MF_STRING, STOP as usize, "Stop remote session"),
            _ => {}
        }
        state
    }
    pub fn select(&self, menu_state: State, selection: i32) {
        let mut state = self.state.lock().unwrap();
        match (menu_state, &mut *state) {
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

    pub fn serve(&self, api: HostApi) {
        while !self.stopped.load(Ordering::Acquire) {
            if super::session::require_default_desktop().is_err() {
                break;
            }
            match api.discover() {
                Ok(Some(req)) if req.phase == "awaiting-approval" && uuid(&req.id) => {
                    if let Some(cancel) = self.approval(&req) {
                        if let Err(reason) =
                            super::desktop_peer::serve(&api, &req, self.display, cancel)
                        {
                            eprintln!("RemoteDesk Host: {reason}");
                        }
                        api.end(&req.id);
                        self.show(State::Waiting);
                    } else if matches!(
                        self.state(),
                        State::Pending {
                            decision: Some(false),
                            ..
                        }
                    ) {
                        api.end(&req.id);
                        self.show(State::Waiting);
                    }
                }
                Ok(_) | Err(ApiFailure::Ended) => self.show(State::Waiting),
                Err(ApiFailure::Unauthorized) => {
                    self.show(State::Revoked);
                    return;
                }
                Err(_) => self.show(State::Offline),
            }
            for _ in 0..4 {
                if self.stopped.load(Ordering::Acquire) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        self.show(State::Offline);
    }

    fn approval(&self, req: &Snapshot) -> Option<Arc<AtomicBool>> {
        let mut state = self.state.lock().unwrap();
        if self.stopped.load(Ordering::Acquire) {
            return None;
        }
        if let State::Pending {
            id,
            scope,
            decision,
        } = &*state
            && *id == req.id
            && *scope == req.scope
        {
            if *decision != Some(true) {
                return None;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            *state = State::Sharing {
                scope: req.scope,
                cancel: cancel.clone(),
            };
            return Some(cancel);
        }
        *state = State::Pending {
            id: req.id.clone(),
            scope: req.scope,
            decision: None,
        };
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

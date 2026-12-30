use serde::Deserialize;
use std::{io::IsTerminal, time::Duration};
use zeroize::Zeroizing;

const LOCAL_ORIGIN: &str = "http://127.0.0.1:8080";
const SERVICE: &str = "RemoteDesk.Dev.127.0.0.1.8080";
const USER: &str = "device-identity";

#[derive(Deserialize)]
struct Claimed {
    id: String,
    #[serde(rename = "deviceToken")]
    device_token: String,
}

#[derive(Deserialize)]
struct Device {
    id: String,
    name: String,
    revoked: bool,
    #[serde(default)]
    online: bool,
    #[serde(default, rename = "dataVersion")]
    data_version: u8,
}

fn entry() -> Result<keyring::Entry, String> {
    entry_at(&origin()?)
}

fn entry_at(origin: &str) -> Result<keyring::Entry, String> {
    credential_at(origin, USER)
}

fn credential_at(origin: &str, user: &str) -> Result<keyring::Entry, String> {
    let target = if origin == LOCAL_ORIGIN {
        SERVICE.to_owned()
    } else {
        format!("RemoteDesk.{origin}")
    };
    keyring::Entry::new(&target, user).map_err(|_| "Windows credential store unavailable".into())
}

pub fn http_client(timeout: Duration, status_as_error: bool) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(status_as_error)
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_global(Some(timeout))
        .build()
        .into()
}
fn client() -> ureq::Agent {
    http_client(Duration::from_secs(8), true)
}

pub(crate) fn valid_token(token: &str) -> bool {
    token.len() == 43
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn installation_at(origin: &str) -> Result<Zeroizing<String>, String> {
    let slot = credential_at(origin, "installation-identity")?;
    match slot.get_password() {
        Ok(value)
            if value.len() == 64
                && value
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) =>
        {
            return Ok(Zeroizing::new(value));
        }
        Ok(_) => return Err("invalid local installation identifier".into()),
        Err(keyring::Error::NoEntry) => {}
        Err(_) => return Err("could not read local installation identifier".into()),
    }
    let mut random = Zeroizing::new([0u8; 32]);
    getrandom::fill(random.as_mut()).map_err(|_| "could not generate installation identifier")?;
    let digits = b"0123456789abcdef";
    let mut value = Zeroizing::new(String::with_capacity(64));
    for &byte in random.iter() {
        value.push(char::from(digits[(byte >> 4) as usize]));
        value.push(char::from(digits[(byte & 15) as usize]));
    }
    slot.set_password(value.as_str())
        .map_err(|_| "could not store local installation identifier")?;
    Ok(value)
}

pub fn host_identity(override_origin: Option<&str>) -> Result<(String, Zeroizing<String>), String> {
    let origin = match override_origin {
        Some(value) => parse_origin(value)?,
        None => origin()?,
    };
    let token = Zeroizing::new(
        entry_at(&origin)?
            .get_password()
            .map_err(|_| "pair this computer before starting RemoteDesk Host")?,
    );
    if !valid_token(token.as_str()) {
        return Err("stored device credential is invalid".into());
    }
    Ok((format!("{origin}/api/v1"), token))
}

fn origin() -> Result<String, String> {
    match std::env::var("REMOTEDESK_ORIGIN") {
        Ok(value) => parse_origin(&value),
        Err(std::env::VarError::NotPresent) => Ok(LOCAL_ORIGIN.into()),
        Err(_) => Err("invalid REMOTEDESK_ORIGIN".into()),
    }
}
fn parse_origin(value: &str) -> Result<String, String> {
    if value == LOCAL_ORIGIN {
        return Ok(value.into());
    }
    let canonical = value.to_ascii_lowercase();
    let parsed: ureq::http::Uri = canonical.parse().map_err(|_| "invalid REMOTEDESK_ORIGIN")?;
    if let Some(auth) = parsed.authority()
        && parsed.scheme_str() == Some("https")
        && canonical.len() <= 240
        && canonical == format!("https://{auth}")
        && !auth.as_str().contains('@')
        && !auth.host().is_empty()
        && auth.port().is_none_or(|p| p.as_u16() != 0)
    {
        return Ok(canonical);
    }
    Err("REMOTEDESK_ORIGIN must be an HTTPS origin without a path".into())
}
pub fn api_base() -> Result<String, String> {
    Ok(format!("{}/api/v1", origin()?))
}

pub fn pair(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
        return Err("device name must be 1..128 bytes without control characters".into());
    }
    if !std::io::stdin().is_terminal() {
        return Err("pairing requires an interactive local terminal".into());
    }
    super::session::require_default_desktop()?;
    let _local_instance = super::power_tray::Instance::acquire()
        .map_err(|_| "close RemoteDesk Host and any other pairing window before pairing")?;
    let origin = origin()?;
    let api = format!("{origin}/api/v1");
    let store = entry_at(&origin)?;
    let previous = match store.get_password() {
        Ok(value) => Some(Zeroizing::new(value)),
        Err(keyring::Error::NoEntry) => None,
        Err(_) => return Err("cannot read Windows credential store".into()),
    };
    eprintln!("Pair this computer only with your own RemoteDesk account at {api}.");
    let code = Zeroizing::new(
        rpassword::prompt_password("One-time enrollment code: ")
            .map_err(|_| "cannot read enrollment code")?,
    );
    if !valid_token(code.as_str()) {
        return Err("invalid enrollment code".into());
    }
    let installation = installation_at(&origin)?;
    let client = client();
    let mut request = client
        .post(format!("{api}/devices/claim"))
        .header("X-RemoteDesk-Request", "1");
    if let Some(previous) = previous.as_deref().filter(|value| valid_token(value)) {
        request = request.header("Authorization", format!("Bearer {previous}"));
    }
    let mut response = request.send_json(serde_json::json!({"code": code.as_str(), "name": name.trim(), "installation": installation.as_str()}))
        .map_err(|_| "pairing request failed; check local server and code")?;
    if response.status().as_u16() != 201 {
        return Err("pairing was not accepted".into());
    }
    let result: Claimed = response
        .body_mut()
        .with_config()
        .limit(8192)
        .read_json()
        .map_err(|_| "invalid pairing response")?;
    let token = Zeroizing::new(result.device_token);
    if !valid_token(token.as_str()) {
        return Err("invalid device token; revoke this device in the web UI".into());
    }
    store
        .set_password(token.as_str())
        .map_err(|_| "could not save device token; revoke the device in the web UI")?;
    println!(
        "Paired device {}. Start Host and approve each session from the Windows tray.",
        result.id
    );
    Ok(())
}

pub fn status() -> Result<(), String> {
    let api = api_base()?;
    let store = entry()?;
    let token = Zeroizing::new(match store.get_password() {
        Ok(value) => value,
        Err(keyring::Error::NoEntry) => {
            println!("Not paired.");
            return Ok(());
        }
        Err(_) => return Err("cannot read Windows credential store".into()),
    });
    if !valid_token(token.as_str()) {
        return Err("stored device credential is invalid".into());
    }
    let mut response = client()
        .get(format!("{api}/agent/me"))
        .header("Authorization", format!("Bearer {}", token.as_str()))
        .call()
        .map_err(|_| "device validation failed; server unavailable or device revoked")?;
    if response.status().as_u16() != 200 {
        return Err("device is not authorized".into());
    }
    let device: Device = response
        .body_mut()
        .with_config()
        .limit(8192)
        .read_json()
        .map_err(|_| "invalid identity response")?;
    if device.revoked {
        return Err("device revoked".into());
    }
    println!(
        "Registered device {} ({:?}). Registration does not grant remote access.",
        device.id, device.name
    );
    if device.online {
        println!(
            "Host online. Data protocol version: {}.",
            device.data_version
        );
    } else {
        println!("No current host presence reported by this server.");
    }
    Ok(())
}

pub fn forget() -> Result<(), String> {
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => {
            println!(
                "Local credential removed. Revoke the device in the web UI to invalidate its server identity."
            );
            Ok(())
        }
        Err(_) => Err("cannot remove Windows credential".into()),
    }
}

// Diagnostic signaling uses the existing device identity. It never prints
// the credential or sends it to the peer.
#[derive(Deserialize)]
struct DiagnosticExchange {
    offer: String,
}

pub fn diagnostic(grant: &str) -> Result<(), String> {
    use std::{io::IsTerminal, time::Duration};
    if !std::io::stdin().is_terminal() {
        return Err("diagnostic requires an interactive local terminal".into());
    }
    super::session::require_console()?;
    eprintln!(
        "RemoteDesk: approving one diagnostic exchange for grant {grant}. No screen, input or file access."
    );
    let token = Zeroizing::new(
        entry()?
            .get_password()
            .map_err(|_| "pair the device before running diagnostics")?,
    );
    if !valid_token(token.as_str()) {
        return Err("invalid device identity".into());
    }
    let path = format!("{}/agent/signaling/{grant}", api_base()?);
    let http = client();
    let mut response = http
        .get(format!("{path}?wait=offer"))
        .header("Authorization", format!("Bearer {}", token.as_str()))
        .call()
        .map_err(|_| "diagnostic grant unavailable")?;
    if response.status().as_u16() != 200 {
        return Err("diagnostic offer unavailable".into());
    }
    let exchange: DiagnosticExchange = response
        .body_mut()
        .with_config()
        .limit(16384)
        .read_json()
        .map_err(|_| "invalid diagnostic response")?;
    super::peer::validate_offer(&exchange.offer)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|_| "cannot start diagnostic runtime")?;
    runtime.block_on(async {
        let peer = super::peer::create().await?;
        let mut received = super::peer::responder(&peer);
        let result = async {
            let answer = super::peer::answer(&peer, exchange.offer).await?;
            // Blocking loopback HTTP calls are isolated from the WebRTC driver.
            let request_path = path.clone();
            let http_token = Zeroizing::new(token.to_string());
            tokio::task::spawn_blocking(move || {
                let response = client()
                    .post(format!("{request_path}/answer"))
                    .header("Authorization", format!("Bearer {}", http_token.as_str()))
                    .header("X-RemoteDesk-Request", "1")
                    .send_json(serde_json::json!({"sdp": answer, "approved":true}))
                    .map_err(|_| "diagnostic answer rejected")?;
                if response.status().as_u16() != 200 {
                    return Err("diagnostic answer rejected");
                }
                Ok(())
            })
            .await
            .map_err(|_| "signaling task failed")??;
            match tokio::time::timeout(Duration::from_secs(12), received.recv()).await {
                Ok(Some(())) => {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    println!("Diagnostic request acknowledged. Closing peer.");
                    Ok(())
                }
                _ => Err("diagnostic channel timed out".to_string()),
            }
        }
        .await;
        let _ = peer.close().await;
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_bad_token() {
        assert!(valid_token(&"a".repeat(43)));
        assert!(!valid_token(&"a".repeat(42)));
        assert!(!valid_token(&" ".repeat(43)));
    }

    #[test]
    fn identity_origin_does_not_accept_plaintext_or_redirection_components() {
        assert!(parse_origin(LOCAL_ORIGIN).is_ok());
        assert_eq!(
            parse_origin("https://Home.Example:8443").unwrap(),
            "https://home.example:8443"
        );
        for value in [
            "http://192.168.0.1:8080",
            "https://x.test/",
            "https://x.test?y=1",
            "https://x.test#path",
            "https://x.test:0",
            "https://x.test@z.test",
        ] {
            assert!(parse_origin(value).is_err(), "accepted {value}");
        }
    }
}

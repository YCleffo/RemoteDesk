//! Bounded unauthenticated readiness check against the selected web origin.
//! This is not server authentication and grants no native permissions.
use serde::Deserialize;
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Status {
    service: String,
    status: String,
    stage: String,
    remote_access: bool,
}

impl Status {
    fn allowed(&self) -> bool {
        self.service == "remotedesk"
            && self.status == "ok"
            && matches!(
                (self.stage.as_str(), self.remote_access),
                ("identity", false) | ("desktop", true)
            )
    }
}

pub fn check(entry: &url::Url) -> Result<(), &'static str> {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_global(Some(Duration::from_secs(3)))
        .build()
        .into();
    let mut response = agent
        .get(format!(
            "{}/api/v1/status",
            entry.origin().ascii_serialization()
        ))
        .header("Accept", "application/json")
        .header("Cache-Control", "no-store")
        .call()
        .map_err(|_| "RemoteDesk API unavailable")?;
    if response.status().as_u16() != 200 {
        return Err("RemoteDesk API unavailable");
    }
    let status: Status = response
        .body_mut()
        .with_config()
        .limit(4096)
        .read_json()
        .map_err(|_| "invalid RemoteDesk API status")?;
    if !status.allowed() {
        return Err("unexpected RemoteDesk API status");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_compatible_status_without_enabling_native_permissions() {
        let good =
            r#"{"service":"remotedesk","status":"ok","stage":"identity","remoteAccess":false}"#;
        assert!(serde_json::from_str::<Status>(good).unwrap().allowed());
        let desktop = good.replace("identity", "desktop").replace("false", "true");
        assert!(serde_json::from_str::<Status>(&desktop).unwrap().allowed());
        for value in [
            good.replace("false", "true"),
            good.replace("identity", "unknown"),
            good.replace("remotedesk", "other"),
            good.replace("ok", "unavailable"),
        ] {
            assert!(!serde_json::from_str::<Status>(&value).unwrap().allowed());
        }
        assert!(
            serde_json::from_str::<Status>(r#"{"service":"remotedesk","status":"ok"}"#).is_err()
        );
        assert!(serde_json::from_str::<Status>(&good.replace("}", ",\"extra\":1}")).is_err());
    }
}

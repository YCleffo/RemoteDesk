use url::Url;

pub const START_URL: &str = "http://127.0.0.1:5173/?client=native";

// Navigation policy, not an authentication mechanism. The web server is
// explicitly local development; no external origin gets native permissions.
pub fn allowed(url: &Url) -> bool {
    url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port() == Some(5173)
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query() == Some("client=native")
        && matches!(
            url.fragment(),
            None | Some("" | "devices" | "viewer" | "diagnostics")
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_fixed_local_navigation() {
        for value in [
            START_URL,
            "http://127.0.0.1:5173/?client=native#viewer",
            "http://127.0.0.1:5173/?client=native#diagnostics",
        ] {
            assert!(allowed(&value.parse().unwrap()), "{value}");
        }
        for value in [
            "https://127.0.0.1:5173/?client=native",
            "http://localhost:5173/?client=native",
            "http://127.0.0.1:8080/?client=native",
            "http://127.0.0.1:5173/api/v1/status?client=native",
            "http://127.0.0.1:5173/",
            "http://127.0.0.1:5173/?client=native&x=1",
            "http://127.0.0.1:5173/?client=native#unknown",
            "http://user@127.0.0.1:5173/?client=native",
            "http://127.0.0.1.example.test:5173/?client=native",
            "file:///C:/Windows/",
            "javascript:alert(1)",
            "https://example.test/",
        ] {
            assert!(!allowed(&value.parse().unwrap()), "{value}");
        }
    }
}

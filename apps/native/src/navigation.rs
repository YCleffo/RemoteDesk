use url::Url;

const DEFAULT_ORIGIN: &str = "http://127.0.0.1:5173";

pub fn entry() -> Option<Url> {
    match std::env::var("REMOTEDESK_ORIGIN") {
        Ok(value) => parse(&value),
        Err(std::env::VarError::NotPresent) => parse(DEFAULT_ORIGIN),
        Err(_) => None,
    }
}

fn parse(value: &str) -> Option<Url> {
    if value.len() > 240 || !value.is_ascii() {
        return None;
    }
    // Reject credentials, fragments, backslashes and paths, including any
    // spelling a URL parser would silently normalize into a different target.
    let origin = value
        .strip_suffix('/')
        .unwrap_or(value)
        .to_ascii_lowercase();
    let mut url = Url::parse(&origin).ok()?;
    if url.host().is_none()
        || url.port() == Some(0)
        || !(url.scheme() == "https"
            || (url.scheme() == "http"
                && url.host_str() == Some("127.0.0.1")
                && url.port().is_some()))
        || url.origin().ascii_serialization() != origin
    {
        return None;
    }
    url.set_query(Some("client=native"));
    Some(url)
}

// Navigation policy only. No web origin receives native capabilities.
pub fn allowed(entry: &Url, url: &Url) -> bool {
    url.origin() == entry.origin()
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
    fn only_the_selected_origin_and_known_routes() {
        let entry = parse(DEFAULT_ORIGIN).unwrap();
        for value in [
            entry.as_str(),
            "http://127.0.0.1:5173/?client=native#viewer",
            "http://127.0.0.1:5173/?client=native#diagnostics",
        ] {
            assert!(allowed(&entry, &value.parse().unwrap()), "{value}");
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
            assert!(!allowed(&entry, &value.parse().unwrap()), "{value}");
        }
    }

    #[test]
    fn configured_origins_are_exact_and_no_secrets_are_accepted() {
        for origin in [
            "https://host.example",
            "https://192.168.1.5:8443",
            "http://127.0.0.1:31001",
        ] {
            let entry = parse(origin).unwrap();
            assert_eq!(entry.as_str(), format!("{origin}/?client=native"));
            assert!(allowed(&entry, &entry));
            assert!(!allowed(&entry, &parse(DEFAULT_ORIGIN).unwrap()));
            assert!(!allowed(
                &entry,
                &format!("{origin}/?client=native#bad").parse().unwrap()
            ));
        }
        for invalid in [
            "http://192.168.1.5:8443",
            "http://127.0.0.1",
            "http://127.0.0.1:0",
            "https://host.test/path/..",
            "https://host.test?foo",
            "https://host.test#viewer",
            "https://host:0",
            "file:///C:/",
            "https://user:secret@host.test",
            "http://localhost:5000",
            "https://host\\test",
            "https://h/other",
            "http://127.0.0.1.example.com:5173",
            "https://",
            "https://host.test\n",
            "https://@host.test",
        ] {
            assert!(parse(invalid).is_none(), "accepted {invalid}");
        }
    }
}

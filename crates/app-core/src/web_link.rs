//! Web destinations supplied by PDF links and form buttons.

use url::Url;

/// A browser destination that can be shown for confirmation and opened verbatim.
pub fn parse(raw: &str) -> Option<Url> {
    if raw.len() > 8192 {
        return None;
    }
    let (scheme, rest) = raw.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        || rest.is_empty()
        || rest.starts_with('/')
        || raw.contains(['\\', '\u{fffd}'])
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    (url.has_host() && url.username().is_empty() && url.password().is_none()).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_absolute_web_destinations() {
        for raw in [
            "",
            "relative.pdf",
            "//example.org",
            "https:example.org",
            "https:///x",
            "file:///document.pdf",
            "mailto:someone@example.org",
            "custom://example.org",
            "https://first.example@second.example/",
            "https://bad host/",
            "https://a\nb/",
            r"https://a\b",
            "https://",
            "http://example.org:99999/",
        ] {
            assert!(parse(raw).is_none(), "{raw:?}");
        }
        let url = parse("HTTPS://Bücher.example:443/a?q=1#p").unwrap();
        assert_eq!(url.as_str(), "https://xn--bcher-kva.example/a?q=1#p");
        assert_eq!(
            parse("http://[::1]:8000/").unwrap().host_str(),
            Some("[::1]")
        );
    }
}

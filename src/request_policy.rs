//! Reference browser routing policy, including route-registration precedence.
const AD_DOMAINS: &[&str] = &[
    "doubleclick.net",
    "adservice.google.com",
    "googlesyndication.com",
    "googletagservices.com",
    "googletagmanager.com",
    "google-analytics.com",
    "adsystem.com",
    "adservice.com",
    "adnxs.com",
    "ads-twitter.com",
    "facebook.net",
    "fbcdn.net",
    "amazon-adsystem.com",
];
pub fn blocked(url: &str, ads: bool, media: bool) -> bool {
    if ads {
        return url::Url::parse(url)
            .ok()
            .and_then(|u| {
                u.host_str()
                    .map(|h| AD_DOMAINS.iter().any(|d| h.contains(d)))
            })
            .unwrap_or(false);
    }
    // The reference installs the ad handler last; route.continue bypasses its media handler.
    media
        && [
            ".png", ".jpg", ".jpeg", ".gif", ".svg", ".mp3", ".mp4", ".avi", ".flac", ".ogg",
            ".wav", ".webm",
        ]
        .iter()
        .any(|ext| url.ends_with(ext))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_domain_and_glob_policy() {
        assert!(blocked("https://www.doubleclick.net/a", true, false));
        assert!(!blocked(
            "https://example.com/doubleclick.net/a",
            true,
            false
        ));
        assert!(blocked("https://example.com/a.png", false, true));
        assert!(!blocked("https://example.com/a.png?x=1", false, true));
        assert!(!blocked("https://example.com/a.png", true, true));
    }
}

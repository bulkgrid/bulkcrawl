//! Native browser profile based on the pinned Patchright 1.63.0 configuration.
//! Protocol changes live in the documented, opt-in Chromiumoxide patch.
use anyhow::{Context, Result};
use chromiumoxide::browser::BrowserConfigBuilder;
use std::path::Path;

pub fn configure(
    mut builder: BrowserConfigBuilder,
    profile: &Path,
) -> Result<BrowserConfigBuilder> {
    let args: Vec<String> = serde_json::from_str(include_str!("stealth-chrome-args.json"))?;
    let default = profile.join("Default");
    std::fs::create_dir_all(&default)?;
    // Use native Chrome preferences rather than spoofing navigator properties
    // or overriding UA/client hints.
    std::fs::write(
        default.join("Preferences"),
        r#"{"intl":{"accept_languages":"en-US,en"}}"#,
    )?;
    // Chromiumoxide adds the leading "--" itself; passing complete switches
    // would silently produce "----flag", which Chrome ignores.
    for arg in &args {
        let flag = arg
            .strip_prefix("--")
            .context("Invalid stealth launch switch")?;
        builder = match flag.split_once('=') {
            Some((name, value)) => builder.arg((name, value)),
            None => builder.arg(flag),
        };
    }
    Ok(builder.disable_default_args().stealth(true).viewport(None))
}

#[cfg(test)]
mod tests {
    #[test]
    fn protocol_initialization_omits_runtime_only_in_stealth_mode() {
        use chromiumoxide::handler::frame::FrameManager;
        use std::{
            task::Poll,
            time::{Duration, Instant},
        };
        for stealth in [false, true] {
            let mut chain = FrameManager::init_commands(Duration::from_secs(1), stealth);
            let mut commands = vec![];
            while let Poll::Ready(Some(Ok((method, _)))) = chain.poll(Instant::now()) {
                commands.push(method.as_ref().to_owned());
                assert!(chain.received_response(method.as_ref()));
            }
            assert_eq!(commands.contains(&"Runtime.enable".to_owned()), !stealth);
            assert!(commands.contains(&"Page.enable".to_owned()));
        }
    }
    #[test]
    fn profile_omits_automation_switches_and_keeps_sandboxing() {
        let args: Vec<String> =
            serde_json::from_str(include_str!("stealth-chrome-args.json")).unwrap();
        assert!(
            args.iter()
                .any(|arg| arg == "--disable-blink-features=AutomationControlled")
        );
        for flag in [
            "--enable-automation",
            "--disable-extensions",
            "--disable-default-apps",
            "--no-sandbox",
            "--disable-setuid-sandbox",
        ] {
            assert!(!args.iter().any(|arg| arg == flag));
        }
    }
}

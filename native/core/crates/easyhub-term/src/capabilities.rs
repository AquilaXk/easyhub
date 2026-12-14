//! Terminal capability probing that complements the synchronous allowlists in [`crate::input::protocol`] and
//! [`crate::inline_image`].
//!
//! Currently owns OSC 8 hyperlink forwarding detection inside `tmux` via
//! `tmux display-message -p '#{client_termfeatures}'` with a bounded 250 ms timeout and fail-safe fallback.

use std::time::Duration;

use crate::os::{Env, HelperCommand, Outcome, Runner, SystemRunner, env_set, env_value, process_env};

// WHY: bounds the tmux OSC 8 probe so TUI startup never stalls on an unresponsive tmux server.
pub const TMUX_QUERY_TIMEOUT: Duration = Duration::from_millis(250);

// WHY: caps stdout captured from `tmux display-message` against malformed or oversized responses.
pub const TMUX_QUERY_MAX_STDOUT_BYTES: usize = 4096;

/// Parses `tmux display-message -p '#{client_termfeatures}'` output and returns whether `hyperlinks` is listed.
pub fn parse_tmux_termfeatures_hyperlinks(stdout: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stdout);
    text.split(|ch: char| ch == ',' || ch.is_whitespace()).any(|token| token.eq_ignore_ascii_case("hyperlinks"))
}

/// Queries the active `tmux` client for OSC 8 hyperlink forwarding support (`#{client_termfeatures}`).
///
/// Fails safe to `false` when `tmux` is missing, exits non-zero, times out (> 250 ms), overflows stdout, or omits
/// `hyperlinks`.
pub fn tmux_supports_hyperlinks(runner: &dyn Runner) -> bool {
    let mut command = HelperCommand::new("tmux", &["display-message", "-p", "#{client_termfeatures}"]);
    command.capture_stdout = true;
    command.timeout = Some(TMUX_QUERY_TIMEOUT);
    command.max_stdout = Some(TMUX_QUERY_MAX_STDOUT_BYTES);
    match runner.run(&command) {
        Outcome::Exited { code: Some(0), stdout } => parse_tmux_termfeatures_hyperlinks(&stdout),
        Outcome::Exited { .. } | Outcome::NotFound | Outcome::SpawnFailed(_) | Outcome::TimedOut | Outcome::Overflow => false,
    }
}

/// Determines whether OSC 8 hyperlinks should be emitted for the current terminal environment.
///
/// `EASYHUB_TUI_HYPERLINKS` overrides detection (`0`/`false`/`no`/`off` disables; `1`/`true`/`yes`/`on` enables).
/// Outside `tmux`, returns `true` unless `TERM=dumb`. Inside `tmux`, queries `#{client_termfeatures}` with a 250 ms
/// timeout and falls back to `false` on any failure.
pub fn supports_osc8_hyperlinks_with(env: Env<'_>, runner: &dyn Runner) -> bool {
    if let Some(raw) = env_value(env, "EASYHUB_TUI_HYPERLINKS") {
        let normalized = raw.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}').to_ascii_lowercase();
        match normalized.as_str() {
            "0" | "false" | "no" | "off" => return false,
            "1" | "true" | "yes" | "on" => return true,
            _ => {}
        }
    }
    if env_value(env, "TERM").as_deref() == Some("dumb") {
        return false;
    }
    if env_set(env, "TMUX") {
        return tmux_supports_hyperlinks(runner);
    }
    true
}

/// [`supports_osc8_hyperlinks_with`] over the current process environment and [`SystemRunner`].
pub fn supports_osc8_hyperlinks() -> bool {
    supports_osc8_hyperlinks_with(&process_env, &SystemRunner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::sync::Mutex;

    fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| (*v).to_owned())
    }

    struct StubRunner {
        outcome: Outcome,
        commands: Mutex<Vec<HelperCommand>>,
    }

    impl StubRunner {
        fn new(outcome: Outcome) -> Self {
            Self { outcome, commands: Mutex::new(Vec::new()) }
        }
    }

    impl Runner for StubRunner {
        fn run(&self, command: &HelperCommand) -> Outcome {
            self.commands.lock().unwrap().push(command.clone());
            self.outcome.clone()
        }

        fn spawn_detached(&self, _program: &str, _args: &[String]) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn non_tmux_environment_defaults_to_enabled_unless_dumb_or_overridden() {
        let runner = StubRunner::new(Outcome::NotFound);
        assert!(supports_osc8_hyperlinks_with(&env_of(&[]), &runner));
        assert!(supports_osc8_hyperlinks_with(&env_of(&[("TERM", "xterm-256color")]), &runner));
        assert!(!supports_osc8_hyperlinks_with(&env_of(&[("TERM", "dumb")]), &runner));
        assert!(!supports_osc8_hyperlinks_with(&env_of(&[("EASYHUB_TUI_HYPERLINKS", "off")]), &runner));
        assert!(supports_osc8_hyperlinks_with(&env_of(&[("EASYHUB_TUI_HYPERLINKS", "1"), ("TERM", "dumb")]), &runner));
        assert!(runner.commands.lock().unwrap().is_empty(), "tmux must not be queried when TMUX is unset");
    }

    #[test]
    fn tmux_probe_detects_hyperlinks_token_and_enforces_250ms_timeout() {
        let ok = StubRunner::new(Outcome::Exited { code: Some(0), stdout: b"256,RGB,clipboard,extkeys,hyperlinks,sync\n".to_vec() });
        assert!(supports_osc8_hyperlinks_with(&env_of(&[("TMUX", "/tmp/tmux-1000/default,123,0")]), &ok));
        let recorded = ok.commands.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].program, "tmux");
        assert_eq!(recorded[0].args, vec!["display-message", "-p", "#{client_termfeatures}"]);
        assert_eq!(recorded[0].timeout, Some(Duration::from_millis(250)));
        assert_eq!(recorded[0].max_stdout, Some(TMUX_QUERY_MAX_STDOUT_BYTES));
        assert!(recorded[0].capture_stdout);
    }

    #[test]
    fn tmux_probe_fails_safe_on_missing_feature_or_probe_errors() {
        let tmux_env = env_of(&[("TMUX", "/tmp/tmux-1000/default,1,0")]);
        for bad in [
            Outcome::Exited { code: Some(0), stdout: b"256,RGB,extkeys\n".to_vec() },
            Outcome::Exited { code: Some(0), stdout: b"nohyperlinks,hyperlinks2\n".to_vec() },
            Outcome::Exited { code: Some(0), stdout: Vec::new() },
            Outcome::Exited { code: Some(1), stdout: b"hyperlinks\n".to_vec() },
            Outcome::TimedOut,
            Outcome::NotFound,
            Outcome::SpawnFailed("denied".to_owned()),
            Outcome::Overflow,
        ] {
            let runner = StubRunner::new(bad.clone());
            assert!(!supports_osc8_hyperlinks_with(&tmux_env, &runner), "expected false for {bad:?}");
        }
        // Explicit override skips tmux probing.
        let runner = StubRunner::new(Outcome::TimedOut);
        assert!(supports_osc8_hyperlinks_with(&env_of(&[("TMUX", "1"), ("EASYHUB_TUI_HYPERLINKS", "on")]), &runner));
        assert!(runner.commands.lock().unwrap().is_empty());
    }
}

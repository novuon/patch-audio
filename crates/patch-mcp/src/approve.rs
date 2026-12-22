//! The user's own yes, for what an agent may not decide alone.
//!
//! Patch asks with a desktop notification, so the answer comes from the
//! person at the machine and not from the agent or its client. No answer, no
//! notification service and a closed notification all mean no.

use crate::Cancel;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Below the 60 s after which Codex gives a tool call up.
const WAIT: Duration = Duration::from_secs(45);
/// A question just refused is not asked again for this long.
const QUIET: Duration = Duration::from_secs(60);

/// `PATCH_MCP_ASK_SECONDS` shortens the wait (tests); it never lengthens it.
fn wait() -> Duration {
    std::env::var("PATCH_MCP_ASK_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .map_or(WAIT, |s| Duration::from_secs(s).min(WAIT))
}

#[derive(Default)]
pub struct Asker {
    refused: Vec<(String, Instant)>,
}

impl Asker {
    /// Ask the user whether `client` may do `what` ("open Mic 1 …").
    pub fn ask(&mut self, client: &str, what: &str, cancel: &Cancel) -> Result<(), String> {
        self.refused.retain(|(_, at)| at.elapsed() < QUIET);
        if self.refused.iter().any(|(w, _)| w == what) {
            return Err(format!("The user was asked a moment ago and did not allow this: {what}. Ask them before trying again."));
        }
        let answer = notify(client, what, cancel);
        if answer.is_err() {
            self.refused.push((what.into(), Instant::now()));
        }
        answer
    }
}

/// Notification bodies are markup.
pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The system's own notify-send on the user's own session bus, whatever the
/// agent's configuration says: a PATH of its choosing must not answer for
/// the user.
pub fn notifier() -> Command {
    let mut c = Command::new("/usr/bin/notify-send");
    c.args(["--app-name=Patch", "--icon=omarchy-patch"]);
    if let Ok(me) = std::fs::metadata("/proc/self") {
        let bus = format!("/run/user/{}/bus", std::os::unix::fs::MetadataExt::uid(&me));
        if std::path::Path::new(&bus).exists() {
            c.env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={bus}"));
        }
    }
    c
}

fn notify(client: &str, what: &str, cancel: &Cancel) -> Result<(), String> {
    let refuse = |why: &str| Err(format!("{why} Nothing was changed. It needed the user's permission to {what}."));
    let client = if client.is_empty() { "An AI agent" } else { client };
    let wait = wait();
    let child = notifier()
        .args(["--action=deny=Don't allow", "--action=allow=Allow"])
        .arg(format!("--expire-time={}", wait.as_millis()))
        .args(["--", "An agent asks for permission"])
        .arg(escape(&format!("{client} wants to {what}.")))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return refuse("Patch could not ask the user: this desktop has no notify-send.");
    };
    let asked = Instant::now();
    let exited = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if asked.elapsed() < wait && !cancel.load(Ordering::Relaxed) => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return refuse("The user did not answer.");
            }
        }
    };
    let mut answer = String::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = std::io::Read::read_to_string(&mut out, &mut answer);
    }
    match answer.trim() {
        "allow" if exited => Ok(()),
        "deny" => refuse("The user said no."),
        _ if exited => refuse("The user did not allow it: the question was closed or went away unanswered."),
        _ => refuse("Patch could not ask the user: no notification service answered."),
    }
}

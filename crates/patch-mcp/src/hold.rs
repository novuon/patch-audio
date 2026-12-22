//! A microphone this agent opened, for as long as two things last: this
//! process, and a notice on the user's screen with a Close button.
//!
//! The engine ends it when the connection held here ends, so it closes
//! however this process does. The notice going away, for whatever reason,
//! ends the connection.

use crate::approve::notifier;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Hold {
    mic: String,
    why: &'static str,
    stream: UnixStream,
}

#[derive(Default)]
struct Open {
    holds: Vec<Hold>,
    /// The notice (notify-send, waiting for its button) and its id.
    notice: Option<(Arc<Mutex<Child>>, String)>,
}

impl Open {
    /// Ends the connections `which` picks; the notice goes with the last.
    fn end(&mut self, which: impl Fn(&Hold) -> bool) {
        self.holds.retain(|h| {
            let ends = which(h);
            if ends {
                let _ = h.stream.shutdown(std::net::Shutdown::Both);
            }
            !ends
        });
        if self.holds.is_empty()
            && let Some((child, id)) = self.notice.take()
        {
            let _ = child.lock().unwrap().kill();
            // The notification outlives its sender: replace it, briefly.
            let _ = notifier()
                .args(["--expire-time=1500", &format!("--replace-id={id}"), "Microphone closed"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

#[derive(Default)]
pub struct Holds(Arc<Mutex<Open>>);

impl Drop for Holds {
    fn drop(&mut self) {
        self.0.lock().unwrap().end(|_| true);
    }
}

impl Holds {
    pub fn close(&self, mic: &str, why: &str) {
        self.0.lock().unwrap().end(|h| h.mic == mic && h.why == why);
    }

    /// Show the notice, then hold `mic`. Nothing is open yet: the command
    /// that opens it comes after, and the engine takes it only now.
    pub fn open(&self, client: &str, mic: &str, title: &str, why: &'static str) -> Result<(), String> {
        let mut open = self.0.lock().unwrap();
        if open.holds.iter().any(|h| h.mic == mic && h.why == why) {
            return Ok(());
        }
        // One notice, one microphone: what it says is all there is.
        if let Some(other) = open.holds.iter().find(|h| h.mic != mic) {
            return Err(format!("this agent already has {} open: close that first", other.mic));
        }
        if open.notice.is_none() {
            let notice = self.notice(client, title)?;
            open.notice = Some(notice);
        }
        let held = connect(mic, why);
        match held {
            Ok(stream) => {
                let mut ended = stream.try_clone().map_err(|e| e.to_string())?;
                let (all, mic_) = (Arc::downgrade(&self.0), mic.to_string());
                // The engine went (an update): what it held is closed.
                std::thread::spawn(move || {
                    let _ = ended.read(&mut [0u8; 1]);
                    if let Some(all) = all.upgrade() {
                        all.lock().unwrap().end(|h| h.mic == mic_ && h.why == why && h.stream.peer_gone());
                    }
                });
                open.holds.push(Hold { mic: mic.into(), why, stream });
                Ok(())
            }
            Err(e) => {
                open.end(|_| false);
                Err(e)
            }
        }
    }

    fn notice(&self, client: &str, title: &str) -> Result<(Arc<Mutex<Child>>, String), String> {
        let client = if client.is_empty() { "An AI agent" } else { client };
        let failed = || "Patch could not show the user that the microphone is open, so it stays closed.".to_string();
        let mut child = notifier()
            // Critical: it stays until it is answered.
            .args(["--urgency=critical", "--print-id", "--action=close=Close microphone", "--", "Microphone open"])
            .arg(crate::approve::escape(&format!("{client} opened {title}.")))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| failed())?;
        let mut out = BufReader::new(child.stdout.take().ok_or_else(failed)?);
        let mut id = String::new();
        let _ = out.read_line(&mut id);
        let id = id.trim().to_string();
        if id.parse::<u32>().is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failed());
        }
        let child = Arc::new(Mutex::new(child));
        let (all, seen) = (Arc::downgrade(&self.0), child.clone());
        std::thread::spawn(move || {
            // Close pressed, or the notice gone: the microphone first.
            let _ = out.read_line(&mut String::new());
            if let Some(all) = all.upgrade() {
                let mut all = all.lock().unwrap();
                if all.notice.as_ref().is_some_and(|(c, _)| Arc::ptr_eq(c, &seen)) {
                    all.end(|_| true);
                }
            }
            let _ = seen.lock().unwrap().wait();
        });
        Ok((child, id))
    }
}

trait PeerGone {
    fn peer_gone(&self) -> bool;
}

impl PeerGone for UnixStream {
    /// The engine never writes on a held connection: readable means ended.
    fn peer_gone(&self) -> bool {
        self.set_nonblocking(true).is_err() || !matches!((&*self).read(&mut [0u8; 1]), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
    }
}

fn connect(mic: &str, why: &str) -> Result<UnixStream, String> {
    let gone = |_| "Patch's engine is not running. The user can start it by opening Patch.".to_string();
    let mut stream = UnixStream::connect(patch_core::ipc::runtime_dir().join("engine.sock")).map_err(gone)?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    stream.write_all(format!("{}\n", json!({"op": "agent_hold", "mic": mic, "for": why})).as_bytes()).map_err(gone)?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).map_err(gone)?;
    let reply: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    if let Some(e) = reply["err"].as_str() {
        return Err(e.into());
    }
    let _ = stream.set_read_timeout(None);
    Ok(stream)
}

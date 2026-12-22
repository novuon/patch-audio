//! Microphones an AI agent opened: they close when the agent goes.
//!
//! An agent may open a microphone only while it holds a connection that says
//! so ({"op":"agent_hold"}). The kernel ends that connection however the
//! agent ends, killed included, and the engine then closes the microphone
//! and stops the ducking. Nothing an agent opened is saved, or carried to
//! the next engine. And a microphone a person muted or turned down stays so:
//! no agent may unmute it, turn it up or send it anywhere.

use super::*;
use patch_core::command::Command as C;
use std::collections::BTreeMap;

/// In the mix, or only listened to for ducking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Why {
    Mix,
    Duck,
}

/// (mic, why) → how many agents hold it.
static HELD: Mutex<BTreeMap<(String, Why), usize>> = Mutex::new(BTreeMap::new());

/// Opening and closing for an agent take turns: one that leaves while its
/// microphone opens finds it open, and closes it.
static TURN: Mutex<()> = Mutex::new(());

fn held(mic: &str, why: Why) -> bool {
    HELD.lock().unwrap().contains_key(&(mic.to_string(), why))
}

/// A person chose this themselves: no longer an agent's to close.
pub(super) fn taken_over(mic: &str, why: Why) {
    HELD.lock().unwrap().retain(|(m, w), _| *w != why || (why == Why::Mix && m != mic));
}

/// In the mix only because of an agent (not saved as the user's setting).
pub(super) fn in_mix_for_agent(mic: &str) -> bool {
    held(mic, Why::Mix)
}

fn microphone(s: &Shared, mic: &str) -> bool {
    s.mics.lock().unwrap().get(mic).is_some_and(|m| !patch_core::mic::remote_source(&m.source))
}

/// The user's own already: not for an agent to hold, so not to close either.
fn users_own(s: &Shared, mic: &str, why: Why) -> bool {
    !held(mic, why)
        && match why {
            Why::Mix => s.mics.lock().unwrap().get(mic).is_some_and(|m| m.monitor),
            Why::Duck => {
                let d = duck_json(s);
                d["on"] == true && d["agent"] != true
            }
        }
}

/// Serve one hold: it lasts as long as the connection does.
pub(super) fn serve(s: &Shared, req: &Value, stream: &mut UnixStream) {
    let mic = req["mic"].as_str().unwrap_or_default().to_string();
    let why = match req["for"].as_str() {
        Some("mix") => Why::Mix,
        Some("duck") => Why::Duck,
        _ => {
            let _ = crate::client::write_line(stream, &json!({"err": "for is mix or duck"}));
            return;
        }
    };
    if !microphone(s, &mic) {
        let _ = crate::client::write_line(stream, &json!({"err": format!("{mic} is not a microphone in use")}));
        return;
    }
    {
        let _turn = TURN.lock().unwrap();
        if users_own(s, &mic, why) {
            let _ = crate::client::write_line(stream, &json!({"err": "the user switched that on already"}));
            return;
        }
        *HELD.lock().unwrap().entry((mic.clone(), why)).or_default() += 1;
    }
    if crate::client::write_line(stream, &json!({"ok": "ok"})).is_ok() {
        // Nothing more is said on it: whatever comes, end included, ends it.
        // So does a person who takes the microphone over.
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        while held(&mic, why) && !s.retired.load(Ordering::Acquire) {
            match std::io::Read::read(stream, &mut [0u8; 1]) {
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => {}
                _ => break,
            }
        }
    }
    let _turn = TURN.lock().unwrap();
    let last = match HELD.lock().unwrap().get_mut(&(mic.clone(), why)) {
        Some(n) => {
            *n -= 1;
            *n == 0
        }
        // A person took it over, or a new engine did.
        None => false,
    };
    if last && !s.retired.load(Ordering::Acquire) {
        close(s, &mic, why);
        HELD.lock().unwrap().retain(|_, n| *n > 0);
    }
}

fn close(s: &Shared, mic: &str, why: Why) {
    let _ = match why {
        Why::Mix => handle(s, &json!({"op": "mic_monitor", "channel": mic, "on": false})),
        Why::Duck if duck_json(s)["mic"] != mic => return,
        Why::Duck => handle(s, &json!({"op": "duck", "on": false})),
    };
    ai_log(&format!("agent gone: {mic} closed ({why:?})"));
}

/// A new engine takes over: what agents opened closes here, first.
pub(super) fn close_all(s: &Shared) {
    let _turn = TURN.lock().unwrap();
    let all = std::mem::take(&mut *HELD.lock().unwrap());
    for (mic, why) in all.into_keys() {
        close(s, &mic, why);
    }
}

/// An agent's validated command, within the rules above.
pub(super) fn run(s: &Shared, cmd: C) -> Result<(), String> {
    const NO_HOLD: &str = "an agent has a microphone only while it stays connected (agent_hold)";
    let mics_of = |name: &str| -> Result<Vec<String>, String> {
        Ok(strips(s, name)?
            .into_iter()
            .filter_map(|strip| match strip {
                Strip::Channel(c, _) if microphone(s, &c) => Some(c),
                _ => None,
            })
            .collect())
    };
    match &cmd {
        C::MicMonitor { mic, on: true } if microphone(s, mic) => {
            let _turn = TURN.lock().unwrap();
            if users_own(s, mic, Why::Mix) {
                return Ok(());
            }
            if !held(mic, Why::Mix) {
                return Err(NO_HOLD.into());
            }
            handle(s, &json!({"op": "mic_monitor", "channel": mic, "on": true, "agent": true})).map(|_| ())
        }
        C::Duck { on: true, mic, depth_db, threshold_db } => {
            let mic = mic.clone().unwrap_or_else(|| duck_json(s)["mic"].as_str().unwrap_or("mic-1").into());
            let _turn = TURN.lock().unwrap();
            // The user's own ducking stays theirs: an agent may set how deep
            // it goes, not which microphone it opens.
            let theirs = users_own(s, &mic, Why::Duck);
            if theirs && duck_json(s)["mic"] != mic.as_str() {
                return Err("the user switched ducking on with another microphone: the user changes that".into());
            }
            let opens = !theirs && microphone(s, &mic);
            if opens && !held(&mic, Why::Duck) {
                return Err(NO_HOLD.into());
            }
            handle(s, &json!({"op": "duck", "on": true, "mic": mic, "depth_db": depth_db, "threshold_db": threshold_db, "agent": opens})).map(|_| ())
        }
        C::SetMute { strip, muted: false } if !mics_of(strip)?.is_empty() => {
            Err("an agent cannot unmute a microphone: the user does that".into())
        }
        C::Send { strip, db: Some(_), .. } if !mics_of(strip)?.is_empty() => {
            Err("an agent cannot send a microphone to a bus: the user does that".into())
        }
        C::SetGain { strip, db } => {
            let up = mics_of(strip)?.iter().any(|m| s.params.channel(m).is_some_and(|c| *db > linear_to_db(s.params.gain_of(c)) + 0.05));
            if up {
                return Err("an agent cannot turn a microphone up: the user does that".into());
            }
            exec(s, cmd)
        }
        _ => exec(s, cmd),
    }
}

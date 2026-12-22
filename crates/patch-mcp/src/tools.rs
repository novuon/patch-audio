//! The tools, and the rules for which of them need the user's yes.

use crate::Cancel;
use crate::approve::Asker;
use crate::hold::Holds;
use crate::state::{State, engine, engine_error, text};
use patch_core::command::{Command, Context, Origin, RecordFormat, validate};
use patch_core::dj_workspace::{PreparedSet, SessionAction};
use patch_record::daemon::{Source, Take};
use serde_json::{Value, json};
use std::time::Duration;

const READ: u8 = 0;
const WRITE: u8 = 1;
/// May interrupt something the user made.
const INTERRUPT: u8 = 2;

/// name, title, kind, description, properties, required.
fn table() -> Vec<(&'static str, &'static str, u8, &'static str, Value, Value)> {
    let strip = json!({"type": "string", "description": "master, dj (all decks together), aux1, aux2, fx1, fx2, mic-1 … mic-16, or an application as get_state names it, for example Chromium"});
    let mic = json!({"type": "string", "pattern": "^mic-([1-9]|1[0-6])$", "description": "mic-1 … mic-16, as get_state lists them"});
    vec![
        (
            "get_state",
            "What Patch is doing",
            READ,
            "What is playing, the decks and Auto Mix, the mixer (levels, mutes, sends to AUX and FX), microphones, ducking, recording, and whether a broadcast runs. Changes nothing.",
            json!({}),
            json!([]),
        ),
        (
            "list_collections",
            "Music collections",
            READ,
            "The collections in the user's music library, for auto_mix.",
            json!({}),
            json!([]),
        ),
        (
            "set_level",
            "Set a level or mute",
            WRITE,
            "Set a mixer strip's fader in dB, mute or unmute it, or both. The master is fixed at 0 dB and only supports mute or unmute. A level goes up by at most 12 dB per call; down is unlimited. A microphone can only be turned down or muted: unmuting it or turning it up is the user's own.",
            json!({
                "strip": strip,
                "level_db": {"type": "number", "minimum": -120, "maximum": 6, "description": "0 is unity"},
                "muted": {"type": "boolean"},
            }),
            json!(["strip"]),
        ),
        (
            "set_send",
            "Send to AUX or FX",
            WRITE,
            "Send a strip to a bus: aux1 and aux2 are outputs that other programs can record as an input, fx1 is reverb, fx2 is delay. The strip stays in the main mix. AUX sends are pre-fader unless pre_fader is false: the strip's fader, mute and ducking then do not change them. Microphones cannot be sent.",
            json!({
                "strip": strip,
                "bus": {"type": "string", "enum": ["aux1", "aux2", "fx1", "fx2"]},
                "level_db": {"type": ["number", "null"], "minimum": -60, "maximum": 6, "description": "0 is unity; null turns the send off"},
                "pre_fader": {"type": "boolean"},
            }),
            json!(["strip", "bus", "level_db"]),
        ),
        (
            "set_microphone",
            "Microphone in the mix",
            WRITE,
            "Put a microphone into the Patch mix (heard on the output, recorded and broadcast) or take it out. Putting one in opens it: the user is asked first, sees a notice with a Close button while it is open, and it closes when this connection ends. Do not reopen one the user closed unless they ask.",
            json!({"mic": mic, "in_the_mix": {"type": "boolean"}}),
            json!(["mic", "in_the_mix"]),
        ),
        (
            "set_ducking",
            "Duck the music",
            WRITE,
            "Turn everything but the microphones down while someone talks into a microphone. It opens that microphone to listen (asking the user first if it was closed) but does not put it in the mix; use set_microphone for that. Ducking ends when this connection ends, or when the user presses Close on the notice.",
            json!({
                "on": {"type": "boolean"},
                "mic": mic,
                "depth_db": {"type": "number", "minimum": 3, "maximum": 40, "description": "How far the music goes down; 14 unless set"},
                "threshold_db": {"type": "number", "minimum": -60, "maximum": -10, "description": "The microphone's peak level that counts as talking, dBFS; -36 unless set"},
            }),
            json!(["on"]),
        ),
        (
            "start_recording",
            "Record",
            WRITE,
            "Start a recording into the user's Patch Recordings folder: program is the whole mix as heard (with any microphone in the mix), aux1 and aux2 are those buses alone.",
            json!({
                "source": {"type": "string", "enum": ["program", "aux1", "aux2"], "default": "program"},
                "format": {"type": "string", "enum": ["s24", "f32"], "default": "s24"},
            }),
            json!([]),
        ),
        (
            "stop_recording",
            "Stop recording",
            INTERRUPT,
            "Finish the recording and say where the file is. Asks the user first if this agent did not start it.",
            json!({}),
            json!([]),
        ),
        (
            "auto_mix",
            "Auto Mix",
            INTERRUPT,
            "Start, pause, resume or stop a DJ set that Patch mixes by itself from the user's library. start refuses while a set is on, paused or not, and asks the user first if a deck is playing. resume and stop ask the user first if this agent did not pause or start the set. stop ends the set; it cannot be resumed.",
            json!({
                "action": {"type": "string", "enum": ["start", "pause", "resume", "stop"]},
                "collection": {"type": "string", "description": "start only: a collection's name from list_collections; the whole library without it"},
                "minutes": {"type": "number", "minimum": 10, "maximum": 600, "description": "start only; 60 unless set"},
                "shape": {"type": "string", "enum": ["journey", "warmup", "peak"], "description": "start only: how the energy moves; journey unless set"},
            }),
            json!(["action"]),
        ),
    ]
}

/// Not for an agent that comes in over the internet ([`crate::remote`]).
const HERE_ONLY: [&str; 2] = ["set_microphone", "set_ducking"];

pub fn list(remote: bool) -> Value {
    table()
        .into_iter()
        .filter(|t| !remote || !HERE_ONLY.contains(&t.0))
        .map(|(name, title, kind, description, properties, required)| {
            json!({
                "name": name,
                "title": title,
                "description": description,
                "inputSchema": {"type": "object", "properties": properties, "required": required, "additionalProperties": false},
                "annotations": {
                    "title": title,
                    "readOnlyHint": kind == READ,
                    "destructiveHint": kind == INTERRUPT,
                    "idempotentHint": kind != INTERRUPT && name != "start_recording",
                    "openWorldHint": false,
                },
            })
        })
        .collect()
}

pub fn exists(name: &str, remote: bool) -> bool {
    table().iter().any(|t| t.0 == name && (!remote || !HERE_ONLY.contains(&t.0)))
}

/// The arguments against the tool's own schema: nothing missing, nothing
/// unknown, every type right. Ranges are the command validation's job, except
/// those no command checks.
fn check(name: &str, args: &Value) -> Result<(), String> {
    let (.., properties, required) = table().into_iter().find(|t| t.0 == name).ok_or("unknown tool")?;
    let empty = serde_json::Map::new();
    let args = match args {
        Value::Null => &empty,
        Value::Object(o) => o,
        _ => return Err("arguments must be an object".into()),
    };
    for key in required.as_array().into_iter().flatten().filter_map(Value::as_str) {
        if !args.contains_key(key) {
            return Err(format!("'{key}' is missing"));
        }
    }
    for (key, v) in args {
        let Some(p) = properties.get(key) else {
            return Err(format!("no argument '{}'", text(key)));
        };
        let is = |t: &Value| match t.as_str() {
            Some("string") => v.is_string(),
            Some("number") => v.is_number(),
            Some("boolean") => v.is_boolean(),
            Some("null") => v.is_null(),
            _ => false,
        };
        let ok = p["type"].as_array().map_or_else(|| is(&p["type"]), |ts| ts.iter().any(is));
        if !ok {
            return Err(format!("'{key}' must be {}", p["type"]));
        }
        if let Some(all) = p["enum"].as_array()
            && !all.contains(v)
        {
            return Err(format!("'{key}' must be one of {}", p["enum"]));
        }
        if let (Some(x), Some(lo), Some(hi)) = (v.as_f64(), p["minimum"].as_f64(), p["maximum"].as_f64())
            && !(lo..=hi).contains(&x)
        {
            return Err(format!("'{key}' must be {lo} … {hi}"));
        }
    }
    Ok(())
}

/// One agent's connection: what it started itself it may stop itself.
#[derive(Default)]
pub struct Session {
    asker: Asker,
    /// The microphones it has open.
    holds: Holds,
    /// The take it started, by file.
    take: Option<String>,
    /// The set it started, by id.
    set: Option<String>,
    /// The pause it made: the set's id.
    paused: Option<String>,
}

/// The engine runs it, after the validation every frontend gets.
fn command(cmd: &Command) -> Result<(), String> {
    engine()?;
    let json: Value = serde_json::from_str(&cmd.to_json()).map_err(|e| e.to_string())?;
    patch_engine::client::call_fresh(&json!({"op": "command", "origin": Origin::Agent, "command": json}))
        .map(|_| ())
        .map_err(engine_error)
}

/// Mic lanes are named in lower case; a strip is one however it is spelt.
fn mic_lane(strip: &str) -> Option<String> {
    let s = strip.trim().to_lowercase();
    patch_core::mic::channel(&s).then_some(s)
}

impl Session {
    pub fn call(&mut self, client: &str, name: &str, args: &Value, cancel: &Cancel) -> Result<Value, String> {
        check(name, args)?;
        let mut guard = |ask: &dyn Fn(&State) -> Option<String>| self.asker.guard(client, cancel, ask);
        match name {
            "get_state" => Ok(State::read()?.all()),
            "list_collections" => collections(),
            "set_level" => {
                let strip = args["strip"].as_str().unwrap_or_default();
                let (db, muted) = (args["level_db"].as_f64(), args["muted"].as_bool());
                if db.is_none() && muted.is_none() {
                    return Err("give level_db, muted or both".into());
                }
                // Reject the whole request before applying a paired mute, even
                // when this server is talking to an older engine.
                if strip.trim().eq_ignore_ascii_case("master") && db.is_some_and(|d| d != 0.0) {
                    engine()?;
                    return Err("Program mix is fixed at 0 dB. Use Main output for listening volume.".into());
                }
                let mute = muted.map(|muted| Command::SetMute { strip: strip.into(), muted });
                let gain = db.map(|db| Command::SetGain { strip: strip.into(), db: db as f32 });
                // Never loud in between: silence first, sound last.
                let order = if muted == Some(true) { [mute, gain] } else { [gain, mute] };
                for cmd in order.iter().flatten() {
                    command(cmd)?;
                }
                let s = State::read()?;
                Ok(if mic_lane(strip).is_some() { json!({"microphones": s.microphones()}) } else { json!({"mixer": s.mixer()}) })
            }
            "set_send" => {
                let strip = args["strip"].as_str().unwrap_or_default();
                let bus = args["bus"].as_str().unwrap_or_default();
                let db = args["level_db"].as_f64().map(|d| d as f32);
                command(&Command::Send { strip: strip.into(), bus: bus.into(), db, pre: args["pre_fader"].as_bool() })?;
                let s = State::read()?;
                Ok(if mic_lane(strip).is_some() { json!({"microphones": s.microphones()}) } else { json!({"mixer": s.mixer()}) })
            }
            "set_microphone" => {
                let mic = args["mic"].as_str().unwrap_or_default();
                let on = args["in_the_mix"] == true;
                let now = State::read()?;
                if on && now.mic_in_mix(mic) {
                    // As the user has it: theirs to keep or to close.
                    return Ok(json!({"microphones": now.microphones()}));
                }
                if on {
                    guard(&|s| {
                        (s.is_microphone(mic) && !s.mic_in_mix(mic)).then(|| {
                            format!("open {} and put it in the mix, where it is heard and recorded", s.mic_title(mic))
                        })
                    })?;
                    // The question took a while: the user may have opened it.
                    let now = State::read()?;
                    if now.is_microphone(mic) && !now.mic_in_mix(mic) {
                        self.holds.open(client, mic, &now.mic_title(mic), "mix")?;
                    }
                }
                let done = command(&Command::MicMonitor { mic: mic.into(), on });
                if !on || done.is_err() {
                    self.holds.close(mic, "mix");
                }
                done?;
                Ok(json!({"microphones": State::read()?.microphones()}))
            }
            "set_ducking" => {
                let on = args["on"] == true;
                let now = State::read()?;
                let mic = args["mic"].as_str().unwrap_or_else(|| now.status["duck"]["mic"].as_str().unwrap_or("mic-1"));
                if on {
                    guard(&|s| {
                        (s.is_microphone(mic) && !s.mic_open(mic))
                            .then(|| format!("open {} to turn the music down when you talk", s.mic_title(mic)))
                    })?;
                    let now = State::read()?;
                    let duck = &now.status["duck"];
                    let theirs = duck["on"] == true && duck["agent"] != true;
                    if now.is_microphone(mic) && !theirs {
                        self.holds.open(client, mic, &now.mic_title(mic), "duck")?;
                    }
                }
                let done = command(&Command::Duck {
                    on,
                    mic: Some(mic.into()),
                    depth_db: args["depth_db"].as_f64().map(|d| d as f32),
                    threshold_db: args["threshold_db"].as_f64().map(|d| d as f32),
                });
                if !on || done.is_err() {
                    self.holds.close(mic, "duck");
                }
                done?;
                let s = State::read()?;
                let mut reply = json!({"ducking": s.ducking()});
                if on && s.muted(mic) {
                    reply["note"] = json!(format!("{mic} is muted, so nothing ducks until the user unmutes it."));
                }
                Ok(reply)
            }
            "start_recording" => {
                self.record(args["source"].as_str().unwrap_or("program"), args["format"].as_str().unwrap_or("s24"))
            }
            "stop_recording" => {
                let mine = self.take.clone();
                guard(&|s| {
                    let path = s.recording.as_ref()?["path"].as_str()?;
                    (mine.as_deref() != Some(path)).then(|| "stop the recording that is running".into())
                })?;
                allowed(Command::RecordStop, true)?;
                let done = patch_record::daemon::stop_and_wait()?;
                self.take = None;
                Ok(json!({"recording": {"on": false}, "saved": {"file": done["path"], "seconds": done["seconds"], "bytes": done["bytes"], "dropouts": done["dropouts"]}}))
            }
            "auto_mix" => self.auto_mix(client, args, cancel),
            _ => Err("unknown tool".into()),
        }
    }

    fn record(&mut self, source: &str, format: &str) -> Result<Value, String> {
        let (device, label) = match source {
            "aux1" => (Source::Device("patch.aux1".into()), "AUX 1"),
            "aux2" => (Source::Device("patch.aux2".into()), "AUX 2"),
            _ => (Source::Program, "DJ Program"),
        };
        let before = State::read()?;
        let format = if format == "f32" { RecordFormat::F32 } else { RecordFormat::S24 };
        allowed(Command::RecordStart { source: Some(source.into()), format: Some(format) }, before.recording.is_some())?;
        if let Source::Device(name) = &device
            && !source_exists(name)
        {
            return Err(format!("{label} cannot be recorded now: it exists while Patch is the system's audio output (the bar's Patch menu)"));
        }
        let path = patch_record::takes::dir().join(patch_record::takes::name(label));
        let take = Take {
            source: device,
            label: label.into(),
            format: match format {
                RecordFormat::F32 => patch_record::wav::SampleFormat::F32,
                RecordFormat::S24 => patch_record::wav::SampleFormat::S24,
            },
            rate: before.status["rate"].as_u64().filter(|r| *r > 0).unwrap_or(48_000) as u32,
            path: path.clone(),
        };
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        patch_record::daemon::start(&exe, &take)?;
        self.take = Some(path.to_string_lossy().into_owned());
        // A source that fails does so at once: not a recording, then.
        std::thread::sleep(Duration::from_millis(300));
        let now = State::read()?;
        if now.recording.is_none() {
            return Err("the recording ended at once; the Recorder shows why".into());
        }
        let mut reply = json!({"recording": now.recorder()});
        let duck = &now.status["duck"];
        if source == "program"
            && duck["on"] == true
            && let Some(mic) = duck["mic"].as_str().filter(|m| !now.mic_in_mix(m))
        {
            reply["note"] = json!(format!("{mic} is not in the mix, so this recording has the ducked music but not the voice. set_microphone puts it in."));
        }
        Ok(reply)
    }

    fn auto_mix(&mut self, client: &str, args: &Value, cancel: &Cancel) -> Result<Value, String> {
        let id = |s: &State| s.set()["id"].as_str().unwrap_or_default().to_string();
        let now = State::read()?;
        let (on, paused) = (now.set()["on"] == true, now.set()["paused"] == true);
        let action = args["action"].as_str().unwrap_or_default();
        if action != "start" {
            if ["collection", "minutes", "shape"].iter().any(|k| args.get(k).is_some()) {
                return Err("collection, minutes and shape are for start".into());
            }
            if !on {
                return Err("no Auto Mix set is on".into());
            }
        }
        let request = match action {
            "start" => {
                if on {
                    return Err(format!(
                        "an Auto Mix set is already {}. It stays as it is; the user can ask for it to be stopped first.",
                        if paused { "on, paused" } else { "on" }
                    ));
                }
                let collections = match args["collection"].as_str() {
                    Some(name) => vec![collection_id(name)?],
                    None => vec![],
                };
                self.asker.guard(client, cancel, &|s| {
                    s.deck_playing().then(|| "start an Auto Mix set while a deck is playing".into())
                })?;
                SessionAction::Start {
                    set: PreparedSet {
                        name: "Auto Mix Set".into(),
                        collections,
                        minutes: Some(args["minutes"].as_f64().unwrap_or(60.0)),
                        arc: args["shape"].as_str().unwrap_or("journey").into(),
                        mode: patch_core::aivis::Mode::Act,
                        ..Default::default()
                    },
                }
            }
            "pause" => SessionAction::Pause,
            "resume" => {
                if !paused {
                    return Err("the set is not paused".into());
                }
                let mine = self.paused.clone();
                self.asker.guard(client, cancel, &|s| {
                    (s.set()["paused"] == true && mine.as_deref() != Some(&*pause_key(s))).then(|| "resume the paused Auto Mix set".into())
                })?;
                SessionAction::Resume
            }
            _ => {
                let mine = self.set.clone();
                self.asker.guard(client, cancel, &|s| {
                    (s.set()["on"] == true && mine.as_deref() != Some(&*id(s))).then(|| "end the Auto Mix set that is on".into())
                })?;
                SessionAction::End
            }
        };
        command(&Command::DjSession { request })?;
        let after = State::read()?;
        match action {
            "start" => self.set = Some(id(&after)),
            "pause" if !paused => self.paused = Some(pause_key(&after)),
            "resume" => self.paused = None,
            _ => {}
        }
        Ok(json!({"auto_mix": after.auto_mix()}))
    }
}

/// One pause of one set: a later pause by the user is not the agent's.
fn pause_key(s: &State) -> String {
    format!("{} {}", s.set()["id"].as_str().unwrap_or_default(), s.set()["paused_at"])
}

impl Asker {
    /// Ask what `ask` says this needs, if anything, and look again after the
    /// answer: a yes counts only for what the user was shown.
    fn guard(&mut self, client: &str, cancel: &Cancel, ask: &dyn Fn(&State) -> Option<String>) -> Result<(), String> {
        let Some(what) = ask(&State::read()?) else { return Ok(()) };
        self.ask(client, &what, cancel)?;
        match ask(&State::read()?) {
            Some(now) if now != what => Err("Patch changed while the user was asked. Read the state and try again.".into()),
            _ => Ok(()),
        }
    }
}

/// The recorder is its own process: its commands are checked here, by the
/// same rules the engine applies to the rest.
fn allowed(cmd: Command, recording: bool) -> Result<Command, String> {
    validate(cmd, Origin::Agent, &Context { recording, ..Default::default() }).map_err(|e| e.0)
}

/// Whether an audio source is there, without opening it.
fn source_exists(name: &str) -> bool {
    std::process::Command::new("pactl")
        .args(["list", "short", "sources"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.split('\t').nth(1) == Some(name)))
}

fn collections() -> Result<Value, String> {
    let all = patch_library::open_quick()?.collections();
    Ok(json!({"collections": all.iter().map(|(_, name, tracks)| json!({"name": text(name), "tracks": tracks})).collect::<Vec<_>>()}))
}

fn collection_id(name: &str) -> Result<i64, String> {
    let all = patch_library::open_quick()?.collections();
    let wanted = name.trim().to_lowercase();
    // As listed: the plain text of the name.
    all.iter()
        .find(|(_, n, _)| text(n).to_lowercase() == wanted)
        .map(|c| c.0)
        .ok_or_else(|| format!("no collection '{}' (list_collections shows them)", text(name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_checked_before_anything_happens() {
        for (tool, args) in [
            ("set_level", json!({})),
            ("set_level", json!({"strip": 3})),
            ("set_level", json!({"strip": "dj", "level_db": "loud"})),
            ("set_level", json!({"strip": "dj", "level_db": 7})),
            ("set_level", json!({"strip": "dj", "volume": 1})),
            ("set_send", json!({"strip": "dj", "bus": "main", "level_db": 0})),
            ("set_send", json!({"strip": "dj", "bus": "aux1"})),
            ("set_ducking", json!({"on": "yes"})),
            ("auto_mix", json!({"action": "skip"})),
            ("get_state", json!([1])),
        ] {
            assert!(check(tool, &args).is_err(), "{tool} {args}");
        }
        for (tool, args) in [
            ("get_state", Value::Null),
            ("set_level", json!({"strip": "dj", "level_db": -6})),
            ("set_send", json!({"strip": "Chromium", "bus": "aux1", "level_db": null})),
            ("start_recording", json!({})),
        ] {
            assert_eq!(check(tool, &args), Ok(()), "{tool} {args}");
        }
    }

    #[test]
    fn a_microphone_is_one_however_it_is_spelt() {
        assert_eq!(mic_lane(" MIC-2 ").as_deref(), Some("mic-2"));
        assert_eq!(mic_lane("mic-17"), None);
        assert_eq!(mic_lane("Chromium"), None);
    }

    #[test]
    fn nothing_that_opens_a_microphone_is_offered_from_afar() {
        assert!(!exists("set_microphone", true) && !exists("set_ducking", true) && exists("set_level", true));
        assert_eq!(list(true).as_array().unwrap().len() + HERE_ONLY.len(), list(false).as_array().unwrap().len());
    }

    #[test]
    fn only_readers_call_themselves_read_only() {
        for t in list(false).as_array().unwrap() {
            let reads = ["get_state", "list_collections"].contains(&t["name"].as_str().unwrap());
            assert_eq!(t["annotations"]["readOnlyHint"], reads, "{}", t["name"]);
        }
    }
}

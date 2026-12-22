//! Microphones and inputs: saved mic setups, the capture sources on offer, choosing an input.

use super::*;

pub(super) fn monitor_default() -> bool {
    true
}

pub(super) fn send_default() -> bool {
    true
}

pub(super) fn mics_path() -> std::path::PathBuf {
    crate::session::state_dir().join("mics.json")
}

pub(super) fn load_mics() -> std::collections::BTreeMap<String, MicSetup> {
    let mut mics = std::fs::read_to_string(mics_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    adopt_system_lanes(&mut mics);
    mics
}

type Mics = std::collections::BTreeMap<String, MicSetup>;

/// "mic-3" → 3 (lanes sort by number, not by name: mic-10 after mic-9).
fn lane_number(channel: &str) -> usize {
    channel.trim_start_matches("mic-").parse().unwrap_or(usize::MAX)
}

/// A source's device: "alsa_input.x:capture_FL" → "alsa_input.x".
fn device_of(source: &str) -> &str {
    source.split_once(':').map_or(source, |(device, _)| device)
}

/// The lanes that follow the system microphone, in lane order.
fn system_lanes(mics: &Mics) -> Vec<String> {
    let mut lanes: Vec<String> = mics.iter().filter(|(_, m)| m.system).map(|(c, _)| c.clone()).collect();
    lanes.sort_by_key(|c| lane_number(c));
    lanes
}

/// A mics.json from before lanes were marked: Mic 1 holding a device is the
/// system microphone, with the following lanes that carry the other inputs
/// of the same device (a multichannel device chosen as a whole).
pub(super) fn adopt_system_lanes(mics: &mut Mics) {
    if mics.values().any(|m| m.system) {
        return;
    }
    let Some(first) = mics.get("mic-1").filter(|m| !patch_core::mic::remote_source(&m.source)) else { return };
    let whole = !first.source.contains(':');
    let device = device_of(&first.source).to_string();
    for channel in patch_core::mic::CHANNELS {
        let Some(m) = mics.get_mut(channel) else { break };
        let same = !patch_core::mic::remote_source(&m.source) && device_of(&m.source) == device;
        if !same || (whole && channel != "mic-1") {
            break;
        }
        m.system = true;
    }
}

/// The voice chain a lane gets when choosing a microphone first creates it.
fn fresh_system_voice() -> VoiceSetup {
    VoiceSetup::OFF
}

/// Choosing a microphone (the bar, the Mic unit, Omarchy's own input
/// switch): the system lanes take the `selected` sources in order and keep
/// their settings (voice chain, monitor, send). A device chosen as a whole
/// with more inputs than system lanes takes the next free lanes; system
/// lanes it does not need (the previous device's other inputs) go. Lanes
/// added with "+" and Remote voices are never touched. Returns the lanes
/// made and the lanes removed.
fn assign_selection(mics: &mut Mics, selected: &[String]) -> Result<(Vec<String>, Vec<String>), String> {
    let mut lanes = system_lanes(mics);
    if selected.len() > lanes.len() {
        let free = patch_core::mic::CHANNELS.iter().filter(|c| !mics.contains_key(**c)).map(|c| c.to_string());
        lanes.extend(free.take(selected.len() - lanes.len()));
        lanes.sort_by_key(|c| lane_number(c));
        if selected.len() > lanes.len() {
            return Err("no free mic lane for every input of that device: remove a lane first".into());
        }
    }
    let mut fresh = vec![];
    for (channel, source) in lanes.iter().zip(selected) {
        let mic = mics.entry(channel.clone()).or_insert_with(|| {
            fresh.push(channel.clone());
            MicSetup {
                source: source.clone(),
                monitor: false,
                voice: fresh_system_voice(),
                previous_profile: None,
                input_send: true,
                system: true,
            }
        });
        mic.source = source.clone();
    }
    let removed: Vec<String> = lanes.iter().skip(selected.len()).cloned().collect();
    for channel in &removed {
        mics.remove(channel);
    }
    Ok((fresh, removed))
}

/// A capture choice's session priority (WirePlumber's `priority.session`,
/// the rank it elects the default microphone by).
fn priority(source: &Value) -> i64 {
    source["priority"].as_i64().unwrap_or(0)
}

/// A whole capture device the system microphone may follow or fall back to
/// on its own: not one input of a device, not Bluetooth (opening a headset's
/// microphone drops its playback to call quality).
fn followable(source: &Value) -> bool {
    source["device"].is_null() && source["bluetooth"] != true && source["remote"] != true
}

/// What each lane plays from now. A lane's chosen source while it is
/// present; when the first system lane's device is gone, the session's best
/// present microphone (highest `priority.session`, as WirePlumber elects its
/// default) that no other lane takes; back to the chosen device as soon as
/// it returns. The choice itself is never changed.
pub(super) fn effective_sources(mics: &Mics, choices: &[Value]) -> std::collections::BTreeMap<String, String> {
    let present = |source: &str| choices.iter().any(|v| v["name"] == source);
    let first_system = system_lanes(mics).into_iter().next();
    mics.iter()
        .map(|(channel, m)| {
            let fallback = || {
                choices
                    .iter()
                    .filter(|v| followable(v))
                    .filter_map(|v| v["name"].as_str().map(|n| (n, priority(v))))
                    .filter(|(n, _)| {
                        !mics.iter().any(|(other, o)| other != channel && patch_core::mic::sources_overlap(&o.source, n))
                    })
                    .max_by_key(|(_, prio)| *prio)
                    .map(|(n, _)| n.to_string())
            };
            let now = if first_system.as_deref() == Some(channel.as_str())
                && !patch_core::mic::remote_source(&m.source)
                && !present(&m.source)
            {
                fallback().unwrap_or_else(|| m.source.clone())
            } else {
                m.source.clone()
            };
            (channel.clone(), now)
        })
        .collect()
}

/// What the bar's input list marks as chosen: the device the system
/// microphone plays from now (a whole device, when it holds several lanes).
fn selection_label(mics: &Mics, now: &std::collections::BTreeMap<String, String>) -> Option<String> {
    let lanes = system_lanes(mics);
    let first = now.get(lanes.first()?)?;
    Some(if lanes.len() > 1 { device_of(first).to_string() } else { first.clone() })
}

/// A new system default microphone worth following: a whole capture device
/// Patch offers (not Patch's own sources, no monitor, no Bluetooth headset).
fn default_to_follow(default: &str, choices: &[Value]) -> Option<String> {
    choices
        .iter()
        .find(|v| v["name"] == default && followable(v))
        .map(|_| default.to_string())
}

/// A system default followed only once it has held, as the output does
/// (a WirePlumber restart passes the default through every device first).
#[derive(Default)]
pub(super) struct DefaultHeld {
    pending: Option<(String, std::time::Instant)>,
}

impl DefaultHeld {
    pub(super) const SETTLE: std::time::Duration = std::time::Duration::from_secs(3);

    /// True when `seen` has held for `wait`.
    fn held(&mut self, seen: Option<&str>, now: std::time::Instant, wait: std::time::Duration) -> bool {
        let Some(seen) = seen else {
            self.pending = None;
            return false;
        };
        match &self.pending {
            Some((p, since)) if p == seen => {
                let held = now.duration_since(*since) >= wait;
                if held {
                    self.pending = None;
                }
                held
            }
            _ => {
                self.pending = Some((seen.to_string(), now));
                false
            }
        }
    }

    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }
}

/// The keeper's microphone pass (on graph changes, never in the audio
/// callback): Mic 1 falls back when its device is gone and returns with
/// it, and a microphone chosen outside Patch (Omarchy's input switch,
/// `pactl set-default-source`) becomes Mic 1's while the default goes back
/// to the Patch input mix. Lists sources only; opens no device.
pub(super) fn keep_system_mic(s: &Shared, held: &mut DefaultHeld, owns_input: bool) {
    let raw = pulse_objects("sources");
    if raw.is_empty() {
        return; // pactl failed: no answer is no change
    }
    let choices = capture_choices(&raw);
    if owns_input && raw.iter().any(|v| v["name"] == crate::links::INPUT) {
        let default = crate::links::run(&["pactl", "get-default-source"]).map(|d| d.trim().to_string());
        let follow = default.as_deref().and_then(|d| default_to_follow(d, &choices));
        if held.held(follow.as_deref(), std::time::Instant::now(), DefaultHeld::SETTLE)
            && let Some(source) = follow
            && let Err(e) = select_input(s, &source)
        {
            eprintln!("patch input: following {source}: {e}");
        }
    } else {
        held.held(None, std::time::Instant::now(), DefaultHeld::SETTLE);
    }
    let mics = s.mics.lock().unwrap().clone();
    let now = effective_sources(&mics, &choices);
    {
        let mut links = s.links.lock().unwrap();
        let mut changed = false;
        for (channel, source) in &now {
            if links.mics.get(channel) != Some(source) {
                links.mics.insert(channel.clone(), source.clone());
                changed = true;
            }
        }
        if changed {
            links.recheck = links.recheck.max(2);
        }
    }
    // The bar marks what Mic 1 plays from (unless the Patch input mix
    // itself was chosen there).
    let file = patch_core::ipc::runtime_dir().join("input-selection");
    if let Ok(shown) = std::fs::read_to_string(&file)
        && shown.trim() != crate::links::INPUT
        && let Some(label) = selection_label(&mics, &now)
        && shown.trim() != label
    {
        let _ = std::fs::write(&file, label);
    }
}

pub(super) fn save_mics(map: &std::collections::BTreeMap<String, MicSetup>) {
    // A microphone an agent opened is never the saved setting.
    let mut map = map.clone();
    for (mic, m) in &mut map {
        m.monitor &= !agent_hold::in_mix_for_agent(mic);
    }
    if let Ok(t) = serde_json::to_string_pretty(&map) {
        let _ = std::fs::create_dir_all(crate::session::state_dir());
        let _ = std::fs::write(mics_path(), t);
    }
}

fn pulse_objects(kind: &str) -> Vec<Value> {
    crate::links::run(&["pactl", "-f", "json", "list", kind])
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Capture sources to choose from (no monitors): (node name, description,
/// channels).
pub(super) fn capture_sources() -> Vec<Value> {
    capture_choices(&pulse_objects("sources"))
}

fn capture_choices(sources: &[Value]) -> Vec<Value> {
    capture_choices_with(sources, &crate::links::run(&["pw-link", "-o"]).unwrap_or_default())
}

/// The choices from a source listing and the output ports (`pw-link -o`).
fn capture_choices_with(sources: &[Value], ports: &str) -> Vec<Value> {
    sources
        .iter()
        .filter(|v| v["monitor_of_sink"].is_null() || v["monitor_of_sink"].as_str() == Some("n/a"))
        .filter(|v| !v["name"].as_str().unwrap_or("").ends_with(".monitor"))
        .flat_map(|v| {
            let name = v["name"].as_str().unwrap_or("");
            // Not Patch's own sources (its program, the latency probe).
            if name.is_empty() || name.starts_with("patch") {
                return vec![];
            }
            let description = v["description"].as_str().unwrap_or(name);
            let channels = v["channel_map"]
                .as_str()
                .map(|m| m.split(',').count())
                .unwrap_or(0);
            let inputs: Vec<_> = ports
                .lines()
                .map(str::trim)
                .filter(|p| p.strip_prefix(name).is_some_and(|r| r.starts_with(':')))
                .collect();
            let props = &v["properties"];
            let priority = props["priority.session"]
                .as_str()
                .and_then(|p| p.parse::<i64>().ok())
                .or_else(|| props["priority.session"].as_i64())
                .unwrap_or(0);
            let bluetooth = props["device.api"] == "bluez5" || name.starts_with("bluez_");
            let mut choices = vec![];
            if channels <= 2 || inputs.is_empty() {
                choices.push(json!({"name": name, "description": description, "channels": channels,
                    "priority": priority, "bluetooth": bluetooth}));
            }
            if channels >= 2 {
                choices.extend(inputs.iter().enumerate().map(|(i, port)| {
                    json!({
                        "name": port, "description": format!("{description} · Input {}", i + 1),
                        "channels": 1, "device": name
                    })
                }));
            }
            choices
        })
        .collect()
}

/// Other applications' playback a mic lane can take as a remote voice (a
/// call's or an X Space's far end): each playing stream, by its lane key,
/// and each application channel in use. Browsers name every stream
/// "Playback", so the lane number and whether it plays tell them apart.
pub(super) fn remote_sources(s: &Shared) -> Vec<Value> {
    let p = &*s.params;
    let links = s.links.lock().unwrap();
    // A binding follows a reopened stream to its successor.
    let taken: Vec<String> = links.mics.values()
        .map(|src| links.stream_lanes.current(src).unwrap_or(src).to_string()).collect();
    // Patch's own players (Patch Player, Patch Preview) are no far end.
    let own = |app: &str| app.starts_with("Patch ");
    let mut out: Vec<Value> = links
        .stream_lanes
        .assigned
        .iter()
        .filter(|(key, _)| !links.stream_labels.get(*key).is_some_and(|l| own(l)))
        .map(|(key, lane)| {
            let label = links.stream_labels.get(key).cloned().unwrap_or_else(|| "Application".into());
            let n = lane.trim_start_matches("stream-");
            let playing = p.channel(lane).is_some_and(|c| p.stream_heard_within(c, 3.0));
            let state = if taken.contains(key) { " · in a mic lane" } else if playing { " · playing" } else { " · quiet" };
            json!({"name": key, "description": format!("{label} · stream {n}{state}"), "channels": 2,
                "remote": true, "playing": playing, "lane": lane})
        })
        .collect();
    // Playing first: the stream you are listening to is the one you want.
    out.sort_by_key(|v| (v["playing"] != true, v["lane"].as_str().map(|l| l.trim_start_matches("stream-").parse::<u32>().unwrap_or(0))));
    out.extend(links.apps.iter().filter(|(_, app)| !own(app)).map(|(channel, app)| {
        json!({"name": channel, "description": format!("{app} · application channel"), "channels": 2,
            "remote": true, "lane": channel})
    }));
    out
}

/// A mic lane's source as it plays now: a Remote voice's stream followed
/// to the one that took over from it (a reopened browser stream).
pub(super) fn source_now(s: &Shared, source: &str) -> String {
    s.links.lock().unwrap().stream_lanes.current(source).unwrap_or(source).to_string()
}

/// The AUX buses a voice-source lane is sent to that its own application
/// process records (a Chromium voice sent to AUX 1 while Chromium's call
/// takes AUX 1 as its microphone: the call hears itself). ["AUX 1", …].
fn send_loops(s: &Shared, channel: &str, source: &str, captures: &[Value], aux_sources: &[(usize, u64)]) -> Vec<String> {
    let Some(c) = s.params.channel(channel) else { return vec![] };
    if !source.starts_with("stream:") || s.params.mix_minus(c) { return vec![] }
    let process = crate::stream_lanes::process(source);
    aux_sources.iter().filter(|(b, index)| {
        s.params.send_of(c, *b) > 0.0 && captures.iter().any(|o| {
            o["source"].as_u64() == Some(*index)
                && o["properties"]["application.process.id"].as_str() == Some(process)
        })
    }).map(|(b, _)| format!("AUX {}", b + 1)).collect()
}

pub(super) fn mics_json(s: &Shared) -> Value {
    let pulse_sources = pulse_objects("sources");
    let mut sources = capture_choices(&pulse_sources);
    sources.extend(remote_sources(s));
    let setups = s.mics.lock().unwrap().clone();
    // A gone device's fallback (Mic 1), then a Remote voice's stream followed.
    let effective = effective_sources(&setups, &sources);
    let mics: Vec<(String, MicSetup)> = setups.into_iter().collect();
    let now: std::collections::BTreeMap<String, String> = mics.iter().map(|(c, _)| (c.clone(), source_now(s, &effective[c]))).collect();
    // Loops need the captures only while a voice-source lane exists.
    let voice_lanes = mics.iter().any(|(_, m)| m.input_send && m.source.starts_with("stream:"));
    let (captures, aux_sources): (Vec<Value>, Vec<(usize, u64)>) = if voice_lanes {
        let aux = crate::links::AUX.iter().enumerate()
            .filter_map(|(b, name)| pulse_sources.iter().find(|v| v["name"] == *name).and_then(|v| v["index"].as_u64()).map(|i| (b, i)))
            .collect();
        (pulse_objects("source-outputs"), aux)
    } else {
        (vec![], vec![])
    };
    let desc = |n: &str| {
        sources
            .iter()
            .find(|v| v["name"] == n)
            .and_then(|v| v["description"].as_str().map(String::from))
            .unwrap_or_else(|| n.to_string())
    };
    json!(mics.iter().map(|(ch, m)| json!({"channel": ch, "source": now[ch], "description": desc(&now[ch]), "monitor": m.monitor, "input_send": m.input_send, "remote": patch_core::mic::remote_source(&m.source), "loops": send_loops(s, ch, &now[ch], &captures, &aux_sources), "present": sources.iter().any(|v| v["name"] == now[ch].as_str()), "chosen": m.source, "fallback": effective[ch] != m.source, "system": m.system, "voice": m.voice, "meter": s.params.channel(ch).and_then(|c| s.params.mic_meter[c].read())})).collect::<Vec<_>>())
}

pub(super) fn select_input(s: &Shared, name: &str) -> Result<Value, String> {
    if name != crate::links::INPUT {
        let sources = capture_sources();
        let whole_device = sources.iter().any(|source| source["name"] == name);
        let selected: Vec<String> = sources
            .into_iter()
            .filter(|source| source["name"] == name || (!whole_device && source["device"] == name))
            .filter_map(|source| source["name"].as_str().map(String::from))
            .collect();
        if selected.is_empty() || selected.len() > 16 {
            return Err("choose an available input with at most sixteen channels".into());
        }
        std::fs::write(crate::session::state_dir().join("input-main"), "false")
            .map_err(|e| e.to_string())?;
        s.params.input_main.store(false, Ordering::Relaxed);
        let mut mics = s.mics.lock().unwrap();
        let (fresh, removed) = assign_selection(&mut mics, &selected)?;
        for channel in &fresh {
            let c = s.params.channel(channel).ok_or("input channel unavailable")?;
            s.params.input_monitor[c].store(false, Ordering::Relaxed);
            s.params.input_send[c].store(true, Ordering::Relaxed);
            s.params.set_voice(c, fresh_system_voice());
            s.params.set_mute(c, false);
        }
        for channel in &removed {
            if let Some(c) = s.params.channel(channel) {
                s.params.set_voice(c, VoiceSetup::OFF);
            }
        }
        save_mics(&mics);
        let assignments = mics
            .iter()
            .map(|(channel, mic)| (channel.clone(), mic.source.clone()))
            .collect();
        drop(mics);
        let mut links = s.links.lock().unwrap();
        links.mics = assignments;
        links.tick();
        drop(links);
        crate::events::kick();
    }
    crate::links::run(&["pactl", "set-default-source", crate::links::INPUT])
        .ok_or("could not select the Patch input mix")?;
    std::fs::write(patch_core::ipc::runtime_dir().join("input-selection"), name)
        .map_err(|e| e.to_string())?;
    crate::links::route_capture_apps();
    Ok(json!("ok"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLUE: &str = "alsa_input.usb-BLUE_BLUE_USB_Audio_2.0_0000-00.analog-stereo";
    const CAM: &str = "alsa_input.usb-046d_0825_D1D6B6E0-02.mono-fallback";
    const BOARD: &str = "alsa_input.pci-0000_80_1f.3.analog-stereo";
    const DESK: &str = "alsa_input.usb-desk-4in";

    fn lane(source: &str, system: bool) -> MicSetup {
        MicSetup { source: source.into(), monitor: false, voice: VoiceSetup::OFF, previous_profile: None, input_send: true, system }
    }

    fn device(name: &str, priority: i64) -> Value {
        json!({"name": name, "channels": 2, "priority": priority, "bluetooth": false})
    }

    /// This desktop on 2026-12-03: the Blue Yeti, the C270 webcam, the board's line in.
    fn here() -> Vec<Value> {
        vec![device(BOARD, 2009), device(CAM, 2100), device(BLUE, 2109)]
    }

    fn port(i: usize) -> String {
        format!("{DESK}:capture_AUX{i}")
    }

    #[test]
    fn choosing_a_mic_changes_only_mic_1_and_keeps_its_voice() {
        let mut mics = Mics::new();
        mics.insert("mic-1".into(), MicSetup { voice: VoiceSetup::default(), monitor: true, ..lane(BLUE, true) });
        mics.insert("mic-2".into(), lane(CAM, false));
        let (fresh, removed) = assign_selection(&mut mics, &[CAM.into()]).unwrap();
        assert!(fresh.is_empty() && removed.is_empty());
        assert_eq!(mics["mic-1"].source, CAM);
        assert_eq!(mics["mic-1"].voice, VoiceSetup::default());
        assert!(mics["mic-1"].monitor && mics["mic-1"].system);
        // The lane added with "+" stays, with its settings (live test 2).
        assert_eq!(mics["mic-2"].source, CAM);
        assert!(!mics["mic-2"].system);
        assign_selection(&mut mics, &[BLUE.into()]).unwrap();
        assert_eq!(mics["mic-1"].source, BLUE);
        assert_eq!(mics.len(), 2);
    }

    #[test]
    fn a_first_choice_makes_mic_1_with_the_raw_device() {
        let mut mics = Mics::new();
        let (fresh, _) = assign_selection(&mut mics, &[BLUE.into()]).unwrap();
        assert_eq!(fresh, ["mic-1"]);
        // As Omarchy after a fresh install: no voice processing.
        assert_eq!(mics["mic-1"].voice, VoiceSetup::OFF);
        assert!(mics["mic-1"].system && !mics["mic-1"].monitor && mics["mic-1"].input_send);
    }

    #[test]
    fn a_remote_voice_on_mic_1_keeps_its_lane() {
        let mut mics = Mics::new();
        mics.insert("mic-1".into(), lane("stream:chromium-1", false));
        let (fresh, _) = assign_selection(&mut mics, &[BLUE.into()]).unwrap();
        assert_eq!(fresh, ["mic-2"]);
        assert_eq!(mics["mic-1"].source, "stream:chromium-1");
        assert_eq!(mics["mic-2"].source, BLUE);
    }

    #[test]
    fn a_multichannel_device_takes_free_lanes_and_gives_them_back() {
        let mut mics = Mics::new();
        mics.insert("mic-1".into(), lane(BLUE, true));
        mics.insert("mic-2".into(), lane(CAM, false));
        let inputs: Vec<String> = (1..=4).map(port).collect();
        let (fresh, removed) = assign_selection(&mut mics, &inputs).unwrap();
        // Mic 1 keeps its settings and takes input 1; the user's lane is skipped.
        assert_eq!(fresh, ["mic-3", "mic-4", "mic-5"]);
        assert!(removed.is_empty());
        assert_eq!(mics["mic-1"].source, port(1));
        assert_eq!(mics["mic-2"].source, CAM);
        assert_eq!(mics["mic-5"].source, port(4));
        assert_eq!(system_lanes(&mics), ["mic-1", "mic-3", "mic-4", "mic-5"]);
        // Back to one microphone: the device's other inputs go, nothing else.
        let (_, removed) = assign_selection(&mut mics, &[BLUE.into()]).unwrap();
        assert_eq!(removed, ["mic-3", "mic-4", "mic-5"]);
        assert_eq!(mics.keys().collect::<Vec<_>>(), ["mic-1", "mic-2"]);
        assert_eq!(mics["mic-1"].source, BLUE);
    }

    #[test]
    fn a_device_with_more_inputs_than_free_lanes_changes_nothing() {
        let mut mics: Mics = patch_core::mic::CHANNELS[1..].iter().map(|c| (c.to_string(), lane(CAM, false))).collect();
        mics.insert("mic-1".into(), lane(BLUE, true));
        let before: Vec<String> = mics.values().map(|m| m.source.clone()).collect();
        assert!(assign_selection(&mut mics, &[port(1), port(2)]).is_err());
        assert_eq!(mics.values().map(|m| m.source.clone()).collect::<Vec<_>>(), before);
    }

    #[test]
    fn an_older_mics_file_adopts_mic_1() {
        let mut mics = Mics::new();
        mics.insert("mic-1".into(), lane(BLUE, false));
        mics.insert("mic-2".into(), lane(CAM, false));
        adopt_system_lanes(&mut mics);
        assert_eq!(system_lanes(&mics), ["mic-1"]);
        // A whole multichannel device, chosen before lanes were marked.
        let mut mics: Mics = (1..=4).map(|i| (format!("mic-{i}"), lane(&port(i), false))).collect();
        mics.insert("mic-5".into(), lane(CAM, false));
        adopt_system_lanes(&mut mics);
        assert_eq!(system_lanes(&mics), ["mic-1", "mic-2", "mic-3", "mic-4"]);
        // A Remote voice is nobody's microphone; marked lanes stay as they are.
        let mut mics = Mics::new();
        mics.insert("mic-1".into(), lane("app-1", false));
        adopt_system_lanes(&mut mics);
        assert!(system_lanes(&mics).is_empty());
        let mut mics = Mics::new();
        mics.insert("mic-1".into(), lane(BLUE, false));
        mics.insert("mic-2".into(), lane(CAM, true));
        adopt_system_lanes(&mut mics);
        assert_eq!(system_lanes(&mics), ["mic-2"]);
    }

    #[test]
    fn mic_1_falls_back_like_wireplumber_and_returns() {
        let mut mics = Mics::new();
        mics.insert("mic-1".into(), lane(BLUE, true));
        assert_eq!(effective_sources(&mics, &here())["mic-1"], BLUE);
        // The Blue switched off (live test 4): the highest priority present.
        let gone = vec![device(BOARD, 2009), device(CAM, 2100)];
        assert_eq!(effective_sources(&mics, &gone)["mic-1"], CAM);
        // Its choice is unchanged: back on the Blue as soon as it returns.
        assert_eq!(mics["mic-1"].source, BLUE);
        assert_eq!(effective_sources(&mics, &here())["mic-1"], BLUE);
    }

    #[test]
    fn the_fallback_skips_lanes_bluetooth_and_single_inputs() {
        let mut mics = Mics::new();
        mics.insert("mic-1".into(), lane(BLUE, true));
        mics.insert("mic-2".into(), lane(CAM, false));
        let mut choices = vec![device(BOARD, 2009), device(CAM, 2100)];
        choices.push(json!({"name": "bluez_input.headset", "channels": 1, "priority": 3000, "bluetooth": true}));
        choices.push(json!({"name": port(1), "channels": 1, "device": DESK}));
        let now = effective_sources(&mics, &choices);
        // The webcam already has its own lane: no doubled microphone.
        assert_eq!(now["mic-1"], BOARD);
        assert_eq!(now["mic-2"], CAM);
        // Nothing left: Mic 1 stays on its absent choice.
        let now = effective_sources(&mics, &[device(CAM, 2100)]);
        assert_eq!(now["mic-1"], BLUE);
        // A lane added with "+" never falls back.
        let mut mics = Mics::new();
        mics.insert("mic-2".into(), lane(BLUE, false));
        assert_eq!(effective_sources(&mics, &[device(CAM, 2100)])["mic-2"], BLUE);
    }

    #[test]
    fn the_bar_shows_what_mic_1_plays() {
        let mut mics = Mics::new();
        mics.insert("mic-1".into(), lane(BLUE, true));
        mics.insert("mic-2".into(), lane(CAM, false));
        let gone = vec![device(BOARD, 2009), device(CAM, 2100)];
        assert_eq!(selection_label(&mics, &effective_sources(&mics, &gone)).as_deref(), Some(BOARD));
        assert_eq!(selection_label(&mics, &effective_sources(&mics, &here())).as_deref(), Some(BLUE));
        let mut mics: Mics = (1..=4).map(|i| (format!("mic-{i}"), lane(&port(i), true))).collect();
        mics.insert("mic-5".into(), lane(CAM, false));
        let desk: Vec<Value> = (1..=4).map(|i| json!({"name": port(i), "channels": 1, "device": DESK})).collect();
        assert_eq!(selection_label(&mics, &effective_sources(&mics, &desk)).as_deref(), Some(DESK));
        assert_eq!(selection_label(&Mics::new(), &Default::default()), None);
    }

    #[test]
    fn outside_switches_to_real_microphones_are_followed() {
        let mut choices = here();
        choices.push(json!({"name": "bluez_input.headset", "channels": 1, "priority": 3000, "bluetooth": true}));
        choices.push(json!({"name": port(1), "channels": 1, "device": DESK}));
        // `pactl set-default-source <webcam>` (live test 3).
        assert_eq!(default_to_follow(CAM, &choices).as_deref(), Some(CAM));
        // Patch's own mixes and monitors are never capture choices; Bluetooth
        // would drop the headphones to call quality.
        for name in [crate::links::INPUT, "patch.aux1", "alsa_output.x.monitor", "bluez_input.headset", port(1).as_str()] {
            assert_eq!(default_to_follow(name, &choices), None, "{name}");
        }
    }

    #[test]
    fn capture_choices_carry_priority_and_bluetooth() {
        let sources = json!([
            {"name": BLUE, "description": "Yeti", "channel_map": "front-left,front-right", "monitor_of_sink": null,
             "properties": {"priority.session": "2109", "device.api": "alsa"}},
            {"name": "bluez_input.headset", "description": "Headset", "channel_map": "mono", "monitor_of_sink": null,
             "properties": {"priority.session": "2000", "device.api": "bluez5"}},
            {"name": "alsa_output.x.monitor", "description": "Monitor", "channel_map": "front-left,front-right", "monitor_of_sink": "alsa_output.x",
             "properties": {}},
            {"name": crate::links::INPUT, "description": "Patch", "channel_map": "front-left,front-right", "monitor_of_sink": null,
             "properties": {}}
        ]);
        let choices = capture_choices_with(sources.as_array().unwrap(), "");
        let names: Vec<_> = choices.iter().map(|v| v["name"].as_str().unwrap()).collect();
        assert_eq!(names, [BLUE, "bluez_input.headset"]);
        assert_eq!(priority(&choices[0]), 2109);
        assert!(followable(&choices[0]) && !followable(&choices[1]));
    }

    #[test]
    fn a_new_default_is_followed_once_it_held() {
        let mut held = DefaultHeld::default();
        let t = std::time::Instant::now();
        let wait = DefaultHeld::SETTLE;
        assert!(!held.held(Some(CAM), t, wait));
        assert!(held.pending());
        // WirePlumber's restart passes the default through other devices.
        assert!(!held.held(Some(BLUE), t + wait, wait));
        assert!(!held.held(Some(BLUE), t + wait + wait / 2, wait));
        assert!(held.held(Some(BLUE), t + wait * 2, wait));
        assert!(!held.pending());
        // Back on the Patch input mix: nothing to follow.
        assert!(!held.held(Some(CAM), t, wait));
        assert!(!held.held(None, t + wait, wait));
        assert!(!held.pending());
    }
}

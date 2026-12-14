//! Hyprland monitor discovery, virtual `STREAM` display lifecycle (matching
//! `omarchy-stream-screen` on Hyprland 0.57+ Lua IPC), and PipeWire audio
//! source discovery so `patch-streamer` and the Omarchy bar plugin work with
//! or without full Patch installed.

use serde_json::{Value, json};
use std::process::{Command, Stdio};
use std::time::Duration;

pub const STREAM_OUTPUT: &str = "STREAM";
pub const STREAM_WIDTH: u32 = 1920;
pub const STREAM_HEIGHT: u32 = 1080;
pub const STREAM_FPS: u32 = 60;

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    pub name: String,
    pub description: String,
    pub width: u32,
    pub height: u32,
    pub refresh_rate: f64,
    pub scale: f64,
    pub x: i32,
    pub y: i32,
    pub focused: bool,
    pub headless: bool,
    pub workspace_id: i64,
    pub windows: usize,
}

impl MonitorInfo {
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "width": self.width,
            "height": self.height,
            "refresh_rate": self.refresh_rate,
            "scale": self.scale,
            "x": self.x,
            "y": self.y,
            "focused": self.focused,
            "headless": self.headless,
            "workspace_id": self.workspace_id,
            "windows": self.windows,
        })
    }
}

#[derive(Debug, Clone)]
pub struct AudioSourceInfo {
    pub source: String,
    pub label: String,
    pub kind: &'static str,
    pub default: bool,
}

impl AudioSourceInfo {
    pub fn to_json(&self) -> Value {
        json!({
            "source": self.source,
            "label": self.label,
            "kind": self.kind,
            "default": self.default,
        })
    }
}

fn hyprctl(args: &[&str]) -> Result<String, String> {
    let out = Command::new("hyprctl")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("could not run hyprctl: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let msg = if !err.is_empty() { err } else { stdout };
        return Err(if msg.is_empty() {
            format!("hyprctl {} failed", args.join(" "))
        } else {
            msg
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn hyprctl_json(cmd: &str) -> Result<Vec<Value>, String> {
    let raw = hyprctl(&[cmd, "-j"])?;
    serde_json::from_str::<Vec<Value>>(&raw).map_err(|e| format!("bad hyprctl {cmd} JSON: {e}"))
}

/// List active Hyprland monitors and their window counts.
pub fn list_monitors() -> Result<Vec<MonitorInfo>, String> {
    let mons = hyprctl_json("monitors")?;
    let clients = hyprctl_json("clients").unwrap_or_default();
    let mut out = Vec::with_capacity(mons.len());
    for m in mons {
        let id = m["id"].as_i64().unwrap_or(-1);
        let name = m["name"].as_str().unwrap_or_default().to_owned();
        let backend = m["hardwareDetails"]["backend"].as_str().unwrap_or_default();
        let headless = backend == "headless" || name == STREAM_OUTPUT || name.starts_with("HEADLESS");
        let windows = clients
            .iter()
            .filter(|c| c["monitor"].as_i64() == Some(id))
            .count();
        out.push(MonitorInfo {
            name,
            description: m["description"].as_str().unwrap_or_default().to_owned(),
            width: m["width"].as_u64().unwrap_or(0) as u32,
            height: m["height"].as_u64().unwrap_or(0) as u32,
            refresh_rate: m["refreshRate"].as_f64().unwrap_or(60.0),
            scale: m["scale"].as_f64().unwrap_or(1.0),
            x: m["x"].as_i64().unwrap_or(0) as i32,
            y: m["y"].as_i64().unwrap_or(0) as i32,
            focused: m["focused"].as_bool().unwrap_or(false),
            headless,
            workspace_id: m["activeWorkspace"]["id"].as_i64().unwrap_or(0),
            windows,
        });
    }
    Ok(out)
}

/// Report whether the virtual `STREAM` display is online, plus monitor list.
pub fn stream_status() -> Result<Value, String> {
    let monitors = list_monitors()?;
    let stream = monitors.iter().find(|m| m.name == STREAM_OUTPUT);
    // The arranger is part of the Patch Streamer bar widget; an older
    // stand-alone one counts too. Looked up on PATH, not through a shell.
    let arranger = std::env::var_os("PATH").is_some_and(|p| {
        std::env::split_paths(&p).any(|d| d.join("omarchy-stream-arranger").is_file())
    });
    // Clean only while STREAM still has the taller mode (a Hyprland config
    // reload resets it); the bar widget then puts it back.
    let crop = stream.and_then(|m| {
        clean_crop().filter(|c| m.width as i32 >= c.x + c.w && m.height as i32 >= c.y + c.h)
    });
    Ok(json!({
        "online": stream.is_some(),
        "name": STREAM_OUTPUT,
        "width": stream.map_or(STREAM_WIDTH, |m| m.width),
        "height": stream.map_or(STREAM_HEIGHT, |m| m.height),
        "workspace_id": stream.map(|m| m.workspace_id),
        "windows": stream.map_or(0, |m| m.windows),
        "arranger_available": arranger,
        "clean": crop.is_some(),
        "crop": crop.map(|c| json!({ "x": c.x, "y": c.y, "w": c.w, "h": c.h })),
        "monitors": monitors.iter().map(MonitorInfo::to_json).collect::<Vec<_>>(),
    }))
}

/// Create the headless `STREAM` monitor at `1920x1080@60` (scale 1) to the
/// right of all physical monitors without stealing focus.
pub fn stream_start() -> Result<Value, String> {
    let mons = list_monitors()?;
    if mons.iter().any(|m| m.name == STREAM_OUTPUT) {
        return stream_status();
    }

    let focused_mon = mons.iter().find(|m| m.focused).map(|m| m.name.clone());
    let right_edge = mons
        .iter()
        .filter(|m| m.name != STREAM_OUTPUT)
        .map(|m| {
            let logical_w = (m.width as f64 / m.scale.max(0.1)).round() as i32;
            m.x + logical_w
        })
        .max()
        .unwrap_or(3072);

    let _ = std::fs::remove_file(clean_path());
    let _ = hyprctl(&["output", "create", "headless", STREAM_OUTPUT])?;
    let lua = format!(
        "hl.monitor({{ output = \"{STREAM_OUTPUT}\", mode = \"{STREAM_WIDTH}x{STREAM_HEIGHT}@{STREAM_FPS}\", position = \"{right_edge}x0\", scale = 1 }})"
    );
    let _ = hyprctl(&["eval", &lua]);

    for _ in 0..15 {
        if list_monitors()
            .map(|ms| ms.iter().any(|m| m.name == STREAM_OUTPUT))
            .unwrap_or(false)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    if let Some(mon) = focused_mon
        && mon != STREAM_OUTPUT
    {
        let mon_json = serde_json::to_string(&mon).unwrap_or_else(|_| "\"DP-1\"".into());
        let _ = hyprctl(&["dispatch", &format!("hl.dsp.focus({{ monitor = {mon_json} }})")]);
    }

    stream_status()
}

/// Return any windows on `STREAM` to the primary desktop workspace, then remove
/// the headless `STREAM` output cleanly.
pub fn stream_stop() -> Result<Value, String> {
    let _ = Command::new("systemctl")
        .args(["--user", "stop", "stream-bg", "stream-keepalive"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    let mons = list_monitors()?;
    let Some(stream_mon) = mons.iter().find(|m| m.name == STREAM_OUTPUT) else {
        return stream_status();
    };
    let stream_ws = stream_mon.workspace_id;

    let primary = mons
        .iter()
        .find(|m| m.name != STREAM_OUTPUT && m.focused)
        .or_else(|| mons.iter().find(|m| m.name != STREAM_OUTPUT));
    let target_ws = primary.map_or(1, |m| m.workspace_id.max(1));

    let clients = hyprctl_json("clients").unwrap_or_default();
    let mut moved = 0usize;
    for c in clients {
        let on_stream = c["workspace"]["id"].as_i64() == Some(stream_ws);
        if on_stream
            && let Some(addr) = c["address"].as_str()
        {
            let win = serde_json::to_string(&format!("address:{addr}")).unwrap_or_default();
            let ws = serde_json::to_string(&target_ws.to_string()).unwrap_or_default();
            let expr = format!("hl.dsp.window.move({{ window = {win}, workspace = {ws}, follow = false }})");
            let _ = hyprctl(&["dispatch", &expr]);
            moved += 1;
        }
    }
    if moved > 0 {
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = std::fs::remove_file(clean_path());
    // Patch windows back on the desktop get their header back.
    set_patch_chrome(-1, false);
    let _ = hyprctl(&["output", "remove", STREAM_OUTPUT])?;
    stream_status()
}

/// Toggle the virtual `STREAM` display on or off.
pub fn stream_toggle() -> Result<Value, String> {
    let mons = list_monitors()?;
    if mons.iter().any(|m| m.name == STREAM_OUTPUT) {
        stream_stop()
    } else {
        stream_start()
    }
}

// ---- Clean screen: STREAM without the bar or window chrome -----------------
//
// The Omarchy bar is a layer on every screen, so on STREAM it can't simply be
// switched off. Instead STREAM grows by the space the bar reserves, and only
// the 1920×1080 below it is streamed (and previewed): the bar is on STREAM,
// never in the picture. Patch windows on STREAM are told they are fullscreen
// while Hyprland keeps them where they were arranged, so they draw their
// picture alone, without their header and key hints.

/// The streamed part of STREAM, in its own (logical) coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

fn runtime_dir() -> std::path::PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("omarchy-patch")
}

fn clean_path() -> std::path::PathBuf {
    runtime_dir().join("stream-clean.json")
}

/// The clean-screen crop, when it is on.
pub fn clean_crop() -> Option<Crop> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(clean_path()).ok()?).ok()?;
    let n = |k: &str| v[k].as_i64().map(|n| n as i32);
    let crop = Crop { x: n("x")?, y: n("y")?, w: n("w")?, h: n("h")? };
    (crop.x >= 0 && crop.y >= 0 && crop.w > 0 && crop.h > 0).then_some(crop)
}

/// The space STREAM's bars reserve: (left, top, right, bottom).
fn reserved(mon: &Value) -> (i32, i32, i32, i32) {
    let r = |i: usize| mon["reserved"][i].as_i64().unwrap_or(0).clamp(0, 400) as i32;
    (r(0), r(1), r(2), r(3))
}

/// Tell Patch windows on STREAM they are fullscreen (picture only) or not,
/// leaving Hyprland's own state (and their place) as it is. A Patch window
/// that has left STREAM gets its header back.
fn set_patch_chrome(stream_ws: i64, bare: bool) {
    for c in hyprctl_json("clients").unwrap_or_default() {
        if c["class"].as_str() != Some("omarchy.patch") {
            continue;
        }
        let Some(addr) = c["address"].as_str() else { continue };
        let internal = c["fullscreen"].as_i64().unwrap_or(0).clamp(0, 3);
        let client = c["fullscreenClient"].as_i64().unwrap_or(0);
        let on_stream = c["workspace"]["id"].as_i64() == Some(stream_ws);
        let Some(want) = chrome_change(internal, client, on_stream, bare) else { continue };
        let win = serde_json::to_string(&format!("address:{addr}")).unwrap_or_default();
        let _ = hyprctl(&[
            "dispatch",
            &format!("hl.dsp.window.fullscreen_state({{ window = {win}, internal = {internal}, client = {want} }})"),
        ]);
    }
}

/// The client fullscreen state a Patch window should get, if it should change:
/// 2 (picture only) on a clean STREAM, 0 (header back) otherwise. A window
/// the user made fullscreen, or one off STREAM that this never touched, is
/// left alone.
fn chrome_change(internal: i64, client: i64, on_stream: bool, bare: bool) -> Option<i64> {
    if internal != 0 {
        return None;
    }
    let want = if bare && on_stream { 2 } else { 0 };
    (client != want && (on_stream || client == 2)).then_some(want)
}

/// The shell's surfaces that must stay out of the picture: the Omarchy bar,
/// the soft shade under it, and the dock.
const SHELL_BARS: [&str; 3] = ["omarchy-bar", "omarchy-bar-mist", "omarchy-dock"];

/// How far the shell's bars reach in from each edge of a monitor: (left, top,
/// right, bottom). Taken from where their layers actually are, so the shade
/// under the bar and a dock that reserves no space count too.
fn shell_bands(mon: &Value, layers: &Value) -> (i32, i32, i32, i32) {
    let int = |v: &Value| v.as_i64().unwrap_or(0) as i32;
    let (mut l, mut t, mut r, mut b) = reserved(mon);
    let (mx, my, mw, mh) = (int(&mon["x"]), int(&mon["y"]), int(&mon["width"]), int(&mon["height"]));
    let name = mon["name"].as_str().unwrap_or_default();
    if let Some(levels) = layers[name]["levels"].as_object() {
        for layer in levels.values().filter_map(Value::as_array).flatten() {
            if !SHELL_BARS.contains(&layer["namespace"].as_str().unwrap_or_default()) {
                continue;
            }
            let (x, y, w, h) = (int(&layer["x"]), int(&layer["y"]), int(&layer["w"]), int(&layer["h"]));
            if w >= mw && h < mh / 2 {
                if y <= my {
                    t = t.max(y + h - my);
                } else if y + h >= my + mh {
                    b = b.max(my + mh - y);
                }
            } else if h >= mh && w < mw / 2 {
                if x <= mx {
                    l = l.max(x + w - mx);
                } else if x + w >= mx + mw {
                    r = r.max(mx + mw - x);
                }
            }
        }
    }
    let c = |v: i32| v.clamp(0, 400);
    (c(l), c(t), c(r), c(b))
}

/// Where a tiled window has to go to fit inside `area` (both x, y, w, h), or
/// None when it already does or what is left would be too small to use.
fn fit_into(rect: (i32, i32, i32, i32), area: (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
    // Within a few pixels of an edge (Hyprland's gaps and border) means at it.
    let snap = |v: i32, edge: i32| if (v - edge).abs() <= 4 { edge } else { v };
    let x0 = snap(rect.0.max(area.0), area.0);
    let y0 = snap(rect.1.max(area.1), area.1);
    let x1 = snap((rect.0 + rect.2).min(area.0 + area.2), area.0 + area.2);
    let y1 = snap((rect.1 + rect.3).min(area.1 + area.3), area.1 + area.3);
    let fitted = (x0, y0, x1 - x0, y1 - y0);
    (fitted != rect && fitted.2 >= 160 && fitted.3 >= 100).then_some(fitted)
}

/// Tiled windows on STREAM that reach into the bars' bands are floated and
/// fitted into the streamed part, so nothing in the picture is cut off.
fn fit_tiled(stream_ws: i64, area: (i32, i32, i32, i32)) {
    for c in hyprctl_json("clients").unwrap_or_default() {
        if c["workspace"]["id"].as_i64() != Some(stream_ws)
            || c["floating"].as_bool() != Some(false)
            || c["fullscreen"].as_i64().unwrap_or(0) != 0
        {
            continue;
        }
        let Some(addr) = c["address"].as_str() else { continue };
        let n = |v: &Value, i: usize| v[i].as_i64().unwrap_or(0) as i32;
        let rect = (n(&c["at"], 0), n(&c["at"], 1), n(&c["size"], 0), n(&c["size"], 1));
        let Some((x, y, w, h)) = fit_into(rect, area) else { continue };
        let win = serde_json::to_string(&format!("address:{addr}")).unwrap_or_default();
        let lua = format!(
            "hl.dispatch(hl.dsp.window.float({{ window = {win}, action = \"on\" }})); \
             hl.dispatch(hl.dsp.window.resize({{ window = {win}, x = {w}, y = {h}, relative = false }})); \
             hl.dispatch(hl.dsp.window.move({{ window = {win}, x = {x}, y = {y}, relative = false }}))"
        );
        let _ = hyprctl(&["eval", &lua]);
    }
}

/// Windows on a clean STREAM have no border (it would show as a line in the
/// picture); with the clean screen off they get Hyprland's usual one back.
fn set_borders(stream_ws: i64, clean: bool) {
    let size = if clean {
        0
    } else {
        hyprctl(&["getoption", "general:border_size", "-j"])
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|v| v["int"].as_i64())
            .unwrap_or(1)
            .clamp(0, 20)
    };
    for c in hyprctl_json("clients").unwrap_or_default() {
        if c["workspace"]["id"].as_i64() != Some(stream_ws) {
            continue;
        }
        let Some(addr) = c["address"].as_str() else { continue };
        let win = serde_json::to_string(&format!("address:{addr}")).unwrap_or_default();
        let _ = hyprctl(&[
            "dispatch",
            &format!("hl.dsp.window.set_prop({{ prop = \"border_size\", value = \"{size}\", window = {win} }})"),
        ]);
    }
}

/// Turn the clean screen on or off (STREAM must be on).
pub fn stream_clean(on: bool) -> Result<Value, String> {
    let mons = hyprctl_json("monitors")?;
    let Some(mon) = mons.iter().find(|m| m["name"].as_str() == Some(STREAM_OUTPUT)) else {
        let _ = std::fs::remove_file(clean_path());
        return Err("Turn on the STREAM display first.".into());
    };
    let layers: Value = hyprctl(&["layers", "-j"])
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or(Value::Null);
    let (l, t, r, b) = shell_bands(mon, &layers);
    let (w, h) = if on {
        (STREAM_WIDTH as i32 + l + r, STREAM_HEIGHT as i32 + t + b)
    } else {
        (STREAM_WIDTH as i32, STREAM_HEIGHT as i32)
    };
    let (x, y) = (mon["x"].as_i64().unwrap_or(0), mon["y"].as_i64().unwrap_or(0));
    let ws = mon["activeWorkspace"]["id"].as_i64().unwrap_or(-1);
    if !on {
        let _ = std::fs::remove_file(clean_path());
    }
    let same = mon["width"].as_i64() == Some(w as i64) && mon["height"].as_i64() == Some(h as i64);
    if !same {
        let lua = format!(
            "hl.monitor({{ output = \"{STREAM_OUTPUT}\", mode = \"{w}x{h}@{STREAM_FPS}\", position = \"{x}x{y}\", scale = 1 }})"
        );
        hyprctl(&["eval", &lua])?;
        // Hyprland applies a mode a moment later; wait for it (at most a second).
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(50));
            let now = hyprctl_json("monitors").unwrap_or_default();
            let m = now.iter().find(|m| m["name"].as_str() == Some(STREAM_OUTPUT));
            if m.is_some_and(|m| m["width"].as_i64() == Some(w as i64) && m["height"].as_i64() == Some(h as i64)) {
                break;
            }
        }
    }
    if on {
        std::fs::create_dir_all(runtime_dir()).map_err(|e| e.to_string())?;
        let crop = json!({ "x": l, "y": t, "w": STREAM_WIDTH, "h": STREAM_HEIGHT });
        let tmp = clean_path().with_extension("tmp");
        std::fs::write(&tmp, crop.to_string()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, clean_path()).map_err(|e| e.to_string())?;
        if !same {
            // Let Hyprland lay the workspace out at the new size first.
            std::thread::sleep(Duration::from_millis(120));
        }
        set_borders(ws, true);
        fit_tiled(ws, (x as i32 + l, y as i32 + t, STREAM_WIDTH as i32, STREAM_HEIGHT as i32));
    } else {
        set_borders(ws, false);
    }
    set_patch_chrome(ws, on);
    stream_status()
}

/// Discover PipeWire audio sources (via `pactl`) for standalone streaming.
/// Patch's own program/bus sources appear first when present, followed by the
/// default output monitor ("What you hear"), then other monitors and inputs.
pub fn list_audio_sources() -> Vec<AudioSourceInfo> {
    let default_sink = Command::new("pactl")
        .args(["get-default-sink"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    let default_monitor = if default_sink.is_empty() {
        String::new()
    } else {
        format!("{default_sink}.monitor")
    };

    let pactl = |args: &[&str]| {
        Command::new("pactl")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };
    // The JSON listing carries the names people know (device nicknames,
    // descriptions); `list short` is the fallback for an older pactl.
    if let Ok(Value::Array(list)) =
        serde_json::from_str::<Value>(&pactl(&["-f", "json", "list", "sources"]))
        && !list.is_empty()
    {
        return describe_sources(&list, &default_monitor);
    }
    parse_pactl_sources(&pactl(&["list", "short", "sources"]), &default_monitor)
}

/// One source as people know it: Patch's buses by their role, a sound card
/// or device by its nickname or product name, never its node name.
struct Named {
    name: String,
    label: String,
    kind: &'static str,
    rank: u8,
}

fn device_name(props: &Value, description: &str) -> String {
    let prop = |k: &str| props.get(k).and_then(Value::as_str).unwrap_or("").trim().to_owned();
    // Generic nicknames ("USB Device 0x46d 0x825", "HDA Intel PCH") say nothing.
    let generic = |n: &str| n.is_empty() || n.contains(" 0x") || n.starts_with("HDA ");
    let nick = prop("node.nick");
    let product = prop("device.product.name");
    let name = if !generic(&nick) {
        nick
    } else if !generic(&product) {
        product
    } else {
        description.trim_start_matches("Monitor of ").to_owned()
    };
    // The motherboard's own sound ("ALC1220 Analog" on PCI) is built-in audio.
    let name = if prop("device.bus") == "pci"
        && prop("device.profile.description").contains("Analog")
        && let Some(chip) = name.strip_suffix(" Analog")
    {
        format!("Built-in audio ({chip})")
    } else {
        name
    };
    let name = if name.chars().count() > 48 {
        format!("{}…", name.chars().take(47).collect::<String>())
    } else {
        name
    };
    if name.is_empty() { "Unnamed device".into() } else { name }
}

fn name_source(name: &str, description: &str, props: &Value, default_monitor: &str) -> Named {
    let named = |label: String, kind: &'static str, rank: u8| Named { name: name.into(), label, kind, rank };
    let patch = |label: &str, rank: u8| named(label.into(), "patch", rank);
    match name {
        "patch.monitor" | "patch.bus.monitor" => return patch("Patch · Everything you hear", 0),
        "patch.program" | "patch.engine.program" | "patch.engine.program.monitor" => {
            return patch("Patch · Program mix", 1);
        }
        "patch.aux1" => return patch("Patch · AUX 1", 2),
        "patch.aux2" => return patch("Patch · AUX 2", 3),
        "patch.input" => return patch("Patch · Microphones", 4),
        "patch.system-sounds.monitor" => return patch("Patch · System sounds", 5),
        _ => {}
    }
    if name.starts_with("patch.") {
        let label = if description.is_empty() { name.to_owned() } else { description.to_owned() };
        return named(label, "patch", 5);
    }
    let device = device_name(props, description);
    if name == default_monitor {
        named(format!("Everything you hear · {device}"), "monitor", 0)
    } else if name.ends_with(".monitor") {
        named(format!("Playing on {device}"), "monitor", 6)
    } else {
        named(format!("Input · {device}"), "input", 7)
    }
}

/// The sources from `pactl -f json list sources`, named and ordered: what
/// you hear first, Patch's buses, then outputs and inputs by name.
pub(crate) fn describe_sources(list: &[Value], default_monitor: &str) -> Vec<AudioSourceInfo> {
    let empty = Value::Null;
    let mut named: Vec<Named> = list
        .iter()
        .filter_map(|s| {
            let name = s.get("name")?.as_str()?.trim();
            if name.is_empty() {
                return None;
            }
            let description = s.get("description").and_then(Value::as_str).unwrap_or("");
            let props = s.get("properties").unwrap_or(&empty);
            Some(name_source(name, description, props, default_monitor))
        })
        .collect();
    named.sort_by(|a, b| {
        a.rank.cmp(&b.rank).then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
    });
    // Two devices with the same name: tell them apart by their node name.
    let labels: Vec<String> = named.iter().map(|n| n.label.clone()).collect();
    let mut all: Vec<AudioSourceInfo> = named
        .into_iter()
        .map(|n| {
            let twins = labels.iter().filter(|l| **l == n.label).count() > 1;
            AudioSourceInfo {
                label: if twins {
                    format!("{} ({})", n.label, friendly_source_name(&n.name))
                } else {
                    n.label
                },
                default: n.name == default_monitor,
                source: format!("device:{}", n.name),
                kind: n.kind,
            }
        })
        .collect();
    if !all.iter().any(|s| s.default)
        && let Some(first) = all.first_mut()
    {
        first.default = true;
    }
    all
}

pub(crate) fn parse_pactl_sources(raw: &str, default_monitor: &str) -> Vec<AudioSourceInfo> {
    let mut patch_sources = Vec::new();
    let mut default_out = Vec::new();
    let mut monitors = Vec::new();
    let mut inputs = Vec::new();

    for line in raw.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 2 {
            continue;
        }
        let name = cols[1].trim();
        if name.is_empty() {
            continue;
        }
        let source = format!("device:{name}");
        if matches!(
            name,
            "patch.program" | "patch.engine.program" | "patch.engine.program.monitor"
        ) {
            patch_sources.push(AudioSourceInfo {
                source,
                label: "Program · Patch engine".into(),
                kind: "patch",
                default: false,
            });
        } else if matches!(name, "patch.monitor" | "patch.bus.monitor") {
            patch_sources.push(AudioSourceInfo {
                source,
                label: "Patch bus".into(),
                kind: "patch",
                default: name == default_monitor,
            });
        } else if name == default_monitor {
            default_out.push(AudioSourceInfo {
                source,
                label: format!("What you hear · {}", friendly_source_name(name)),
                kind: "monitor",
                default: true,
            });
        } else if name.ends_with(".monitor") {
            monitors.push(AudioSourceInfo {
                source,
                label: format!("Output · {}", friendly_source_name(name)),
                kind: "monitor",
                default: false,
            });
        } else {
            inputs.push(AudioSourceInfo {
                source,
                label: format!("Input · {}", friendly_source_name(name)),
                kind: "input",
                default: false,
            });
        }
    }

    let mut all = Vec::new();
    all.extend(patch_sources);
    all.extend(default_out);
    all.extend(monitors);
    all.extend(inputs);

    // If a Patch source is present, prefer it as default; otherwise keep system monitor default.
    if !all.iter().any(|s| s.default)
        && let Some(first) = all.first_mut()
    {
        first.default = true;
    }
    all
}

fn friendly_source_name(raw: &str) -> String {
    let trimmed = raw
        .trim_end_matches(".monitor")
        .trim_start_matches("alsa_output.")
        .trim_start_matches("alsa_input.");
    let short = trimmed
        .strip_prefix("pci-")
        .or_else(|| trimmed.strip_prefix("usb-"))
        .unwrap_or(trimmed);
    let clean = short.replace('_', " ");
    if clean.len() > 42 {
        format!("{}…", &clean[..41])
    } else {
        clean
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_orders_pactl_sources() {
        let sample = "\
42\talsa_output.pci-0000_01_00.1.hdmi-stereo.monitor\tPipeWire\ts32le 2ch 48000Hz\tRUNNING
43\talsa_input.usb-Shure_MV7.mono-fallback\tPipeWire\ts16le 1ch 48000Hz\tSUSPENDED
44\tpatch.bus.monitor\tPipeWire\tfloat32le 2ch 48000Hz\tRUNNING
";
        let list = parse_pactl_sources(
            sample,
            "alsa_output.pci-0000_01_00.1.hdmi-stereo.monitor",
        );
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].source, "device:patch.bus.monitor");
        assert_eq!(list[0].kind, "patch");
        assert_eq!(list[1].kind, "monitor");
        assert!(list[1].default);
        assert_eq!(list[2].kind, "input");
    }

    #[test]
    fn clean_screen_leaves_out_the_bar_its_shade_and_the_dock() {
        let mon = json!({ "name": "STREAM", "x": 3072, "y": 0, "width": 1920, "height": 1080, "reserved": [0, 26, 0, 0] });
        let layers = json!({ "STREAM": { "levels": {
            "0": [{ "namespace": "omarchy-background", "x": 3072, "y": 0, "w": 1920, "h": 1080 }],
            "1": [{ "namespace": "omarchy-bar-mist", "x": 3072, "y": 0, "w": 1920, "h": 39 }],
            "2": [{ "namespace": "omarchy-bar", "x": 3072, "y": 0, "w": 1920, "h": 26 },
                  { "namespace": "omarchy-dock", "x": 3072, "y": 873, "w": 1920, "h": 207 }],
            "3": [{ "namespace": "omarchy-notifications", "x": 4413, "y": 0, "w": 579, "h": 1080 }]
        } } });
        assert_eq!(shell_bands(&mon, &layers), (0, 39, 0, 207));
        // Without layer data, the reserved space still counts.
        assert_eq!(shell_bands(&mon, &Value::Null), (0, 26, 0, 0));
    }

    #[test]
    fn tiled_windows_are_fitted_into_the_streamed_part() {
        let area = (3072, 39, 1920, 1080);
        assert_eq!(fit_into((3082, 36, 1900, 1280), area), Some((3082, 39, 1900, 1080)));
        // Gaps and border at the edges are closed: the window fills the picture.
        assert_eq!(fit_into((3073, 27, 1918, 1298), area), Some((3072, 39, 1920, 1080)));
        assert_eq!(fit_into((3100, 100, 800, 600), area), None);
        assert_eq!(fit_into((3072, 1100, 1920, 200), area), None);
    }

    #[test]
    fn clean_screen_only_touches_patch_windows_it_owns() {
        // On a clean STREAM: picture only, once.
        assert_eq!(chrome_change(0, 0, true, true), Some(2));
        assert_eq!(chrome_change(0, 2, true, true), None);
        // Clean screen off, or the window left STREAM: header back.
        assert_eq!(chrome_change(0, 2, true, false), Some(0));
        assert_eq!(chrome_change(0, 2, false, true), Some(0));
        // Windows it never touched, and real fullscreen, stay as they are.
        assert_eq!(chrome_change(0, 0, false, true), None);
        assert_eq!(chrome_change(0, 1, false, false), None);
        assert_eq!(chrome_change(1, 0, true, true), None);
    }

    #[test]
    fn sources_get_names_people_know() {
        let list: Vec<Value> = serde_json::from_str(
            r#"[
          {"name":"alsa_output.pci-0000_02_00.1.hdmi-stereo.monitor","description":"Monitor of GB206 High Definition Audio Controller Digital Stereo (HDMI) [LG Ultra HD]","properties":{"node.nick":"LG Ultra HD","device.product.name":"GB206 High Definition Audio Controller"}},
          {"name":"alsa_input.usb-046d_0825_D1D6B6E0-02.mono-fallback","description":"Webcam C270 Mono","properties":{"node.nick":"USB Device 0x46d 0x825","device.product.name":"Webcam C270"}},
          {"name":"patch.monitor","description":"Monitor of Patch Output","properties":{}},
          {"name":"patch.program","description":"Patch Program","properties":{}},
          {"name":"patch.aux1","description":"Patch AUX 1","properties":{}},
          {"name":"alsa_input.pci-0000_80_1f.3.analog-stereo","description":"800 Series Chipset Family Audio Context Engine (ACE) Analog Stereo","properties":{"node.nick":"ALC1220 Analog","device.bus":"pci","device.profile.description":"Analog Stereo"}}
        ]"#,
        )
        .unwrap();
        let out = describe_sources(&list, "patch.monitor");
        let labels: Vec<&str> = out.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Patch · Everything you hear",
                "Patch · Program mix",
                "Patch · AUX 1",
                "Playing on LG Ultra HD",
                "Input · Built-in audio (ALC1220)",
                "Input · Webcam C270",
            ]
        );
        assert!(out[0].default);
        assert_eq!(out.iter().filter(|s| s.default).count(), 1);
    }
}

//! PipeWire MIDI patchbay (`Midi/Bridge` per-client splitting) and
//! user-managed virtual sinks/sources (`pv_*`).
//!
//! Uses `pw-dump` for structured node/port/link discovery and exact numeric
//! PipeWire port/link IDs for `pw-link`, avoiding name collisions across
//! identical USB interfaces or duplicate ALSA clients.

use patch_model::audio::{MidiGraph, MidiLink, MidiNode, MidiPort, VirtualDevice, VirtualKind};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::process::{Command, Stdio};


/// A Router window is open. Only then is the whole graph read (`pw-dump`)
/// for MIDI ports and virtual devices: on every graph change, in every Patch
/// process, it was tens of milliseconds of work nobody looked at.
pub static WANTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the MIDI patchbay and virtual devices are read with the graph.
pub fn set_wanted(on: bool) -> bool {
    let changed = WANTED.swap(on, std::sync::atomic::Ordering::Relaxed) != on;
    if changed && on {
        FIRST_READ.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    changed
}

/// A Router just opened: the next refresh reads the patchbay at once, not at
/// the graph reader's next event (up to 10 s later).
pub static FIRST_READ: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const MAX_MIDI_NODES: usize = 64;
const MAX_PORTS_PER_SIDE: usize = 32;
const MAX_MIDI_LINKS: usize = 256;

/// Safe, printable, single-line label without markup characters.
pub fn sanitize_label(raw: &str, max_len: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_len));
    let mut last_space = true;
    for ch in raw.chars() {
        let cleaned = if ch.is_control() || matches!(ch, '<' | '>' | '&') {
            ' '
        } else {
            ch
        };
        if cleaned.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(cleaned);
            last_space = false;
        }
        if out.chars().count() >= max_len {
            break;
        }
    }
    out.trim().to_string()
}

/// Only virtual devices created by Patch (`pv_*`) may be destroyed.
/// This prefix stays distinct from internal `patch.*` engine buses.
pub fn is_managed_virtual_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("pv_") else {
        return false;
    };
    !rest.is_empty()
        && rest.len() <= 60
        && rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// Validate an optional user label for a virtual device.
pub fn valid_virtual_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 40
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn midi_client_number(path: &str) -> Option<u32> {
    let idx = path.find("client_")?;
    let digits: String = path[idx + 7..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<u32>().ok()
}

#[derive(Clone)]
struct RawPort {
    id: u64,
    name: String,
    label: String,
    path: String,
}

/// Split one PipeWire `Midi/Bridge` node into per-ALSA-client boxes (matching
/// `qpwgraph`), keeping the real numeric PipeWire port IDs intact.
fn split_midi_bridge(node_id: u64, fallback_label: &str, inputs: &[RawPort], outputs: &[RawPort]) -> Vec<MidiNode> {
    // Key: (client_number_or_max, group_name)
    let mut groups: BTreeMap<(u32, String), (Option<u32>, Vec<MidiPort>, Vec<MidiPort>)> =
        BTreeMap::new();
    let mut left_in = Vec::new();
    let mut left_out = Vec::new();

    for port in inputs {
        if let Some((group_raw, port_tail)) = port.label.split_once(':') {
            let group = sanitize_label(group_raw, 80);
            let client = midi_client_number(&port.path);
            let key = (client.unwrap_or(u32::MAX), group);
            let entry = groups.entry(key).or_insert((client, Vec::new(), Vec::new()));
            let tail = sanitize_label(port_tail, 80);
            if entry.1.len() < MAX_PORTS_PER_SIDE {
                entry.1.push(MidiPort {
                    id: port.id,
                    name: port.name.clone(),
                    label: if tail.is_empty() { port.label.clone() } else { tail },
                });
            }
        } else if left_in.len() < MAX_PORTS_PER_SIDE {
            left_in.push(MidiPort {
                id: port.id,
                name: port.name.clone(),
                label: port.label.clone(),
            });
        }
    }

    for port in outputs {
        if let Some((group_raw, port_tail)) = port.label.split_once(':') {
            let group = sanitize_label(group_raw, 80);
            let client = midi_client_number(&port.path);
            let key = (client.unwrap_or(u32::MAX), group);
            let entry = groups.entry(key).or_insert((client, Vec::new(), Vec::new()));
            let tail = sanitize_label(port_tail, 80);
            if entry.2.len() < MAX_PORTS_PER_SIDE {
                entry.2.push(MidiPort {
                    id: port.id,
                    name: port.name.clone(),
                    label: if tail.is_empty() { port.label.clone() } else { tail },
                });
            }
        } else if left_out.len() < MAX_PORTS_PER_SIDE {
            left_out.push(MidiPort {
                id: port.id,
                name: port.name.clone(),
                label: port.label.clone(),
            });
        }
    }

    let mut out = Vec::new();
    // People see the device's name; ALSA's client number only tells apart
    // two devices of the same name ("Launchpad · 24", "Launchpad · 28").
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (_, group) in groups.keys() {
        *seen.entry(group.clone()).or_default() += 1;
    }
    for (idx, ((_, group), (client, ins, outs))) in groups.into_iter().enumerate() {
        let name = match client {
            Some(c) => format!("{c}:{group}"),
            None => group.clone(),
        };
        let label = match client {
            Some(c) if seen.get(&group).copied().unwrap_or(0) > 1 => format!("{group} · {c}"),
            _ => group,
        };
        out.push(MidiNode {
            id: format!("midi-{node_id}-{idx}"),
            name,
            label,
            inputs: ins,
            outputs: outs,
        });
    }
    if !left_in.is_empty() || !left_out.is_empty() {
        out.push(MidiNode {
            id: format!("midi-{node_id}"),
            name: fallback_label.to_string(),
            label: fallback_label.to_string(),
            inputs: left_in,
            outputs: left_out,
        });
    }
    out
}

/// Build the MIDI patchbay graph from `pw-dump` objects.
///
/// Filters to `Midi` media classes before applying any node cap so audio,
/// video, or internal engine nodes can never crowd out MIDI devices.
pub fn parse_midi_graph(objects: &[Value]) -> MidiGraph {
    struct RawNode {
        id: u64,
        name: String,
        label: String,
        media_class: String,
    }

    let mut midi_nodes: HashMap<u64, RawNode> = HashMap::new();
    let mut node_order: Vec<u64> = Vec::new();

    for obj in objects {
        if obj.get("type").and_then(Value::as_str) != Some("PipeWire:Interface:Node") {
            continue;
        }
        let Some(id) = obj.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let Some(props) = obj.get("info").and_then(|i| i.get("props")) else {
            continue;
        };
        let media_class = props
            .get("media.class")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !media_class.contains("Midi") {
            continue;
        }
        let name = props
            .get("node.name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let desc = props
            .get("node.description")
            .and_then(Value::as_str)
            .or_else(|| props.get("node.nick").and_then(Value::as_str))
            .unwrap_or(&name);
        let label = sanitize_label(desc, 100);
        let label = if label.is_empty() {
            format!("MIDI {id}")
        } else {
            label
        };
        midi_nodes.insert(
            id,
            RawNode {
                id,
                name,
                label,
                media_class: media_class.to_string(),
            },
        );
        node_order.push(id);
    }

    let mut ports_by_node: HashMap<u64, (Vec<RawPort>, Vec<RawPort>)> = HashMap::new();
    let mut midi_port_ids: HashMap<u64, &str> = HashMap::new();

    for obj in objects {
        if obj.get("type").and_then(Value::as_str) != Some("PipeWire:Interface:Port") {
            continue;
        }
        let Some(id) = obj.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let Some(props) = obj.get("info").and_then(|i| i.get("props")) else {
            continue;
        };
        let Some(node_id) = props.get("node.id").and_then(Value::as_u64) else {
            continue;
        };
        let Some(node) = midi_nodes.get(&node_id) else {
            continue;
        };
        let direction = props
            .get("port.direction")
            .and_then(Value::as_str)
            .unwrap_or("");
        if direction != "in" && direction != "out" {
            continue;
        }
        let port_name = props
            .get("port.name")
            .and_then(Value::as_str)
            .unwrap_or("");
        if port_name.is_empty() {
            continue;
        }
        let node_name = props
            .get("node.name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(&node.name);
        let full_name = if node_name.is_empty() {
            port_name.to_string()
        } else {
            format!("{node_name}:{port_name}")
        };
        let path = props
            .get("object.path")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let raw = RawPort {
            id,
            name: full_name,
            label: sanitize_label(port_name, 80),
            path,
        };
        let entry = ports_by_node.entry(node_id).or_default();
        if direction == "in" {
            entry.0.push(raw);
            midi_port_ids.insert(id, "in");
        } else {
            entry.1.push(raw);
            midi_port_ids.insert(id, "out");
        }
    }

    let mut nodes = Vec::new();
    for node_id in node_order {
        if nodes.len() >= MAX_MIDI_NODES {
            break;
        }
        let Some(raw) = midi_nodes.get(&node_id) else {
            continue;
        };
        let Some((ins, outs)) = ports_by_node.get(&node_id) else {
            continue;
        };
        if ins.is_empty() && outs.is_empty() {
            continue;
        }
        if raw.media_class.contains("Midi/Bridge") {
            for split in split_midi_bridge(raw.id, &raw.label, ins, outs) {
                if nodes.len() >= MAX_MIDI_NODES {
                    break;
                }
                nodes.push(split);
            }
        } else {
            nodes.push(MidiNode {
                id: format!("midi-{}", raw.id),
                name: raw.name.clone(),
                label: raw.label.clone(),
                inputs: ins
                    .iter()
                    .take(MAX_PORTS_PER_SIDE)
                    .map(|p| MidiPort {
                        id: p.id,
                        name: p.name.clone(),
                        label: p.label.clone(),
                    })
                    .collect(),
                outputs: outs
                    .iter()
                    .take(MAX_PORTS_PER_SIDE)
                    .map(|p| MidiPort {
                        id: p.id,
                        name: p.name.clone(),
                        label: p.label.clone(),
                    })
                    .collect(),
            });
        }
    }

    // Collect only links whose endpoints appear in the retained MIDI nodes.
    let mut visible_out = std::collections::HashSet::new();
    let mut visible_in = std::collections::HashSet::new();
    for n in &nodes {
        for p in &n.outputs {
            visible_out.insert(p.id);
        }
        for p in &n.inputs {
            visible_in.insert(p.id);
        }
    }

    let mut links = Vec::new();
    for obj in objects {
        if links.len() >= MAX_MIDI_LINKS {
            break;
        }
        if obj.get("type").and_then(Value::as_str) != Some("PipeWire:Interface:Link") {
            continue;
        }
        let Some(id) = obj.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let Some(props) = obj.get("info").and_then(|i| i.get("props")) else {
            continue;
        };
        let Some(out_port) = props.get("link.output.port").and_then(Value::as_u64) else {
            continue;
        };
        let Some(in_port) = props.get("link.input.port").and_then(Value::as_u64) else {
            continue;
        };
        if visible_out.contains(&out_port) && visible_in.contains(&in_port) {
            links.push(MidiLink {
                id,
                out_port,
                in_port,
            });
        }
    }

    MidiGraph { nodes, links }
}

/// Extract user-managed virtual audio devices (`pv_*`) from `pw-dump`.
pub fn parse_virtual_devices(objects: &[Value]) -> Vec<VirtualDevice> {
    let mut out = Vec::new();
    for obj in objects {
        if obj.get("type").and_then(Value::as_str) != Some("PipeWire:Interface:Node") {
            continue;
        }
        let Some(id) = obj.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let Some(props) = obj.get("info").and_then(|i| i.get("props")) else {
            continue;
        };
        let name = props
            .get("node.name")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !is_managed_virtual_name(name) {
            continue;
        }
        let media_class = props
            .get("media.class")
            .and_then(Value::as_str)
            .unwrap_or("");
        let kind = if media_class.contains("Source") {
            VirtualKind::Source
        } else {
            VirtualKind::Sink
        };
        let desc = props
            .get("node.description")
            .and_then(Value::as_str)
            .unwrap_or(name);
        out.push(VirtualDevice {
            id,
            name: name.to_string(),
            label: sanitize_label(desc, 100),
            kind,
        });
    }
    out
}

fn pw_dump() -> Result<Vec<Value>, String> {
    let output = Command::new("pw-dump")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not run pw-dump: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(sanitize_label(&err, 200));
    }
    serde_json::from_slice::<Vec<Value>>(&output.stdout)
        .map_err(|e| format!("could not parse pw-dump: {e}"))
}

fn run_pw(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not run {program}: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let out = String::from_utf8_lossy(&output.stdout);
        let msg = if !err.trim().is_empty() { err } else { out };
        let clean = sanitize_label(&msg, 200);
        return Err(if clean.is_empty() {
            format!("{program} exited with {}", output.status)
        } else {
            clean
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Read both the live MIDI patchbay and user-managed virtual devices in one `pw-dump`.
pub fn read_live() -> Result<(MidiGraph, Vec<VirtualDevice>), String> {
    let objects = pw_dump()?;
    Ok((parse_midi_graph(&objects), parse_virtual_devices(&objects)))
}

/// Connect two PipeWire MIDI ports using their exact numeric port IDs.
pub fn connect_midi_ports(out_port: u64, in_port: u64) -> Result<(), String> {
    let objects = pw_dump()?;
    let find_dir = |target: u64| -> Option<&str> {
        objects.iter().find_map(|obj| {
            (obj.get("type").and_then(Value::as_str) == Some("PipeWire:Interface:Port")
                && obj.get("id").and_then(Value::as_u64) == Some(target))
            .then(|| {
                obj.get("info")
                    .and_then(|i| i.get("props"))
                    .and_then(|p| p.get("port.direction"))
                    .and_then(Value::as_str)
            })
            .flatten()
        })
    };
    if find_dir(out_port) != Some("out") {
        return Err("source MIDI port not found".into());
    }
    if find_dir(in_port) != Some("in") {
        return Err("target MIDI port not found".into());
    }
    let a = out_port.to_string();
    let b = in_port.to_string();
    run_pw("pw-link", &[&a, &b])?;
    Ok(())
}

/// Disconnect a PipeWire link by its exact numeric link ID.
pub fn disconnect_link(link_id: u64) -> Result<(), String> {
    let id = link_id.to_string();
    run_pw("pw-link", &["-d", &id])?;
    Ok(())
}


/// Where Patch keeps the virtual devices the user made: a PipeWire drop-in,
/// so PipeWire itself creates them again at every start (login, restart),
/// with no work for Patch while it runs.
fn virtual_conf() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".config")))?;
    Some(base.join("pipewire/pipewire.conf.d/60-patch-virtual-devices.conf"))
}

/// The saved virtual devices: (node name, label, kind), from the drop-in.
fn saved_virtuals() -> Vec<(String, String, VirtualKind)> {
    let Some(text) = virtual_conf().and_then(|p| std::fs::read_to_string(p).ok()) else {
        return vec![];
    };
    // One device per line, written by `write_virtuals`: a comment line
    // `# patch-virtual <name> <kind> <label>` precedes each object.
    text.lines()
        .filter_map(|l| l.strip_prefix("# patch-virtual "))
        .filter_map(|rest| {
            let mut f = rest.splitn(3, ' ');
            let name = f.next()?.to_string();
            let kind = match f.next()? {
                "source" => VirtualKind::Source,
                _ => VirtualKind::Sink,
            };
            let label = f.next()?.to_string();
            is_managed_virtual_name(&name).then_some((name, label, kind))
        })
        .collect()
}

/// The node's properties, as PipeWire's config and `pw-cli` both take them.
fn virtual_props(name: &str, label: &str, kind: VirtualKind) -> String {
    let class = match kind {
        VirtualKind::Sink => "Audio/Sink",
        VirtualKind::Source => "Audio/Source/Virtual",
    };
    let label = label.replace(['"', '\\'], "");
    format!(
        "{{ factory.name = support.null-audio-sink node.name = \"{name}\" node.description = \"{label}\" media.class = {class} audio.position = [ FL FR ] object.linger = true monitor.channel-volumes = true }}"
    )
}

fn write_virtuals(list: &[(String, String, VirtualKind)]) -> Result<(), String> {
    let path = virtual_conf().ok_or("no config folder")?;
    if list.is_empty() {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    let mut text = String::from(
        "# Virtual audio devices made in Patch's Router. Patch rewrites this file;\n# remove a device in the Router, not here.\ncontext.objects = [\n",
    );
    for (name, label, kind) in list {
        let k = if *kind == VirtualKind::Source { "source" } else { "sink" };
        text.push_str(&format!(
            "# patch-virtual {name} {k} {label}\n  {{ factory = adapter args = {} }}\n",
            virtual_props(name, label, *kind)
        ));
    }
    text.push_str("]\n");
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension(format!("conf.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// Create a virtual audio output (sink) or input (source) that stays: it is
/// made now (`pw-cli`, no waiting: the graph reader shows it when it appears)
/// and saved, so PipeWire makes it again at every start. Named for people
/// ("Virtual Output 2"); the node name (`pv_out_2`) is Patch's own.
pub fn create_virtual_device(kind: VirtualKind, label: Option<&str>) -> Result<VirtualDevice, String> {
    let mut list = saved_virtuals();
    let (word, prefix) = match kind {
        VirtualKind::Sink => ("Virtual Output", "pv_out_"),
        VirtualKind::Source => ("Virtual Input", "pv_in_"),
    };
    let n = (1..).find(|n| !list.iter().any(|(name, _, _)| name == &format!("{prefix}{n}"))).unwrap_or(1);
    let name = format!("{prefix}{n}");
    let label = match label {
        Some(l) if !l.trim().is_empty() && l.len() <= 40 => l.trim().to_string(),
        Some(_) => return Err("a name of 1 to 40 characters".into()),
        None => format!("{word} {n}"),
    };
    run_pw("pw-cli", &["create-node", "adapter", &virtual_props(&name, &label, kind)])?;
    list.push((name.clone(), label.clone(), kind));
    write_virtuals(&list)?;
    Ok(VirtualDevice { id: 0, name, label, kind })
}

/// Destroy a virtual device created by Patch (`pv_*` only).
pub fn destroy_virtual_device(node_id: u64) -> Result<(), String> {
    let objects = pw_dump()?;
    let target = objects.iter().find(|obj| {
        obj.get("type").and_then(Value::as_str) == Some("PipeWire:Interface:Node")
            && obj.get("id").and_then(Value::as_u64) == Some(node_id)
    });
    let Some(target) = target else {
        return Err("virtual device not found".into());
    };
    let name = target
        .get("info")
        .and_then(|i| i.get("props"))
        .and_then(|p| p.get("node.name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if !is_managed_virtual_name(name) {
        return Err("refusing to destroy a node Patch did not create as a virtual device".into());
    }
    let id = node_id.to_string();
    run_pw("pw-cli", &["destroy", &id])?;
    let name = name.to_string();
    let list: Vec<_> = saved_virtuals().into_iter().filter(|(n, _, _)| *n != name).collect();
    write_virtuals(&list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn splits_midi_bridge_into_per_alsa_client_boxes_and_preserves_port_ids() {
        let mut objects = Vec::new();
        // Add 60 unrelated video/audio nodes BEFORE the MIDI bridge to prove
        // non-MIDI nodes never crowd out MIDI nodes.
        for i in 1..=60u64 {
            objects.push(json!({
                "id": i,
                "type": "PipeWire:Interface:Node",
                "info": { "props": { "node.name": format!("cam-{i}"), "media.class": "Video/Source" } }
            }));
        }
        objects.push(json!({
            "id": 100,
            "type": "PipeWire:Interface:Node",
            "info": { "props": { "node.name": "Midi-Bridge", "node.description": "Midi-Bridge", "media.class": "Midi/Bridge" } }
        }));
        objects.push(json!({
            "id": 201,
            "type": "PipeWire:Interface:Port",
            "info": { "props": { "node.id": 100, "port.direction": "out", "port.name": "UMC404HD 192k:capture_0", "object.path": "alsa:seq:client_16:port_0" } }
        }));
        objects.push(json!({
            "id": 202,
            "type": "PipeWire:Interface:Port",
            "info": { "props": { "node.id": 100, "port.direction": "in", "port.name": "UMC404HD 192k:playback_0", "object.path": "alsa:seq:client_16:port_0" } }
        }));
        objects.push(json!({
            "id": 203,
            "type": "PipeWire:Interface:Port",
            "info": { "props": { "node.id": 100, "port.direction": "in", "port.name": "Midi Through:playback_0", "object.path": "alsa:seq:client_14:port_0" } }
        }));
        objects.push(json!({
            "id": 500,
            "type": "PipeWire:Interface:Link",
            "info": { "props": { "link.output.port": 201, "link.input.port": 203 } }
        }));

        let graph = parse_midi_graph(&objects);
        assert_eq!(graph.nodes.len(), 2);
        assert_eq!(graph.nodes[0].label, "Midi Through");
        assert_eq!(graph.nodes[0].inputs.len(), 1);
        assert_eq!(graph.nodes[0].inputs[0].id, 203);
        assert_eq!(graph.nodes[1].label, "UMC404HD 192k");
        assert_eq!(graph.nodes[1].outputs[0].id, 201);
        assert_eq!(graph.nodes[1].inputs[0].id, 202);
        assert_eq!(graph.links, vec![MidiLink { id: 500, out_port: 201, in_port: 203 }]);
    }

    #[test]
    fn managed_virtual_device_guard_rejects_system_and_patch_buses() {
        assert!(is_managed_virtual_name("pv_sink_1a2b"));
        assert!(is_managed_virtual_name("pv_obs-feed_00ff"));
        assert!(!is_managed_virtual_name("patch"));
        assert!(!is_managed_virtual_name("patch.program"));
        assert!(!is_managed_virtual_name("alsa_output.usb-Focusrite"));
        assert!(!is_managed_virtual_name("pv_"));
        assert!(!is_managed_virtual_name("pv_bad/name"));
    }

    #[test]
    fn parses_virtual_devices_and_sanitizes_markup() {
        let objects = vec![
            json!({
                "id": 701,
                "type": "PipeWire:Interface:Node",
                "info": { "props": {
                    "node.name": "pv_obs_1234",
                    "node.description": "<b>OBS</b> & Mix",
                    "media.class": "Audio/Sink"
                } }
            }),
            json!({
                "id": 702,
                "type": "PipeWire:Interface:Node",
                "info": { "props": {
                    "node.name": "pv_mic_5678",
                    "node.description": "Virtual Mic",
                    "media.class": "Audio/Source"
                } }
            }),
            json!({
                "id": 703,
                "type": "PipeWire:Interface:Node",
                "info": { "props": {
                    "node.name": "patch",
                    "node.description": "Patch",
                    "media.class": "Audio/Sink"
                } }
            }),
        ];
        let v = parse_virtual_devices(&objects);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].id, 701);
        assert_eq!(v[0].kind, VirtualKind::Sink);
        assert_eq!(v[0].label, "b OBS /b Mix");
        assert_eq!(v[1].id, 702);
        assert_eq!(v[1].kind, VirtualKind::Source);
    }
}

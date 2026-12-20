//! The Router's MIDI tab, and the virtual outputs and inputs made there.
//!
//! MIDI boxes follow the devices people own, not PipeWire's nodes: PipeWire
//! puts every hardware MIDI port on one shared node. Each port's
//! `object.path` names its owner before the last `:` (`…:client_14` for
//! `…:client_14:playback_0`), for ALSA, Bluetooth and programs alike and in
//! every PipeWire since 0.3, so ports with the same owner share a box.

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

/// One object of a `pw-dump`: its id and its properties.
struct Obj<'a> {
    id: u64,
    props: &'a Value,
}

impl<'a> Obj<'a> {
    fn text(&self, key: &str) -> Option<&'a str> {
        self.props.get(key)?.as_str().filter(|t| !t.is_empty())
    }

    fn number(&self, key: &str) -> Option<u64> {
        self.props.get(key)?.as_u64()
    }
}

/// The dump's objects of one interface ("Node", "Port", "Link").
fn objects<'a>(dump: &'a [Value], interface: &'a str) -> impl Iterator<Item = Obj<'a>> {
    dump.iter().filter_map(move |o| {
        let is = o.get("type")?.as_str()?.strip_prefix("PipeWire:Interface:")? == interface;
        is.then_some(Obj { id: o.get("id")?.as_u64()?, props: o.pointer("/info/props")? })
    })
}

/// A name from outside on one line: whitespace and control characters become
/// single spaces.
fn one_line(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A box being filled: one device's ports.
struct Device {
    title: String,
    inputs: Vec<MidiPort>,
    outputs: Vec<MidiPort>,
}

/// The MIDI devices, their ports and the cables between them, by name.
pub fn midi_graph(dump: &[Value]) -> MidiGraph {
    let midi: HashMap<u64, Obj> = objects(dump, "Node")
        .filter(|n| n.text("media.class").is_some_and(|c| c.contains("Midi")))
        .map(|n| (n.id, n))
        .collect();

    let mut devices: BTreeMap<(u64, &str), Device> = BTreeMap::new();
    for port in objects(dump, "Port") {
        let Some(node) = port.number("node.id").and_then(|id| midi.get(&id)) else {
            continue;
        };
        let Some(name) = port.text("port.name") else { continue };
        let owner = port.text("object.path").and_then(|p| p.rsplit_once(':')).map_or("", |(owner, _)| owner);
        // "Launchpad:Launchpad MIDI 1": the device, then its port.
        let (title, label) = match port.text("port.alias").unwrap_or(name).split_once(':') {
            Some((device, rest)) => {
                let (device, rest) = (one_line(device), one_line(rest));
                // The box already says the device's name.
                let own = rest.strip_prefix(&device).and_then(|r| r.strip_prefix(' ')).unwrap_or(&rest).to_string();
                (device, own)
            }
            None => {
                let title = ["node.description", "node.nick", "node.name"].iter().find_map(|k| node.text(k));
                (one_line(title.unwrap_or("MIDI")), one_line(name))
            }
        };
        let device = devices
            .entry((node.id, owner))
            .or_insert_with(|| Device { title, inputs: vec![], outputs: vec![] });
        let side = match port.text("port.direction") {
            Some("in") => &mut device.inputs,
            Some("out") => &mut device.outputs,
            _ => continue,
        };
        side.push(MidiPort {
            id: port.id,
            name: one_line(name),
            label: if label.is_empty() { one_line(name) } else { label },
        });
    }
    devices.retain(|_, d| !(d.inputs.is_empty() && d.outputs.is_empty()));

    // Two of the same controller: the number PipeWire gave each tells them
    // apart. Anything else shows its name alone.
    let mut named: HashMap<String, usize> = HashMap::new();
    for d in devices.values() {
        *named.entry(d.title.clone()).or_default() += 1;
    }
    let mut nodes: Vec<MidiNode> = devices
        .into_iter()
        .map(|((node, owner), d)| {
            let label = match owner.rsplit_once('_').and_then(|(_, n)| n.parse::<u32>().ok()) {
                Some(n) if named[&d.title] > 1 => format!("{} · {n}", d.title),
                _ => d.title.clone(),
            };
            MidiNode { id: format!("{node}/{owner}"), name: d.title, label, inputs: d.inputs, outputs: d.outputs }
        })
        .collect();
    // By name, so a device keeps its place when another is plugged in.
    nodes.sort_by_cached_key(|n| (n.label.to_lowercase(), n.id.clone()));

    let shown = |id: u64, side: fn(&MidiNode) -> &[MidiPort]| nodes.iter().any(|n| side(n).iter().any(|p| p.id == id));
    let links = objects(dump, "Link")
        .filter_map(|l| {
            Some(MidiLink {
                id: l.id,
                out_port: l.number("link.output.port")?,
                in_port: l.number("link.input.port")?,
            })
        })
        .filter(|l| shown(l.out_port, |n| &n.outputs) && shown(l.in_port, |n| &n.inputs))
        .collect();
    MidiGraph { nodes, links }
}

/// What a node name Patch gives a virtual device stands for: `pv_out_2` is
/// an output, `pv_in_1` an input, every other name is not Patch's to touch.
fn virtual_kind(name: &str) -> Option<VirtualKind> {
    let (kind, number) = match name.strip_prefix(VIRTUAL_OUT) {
        Some(n) => (VirtualKind::Sink, n),
        None => (VirtualKind::Source, name.strip_prefix(VIRTUAL_IN)?),
    };
    (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())).then_some(kind)
}

const VIRTUAL_OUT: &str = "pv_out_";
const VIRTUAL_IN: &str = "pv_in_";

/// The virtual devices made in Patch that exist now.
pub fn virtual_devices(dump: &[Value]) -> Vec<VirtualDevice> {
    objects(dump, "Node")
        .filter_map(|n| {
            let name = n.text("node.name")?;
            Some(VirtualDevice {
                id: n.id,
                kind: virtual_kind(name)?,
                label: one_line(n.text("node.description").unwrap_or(name)),
                name: name.to_string(),
            })
        })
        .collect()
}

/// Run one of PipeWire's tools and return what it printed.
fn tool(program: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let done = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if done.status.success() {
        return Ok(done.stdout);
    }
    let said = one_line(&String::from_utf8_lossy(&done.stderr));
    Err(if said.is_empty() { format!("{program}: {}", done.status) } else { said })
}

fn dump() -> Result<Vec<Value>, String> {
    serde_json::from_slice(&tool("pw-dump", &[])?).map_err(|e| format!("pw-dump: {e}"))
}

/// The MIDI graph and the virtual devices, from one look at PipeWire.
pub fn read_live() -> Result<(MidiGraph, Vec<VirtualDevice>), String> {
    let dump = dump()?;
    Ok((midi_graph(&dump), virtual_devices(&dump)))
}

/// Patch a MIDI output to a MIDI input. The window may be a moment behind:
/// both ports must still be in the MIDI graph, on the right sides.
pub fn connect_midi_ports(out_port: u64, in_port: u64) -> Result<(), String> {
    let now = midi_graph(&dump()?);
    let has_out = now.nodes.iter().flat_map(|n| &n.outputs).any(|p| p.id == out_port);
    let has_in = now.nodes.iter().flat_map(|n| &n.inputs).any(|p| p.id == in_port);
    if !has_out || !has_in {
        return Err("that MIDI device is gone".into());
    }
    tool("pw-link", &[&out_port.to_string(), &in_port.to_string()]).map(drop)
}

/// Remove a MIDI cable. PipeWire gives a freed id to the next object, which
/// may be an audio cable: only a link still between two MIDI ports is cut.
pub fn disconnect_midi_link(link: u64) -> Result<(), String> {
    if midi_graph(&dump()?).links.iter().all(|l| l.id != link) {
        return Ok(()); // already gone
    }
    tool("pw-link", &["-d", &link.to_string()]).map(drop)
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
            virtual_kind(&name).is_some().then_some((name, label, kind))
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
        VirtualKind::Sink => ("Virtual Output", VIRTUAL_OUT),
        VirtualKind::Source => ("Virtual Input", VIRTUAL_IN),
    };
    let n = (1..).find(|n| !list.iter().any(|(name, _, _)| name == &format!("{prefix}{n}"))).unwrap_or(1);
    let name = format!("{prefix}{n}");
    let label = match label {
        Some(l) if !l.trim().is_empty() && l.len() <= 40 => l.trim().to_string(),
        Some(_) => return Err("a name of 1 to 40 characters".into()),
        None => format!("{word} {n}"),
    };
    tool("pw-cli", &["create-node", "adapter", &virtual_props(&name, &label, kind)])?;
    list.push((name.clone(), label.clone(), kind));
    write_virtuals(&list)?;
    Ok(VirtualDevice { id: 0, name, label, kind })
}

/// Remove a virtual device made in Patch, now and from the saved ones.
pub fn destroy_virtual_device(node_id: u64) -> Result<(), String> {
    let Some(device) = virtual_devices(&dump()?).into_iter().find(|d| d.id == node_id) else {
        return Err("that virtual device is gone".into());
    };
    tool("pw-cli", &["destroy", &node_id.to_string()])?;
    let mut saved = saved_virtuals();
    saved.retain(|(name, _, _)| *name != device.name);
    write_virtuals(&saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(interface: &str, id: u64, props: Value) -> Value {
        json!({ "id": id, "type": format!("PipeWire:Interface:{interface}"), "info": { "props": props } })
    }

    /// A port as PipeWire's ALSA sequencer bridge describes it.
    fn alsa(id: u64, client: u32, device: &str, port: &str, dir: &str) -> Value {
        let side = if dir == "in" { "playback" } else { "capture" };
        obj("Port", id, json!({
            "node.id": 40, "port.direction": dir,
            "port.name": format!("{device}: {port} ({side})"),
            "port.alias": format!("{device}:{port}"),
            "object.path": format!("alsa:seq:default:client_{client}:{side}_0"),
        }))
    }

    fn hardware() -> Vec<Value> {
        vec![
            obj("Node", 40, json!({ "node.name": "Midi-Bridge", "media.class": "Midi/Bridge" })),
            alsa(41, 14, "Midi Through", "Midi Through Port-0", "in"),
            alsa(42, 14, "Midi Through", "Midi Through Port-0", "out"),
            alsa(43, 28, "Launchpad", "Launchpad MIDI 1", "out"),
        ]
    }

    fn labels(g: &MidiGraph) -> Vec<&str> {
        g.nodes.iter().map(|n| n.label.as_str()).collect()
    }

    #[test]
    fn each_hardware_device_is_a_box_with_short_port_names() {
        let g = midi_graph(&hardware());
        assert_eq!(labels(&g), ["Launchpad", "Midi Through"]);
        assert_eq!(g.nodes[0].outputs[0].label, "MIDI 1");
        assert!(g.nodes[0].inputs.is_empty());
        assert_eq!((g.nodes[1].inputs[0].id, g.nodes[1].outputs[0].id), (41, 42));
        assert_eq!(g.nodes[1].inputs[0].label, "Port-0");
    }

    #[test]
    fn only_devices_of_the_same_name_show_their_number() {
        let mut d = hardware();
        d.push(alsa(44, 132, "Launchpad", "Launchpad MIDI 1", "out"));
        assert_eq!(labels(&midi_graph(&d)), ["Launchpad · 132", "Launchpad · 28", "Midi Through"]);
    }

    #[test]
    fn bluetooth_midi_is_one_box_under_its_own_name() {
        let d = [
            obj("Node", 50, json!({ "node.name": "bluez_midi.server", "node.description": "BLE MIDI 1", "media.class": "Midi/Bridge" })),
            obj("Port", 51, json!({ "node.id": 50, "port.direction": "in", "port.name": "in", "port.alias": "in", "object.path": "bluez_midi.server:input_0" })),
            obj("Port", 52, json!({ "node.id": 50, "port.direction": "out", "port.name": "out", "port.alias": "out", "object.path": "bluez_midi.server:output_0" })),
        ];
        let g = midi_graph(&d);
        assert_eq!(labels(&g), ["BLE MIDI 1"]);
        assert_eq!((g.nodes[0].inputs.len(), g.nodes[0].outputs.len()), (1, 1));
    }

    #[test]
    fn audio_ports_and_cables_stay_out() {
        let mut d = hardware();
        d.extend([
            obj("Node", 60, json!({ "node.name": "speakers", "media.class": "Audio/Sink" })),
            obj("Port", 61, json!({ "node.id": 60, "port.direction": "in", "port.name": "playback_FL", "object.path": "alsa:pcm:0:playback_0" })),
            obj("Port", 62, json!({ "node.id": 60, "port.direction": "out", "port.name": "monitor_FL", "object.path": "alsa:pcm:0:monitor_0" })),
            obj("Link", 70, json!({ "link.output.port": 43, "link.input.port": 41 })),
            obj("Link", 71, json!({ "link.output.port": 62, "link.input.port": 61 })),
        ]);
        let g = midi_graph(&d);
        assert_eq!(labels(&g), ["Launchpad", "Midi Through"]);
        assert_eq!(g.links, [MidiLink { id: 70, out_port: 43, in_port: 41 }]);
    }

    #[test]
    fn only_virtual_devices_made_in_patch_are_listed() {
        let node = |id, name: &str, title: &str| {
            obj("Node", id, json!({ "node.name": name, "node.description": title, "media.class": "Audio/Sink" }))
        };
        let d = [
            node(80, "pv_out_2", "R&B\n feed"),
            node(81, "pv_in_1", "Virtual Input 1"),
            node(82, "patch", "Patch"),
            node(83, "pv_out_", "x"),
            node(84, "pv_out_2b", "x"),
            node(85, "alsa_output.usb", "x"),
        ];
        let v: Vec<_> = virtual_devices(&d).into_iter().map(|v| (v.id, v.kind, v.label)).collect();
        assert_eq!(v, [(80, VirtualKind::Sink, "R&B feed".into()), (81, VirtualKind::Source, "Virtual Input 1".into())]);
    }

    /// Reads this machine's PipeWire; changes nothing.
    #[test]
    #[ignore = "needs a running PipeWire"]
    fn live_graph() {
        println!("{:#?}", read_live().unwrap());
    }
}

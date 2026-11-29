//! Routing on the graph: connecting, dropping onto the grid, through-Patch toggles,
//! direct cable disconnects, drag-time refresh deferral, MIDI patchbay, and virtual devices.

use super::*;

pub(super) const MIDI_BOX_W: f32 = 256.0;
pub(super) const MIDI_PORT_TOP: f32 = 28.0;
pub(super) const MIDI_PORT_STEP: f32 = 22.0;

/// Find the MIDI input port whose left-edge connector (or input row) sits under `(x, y)`.
fn midi_input_at(nodes: &[GMidiNode], x: f32, y: f32) -> Option<(String, GMidiPort)> {
    for n in nodes {
        if x < n.x - 16.0 || x > n.x + MIDI_BOX_W * 0.55 {
            continue;
        }
        for p in n.inputs.iter() {
            let py = n.y + MIDI_PORT_TOP + p.row as f32 * MIDI_PORT_STEP + 10.0;
            if (y - py).abs() <= 12.0 {
                return Some((n.label.to_string(), p));
            }
        }
    }
    None
}

fn midi_output_label(nodes: &[GMidiNode], out_port: i32) -> Option<String> {
    for n in nodes {
        for p in n.outputs.iter() {
            if p.id == out_port {
                return Some(format!("{} · {}", n.label, p.label));
            }
        }
    }
    None
}

impl AudioApp {
    /// Pick up changes made outside Patch (new streams, volume keys, devices).
    pub(super) fn refresh_external(&self) {
        // The MIDI patchbay and virtual devices are read only while a Router
        // is open; one opening reads them at once.
        let router = self.windows.borrow().iter().filter_map(|w| w.upgrade()).any(|w| w.get_surface() == "graph");
        if patch_pipewire::patchbay::set_wanted(router) && router {
            self.refresh_graph_now();
        }
        let changed = self.provider.borrow_mut().refresh();
        if let Some(n) = self.provider.borrow_mut().take_notice() {
            *self.toast.borrow_mut() = n;
            self.push_toast();
        }
        if changed {
            self.fix_selection();
            if self.graph_dragging.get() {
                // Keep Router rows frozen while a cable is being dragged so
                // stream churn cannot shift the target out from under the pointer.
                self.graph_dirty.set(true);
            } else {
                self.rebuild_graph();
            }
            self.rebuild_strips();
            self.rebuild_devices();
            self.rebuild_selection();
        } else {
            self.sync_strips();
        }
    }

    pub(super) fn set_graph_dragging(&self, dragging: bool) {
        self.graph_dragging.set(dragging);
        if !dragging && self.graph_dirty.replace(false) {
            self.rebuild_graph();
        }
    }

    pub(super) fn drag_hover(&self, from: &str, col: i32, row: i32) {
        let from_name = self
            .nodes
            .iter()
            .find(|n| n.id == from)
            .map(|n| n.name.to_string())
            .unwrap_or_else(|| from.to_string());
        let target = (col >= 0 && row >= 0)
            .then(|| self.nodes.iter().find(|n| n.col == col && n.row == row))
            .flatten();
        let (hint, valid) = match target {
            Some(t) if t.id == from => (format!("{from_name} · drag to another node"), false),
            Some(t) => {
                let targets = self.provider.borrow().targets(from);
                if let Some((_, label, current)) = targets.iter().find(|(id, _, _)| *id == t.id.as_str()) {
                    if *current {
                        (format!("{from_name} → {label} (already connected)"), true)
                    } else {
                        (format!("{from_name} → {label}"), true)
                    }
                } else {
                    (format!("Can't patch {from_name} → {}", t.name), false)
                }
            }
            None => (format!("Drop {from_name} on a destination to patch"), true),
        };
        let hint: SharedString = hint.into();
        self.broadcast(|s| {
            s.set_graph_drag_hint(hint.clone());
            s.set_graph_drag_valid(valid);
        });
    }

    /// Keep the selection on something that exists.
    pub(super) fn fix_selection(&self) {
        let nodes = self.provider_nodes();
        let sel = self.selected.borrow().clone();
        // Engine microphone channels are Mixer strips, not Router nodes.
        // Validate against both inventories so stream churn cannot discard them.
        if !selection_exists(
            &sel,
            nodes.iter().map(|n| n.id),
            self.provider.borrow().strips().iter().map(|s| s.node),
        ) {
            let first = nodes
                .iter()
                .find(|n| n.kind == NodeKind::Source)
                .map(|n| n.id)
                .unwrap_or("master");
            *self.selected.borrow_mut() = first.to_string();
        }
    }

    pub(super) fn toggle_through_patch(&self, id: &str) {
        let current = self.provider.borrow().through_patch(id);
        let Some(through) = current else {
            *self.toast.borrow_mut() = "Only playback streams can go through Patch.".into();
            self.push_toast();
            return;
        };
        let result = self.provider.borrow_mut().route_through_patch(id, !through);
        *self.toast.borrow_mut() = match result {
            Ok(()) if !through => "Playing through the Patch bus.".into(),
            Ok(()) => "Playing straight to the output.".into(),
            Err(e) => format!("Routing failed: {e}"),
        };
        self.after_routing();
    }

    pub(super) fn connect(&self, from: &str, to: &str) {
        let to_name = self
            .provider
            .borrow()
            .targets(from)
            .into_iter()
            .find(|(id, _, _)| *id == to)
            .map(|(_, name, _)| name.to_string())
            .or_else(|| {
                self.provider_nodes()
                    .into_iter()
                    .find(|n| n.id == to)
                    .map(|n| n.name.to_string())
            })
            .unwrap_or_else(|| to.to_string());
        let main_out = from == "output";
        let to_name = if main_out {
            self.provider
                .borrow()
                .main_outputs()
                .into_iter()
                .find(|o| o.id == to)
                .map(|o| o.name)
                .unwrap_or(to_name)
        } else {
            to_name
        };
        let r = self.provider.borrow_mut().connect(from, to);
        *self.toast.borrow_mut() = match r {
            Ok(()) if main_out => format!("Main output → {to_name}."),
            Ok(()) => format!("Patched to {to_name}."),
            Err(e) => format!("Can't patch there: {e}"),
        };
        self.after_routing();
    }

    pub(super) fn disconnect_edge(&self, from: &str, to: &str) {
        let r = self.provider.borrow_mut().disconnect(from, to);
        *self.toast.borrow_mut() = match r {
            Ok(()) => "Connection removed.".into(),
            Err(e) => format!("Can't disconnect: {e}"),
        };
        self.after_routing();
    }

    /// A cable was dropped in the Graph at (column, row).
    pub(super) fn drop_at(&self, from: &str, col: i32, row: i32) {
        let target = self
            .nodes
            .iter()
            .find(|n| n.col == col && n.row == row)
            .map(|n| n.id.to_string());
        match target {
            Some(t) if t != from => self.connect(from, &t),
            _ => {
                *self.toast.borrow_mut() = "Drop the cable on a destination to patch.".into();
                self.push_toast();
            }
        }
    }

    pub(super) fn midi_hover(&self, out_port: i32, x: f32, y: f32) {
        let nodes: Vec<GMidiNode> = self.midi_nodes.iter().collect();
        let src = midi_output_label(&nodes, out_port).unwrap_or_else(|| format!("#{out_port}"));
        let (hint, valid) = match midi_input_at(&nodes, x, y) {
            Some((node_label, port)) => (format!("{src} → {node_label} · {}", port.label), true),
            None => (format!("Drop {src} on a MIDI input port"), true),
        };
        let hint: SharedString = hint.into();
        self.broadcast(|s| {
            s.set_graph_drag_hint(hint.clone());
            s.set_graph_drag_valid(valid);
        });
    }

    pub(super) fn midi_drop(&self, out_port: i32, x: f32, y: f32) {
        let nodes: Vec<GMidiNode> = self.midi_nodes.iter().collect();
        if let Some((_, port)) = midi_input_at(&nodes, x, y) {
            self.connect_midi(out_port, port.id);
        }
    }

    pub(super) fn connect_midi(&self, out_port: i32, in_port: i32) {
        if out_port <= 0 || in_port <= 0 {
            return;
        }
        let r = self
            .provider
            .borrow_mut()
            .connect_midi(out_port as u64, in_port as u64);
        *self.toast.borrow_mut() = match r {
            Ok(()) => "MIDI ports linked.".into(),
            Err(e) => format!("MIDI link failed: {e}"),
        };
        self.rebuild_midi_and_virtuals();
        self.push_toast();
    }

    pub(super) fn disconnect_midi(&self, link_id: i32) {
        if link_id <= 0 {
            return;
        }
        let r = self.provider.borrow_mut().disconnect_midi(link_id as u64);
        *self.toast.borrow_mut() = match r {
            Ok(()) => "MIDI link removed.".into(),
            Err(e) => format!("MIDI unlink failed: {e}"),
        };
        self.rebuild_midi_and_virtuals();
        self.push_toast();
    }

    pub(super) fn refresh_graph_now(&self) {
        let _ = self.provider.borrow_mut().refresh();
        self.rebuild_graph();
    }

    pub(super) fn create_virtual(&self, kind: &str) {
        let k = if kind == "source" {
            VirtualKind::Source
        } else {
            VirtualKind::Sink
        };
        let r = self.provider.borrow_mut().create_virtual_device(k, None);
        *self.toast.borrow_mut() = match r {
            Ok(dev) => format!("Created {}.", dev.label),
            Err(e) => format!("Could not create virtual device: {e}"),
        };
        self.after_routing();
    }

    pub(super) fn destroy_virtual(&self, node_id: i32) {
        if node_id <= 0 {
            return;
        }
        let r = self
            .provider
            .borrow_mut()
            .destroy_virtual_device(node_id as u64);
        *self.toast.borrow_mut() = match r {
            Ok(()) => "Virtual device removed.".into(),
            Err(e) => format!("Could not remove virtual device: {e}"),
        };
        self.after_routing();
    }

    pub(super) fn restore_routing(&self) {
        let result = self.provider.borrow_mut().restore_routing();
        *self.toast.borrow_mut() = match result {
            Ok(()) => "Restored: streams play straight to the output, Patch bus removed.".into(),
            Err(e) => format!("Restore failed: {e}"),
        };
        self.after_routing();
    }

    pub(super) fn after_routing(&self) {
        self.fix_selection();
        self.rebuild_graph();
        self.rebuild_strips();
        self.rebuild_devices();
        self.rebuild_selection();
        self.push_toast();
    }

    pub(super) fn push_toast(&self) {
        let t: SharedString = self.toast.borrow().as_str().into();
        self.broadcast(|s| s.set_toast(t.clone()));
    }
}

//! Output devices and their pairs and channels, told apart by name: the
//! Router draws one card a device.

use patch_model::audio::NodeKind;

/// How one Router row should read. `group == 0` is not part of a device block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRow {
    pub name: String,
    /// Set when this row is a channel under a device, so the list can say
    /// which device without repeating the name on the canvas.
    pub device: String,
    pub group: u32,
    pub nest: bool,
    pub head: bool,
}

/// Collapse `Device · X` and `Left · X` into one block per device.
///
/// The device row keeps the device name. A channel under it keeps only the
/// channel (`Left`, `Left + Right`). Anything else is unchanged. Group ids
/// follow the first time each device appears, which is the provider's device
/// order because the whole-device rows are listed before the ports.
pub fn device_rows(nodes: &[(NodeKind, &str)]) -> Vec<DeviceRow> {
    let split: Vec<Option<(&str, &str, bool)>> = nodes
        .iter()
        .map(|(kind, name)| {
            if *kind == NodeKind::Destination {
                split_output(name)
            } else {
                None
            }
        })
        .collect();
    let mut order: Vec<&str> = Vec::new();
    for part in split.iter().flatten() {
        if !order.contains(&part.1) {
            order.push(part.1);
        }
    }
    let count = |key: &str| split.iter().flatten().filter(|part| part.1 == key).count();
    let has_device = |key: &str| {
        split
            .iter()
            .flatten()
            .any(|part| part.1 == key && part.2)
    };
    let mut seen_head = Vec::new();
    split
        .iter()
        .enumerate()
        .map(|(i, part)| {
            let Some((left, key, is_device)) = *part else {
                return DeviceRow {
                    name: nodes[i].1.to_string(),
                    device: String::new(),
                    group: 0,
                    nest: false,
                    head: false,
                };
            };
            let group = order.iter().position(|k| *k == key).unwrap_or(0) as u32 + 1;
            let multi = count(key) > 1;
            let nest = multi && !is_device;
            let head = is_device
                || !multi
                || (!has_device(key) && !seen_head.contains(&group));
            if head {
                seen_head.push(group);
            }
            let name = if is_device {
                key.to_string()
            } else if multi {
                left.to_string()
            } else {
                nodes[i].1.to_string()
            };
            DeviceRow {
                name,
                device: key.to_string(),
                group,
                nest,
                head,
            }
        })
        .collect()
}

/// `Device · Focusrite` or `Left + Right · Focusrite`.
/// The bool is the whole-device row.
fn split_output(name: &str) -> Option<(&str, &str, bool)> {
    let (left, right) = name.split_once(" · ")?;
    if left.is_empty() || right.is_empty() {
        return None;
    }
    Some((left, right, left == "Device"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use NodeKind::{Destination, Source};

    #[test]
    fn output_channels_collapse_into_the_device() {
        let rows = device_rows(&[
            (Destination, "Device · Focusrite Scarlett"),
            (Destination, "Device · BLUE USB"),
            (Destination, "Left + Right · Focusrite Scarlett"),
            (Destination, "Left · Focusrite Scarlett"),
            (Destination, "Right · Focusrite Scarlett"),
            (Destination, "Left + Right · BLUE USB"),
            (Source, "Deck A"),
            (Destination, "Headphones"),
            (Destination, "Center · Only"),
        ]);
        assert_eq!(rows[0].name, "Focusrite Scarlett");
        assert!(rows[0].head && !rows[0].nest);
        assert_eq!(rows[2].name, "Left + Right");
        assert!(rows[2].nest && !rows[2].head);
        assert_eq!(rows[3].name, "Left");
        assert_eq!(rows[0].group, rows[2].group);
        assert_eq!(rows[0].group, rows[4].group);
        assert_ne!(rows[0].group, rows[1].group);
        assert_eq!(rows[1].group, rows[5].group);
        assert_eq!(rows[5].name, "Left + Right");
        assert!(rows[5].nest);
        assert_eq!(rows[6].name, "Deck A");
        assert_eq!(rows[6].group, 0);
        assert_eq!(rows[7].name, "Headphones");
        assert_eq!(rows[7].group, 0);
        // A port with no sibling keeps the device in the name.
        assert_eq!(rows[8].name, "Center · Only");
        assert_eq!(rows[8].group, 3);
        assert!(rows[8].head && !rows[8].nest);
    }
}

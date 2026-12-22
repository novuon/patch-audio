//! Which mixer strips a command's strip name means: the engine's own answer,
//! so `mixer.set_gain`, `mixer.set_mute` and `mixer.send` work by name
//! without a window open.

use super::*;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Strip {
    Master,
    /// The DJ Booth, every deck on one fader.
    Dj,
    Bus(String),
    /// An engine channel, with the playback stream that owns it.
    Channel(String, Option<String>),
}

/// A playback stream on its lane.
#[derive(Clone, Debug)]
struct Lane {
    key: String,
    channel: String,
    label: String,
    app: String,
}

fn lanes(s: &Shared) -> Result<Vec<Lane>, String> {
    let known = op_eq_apps(s, &Value::Null)?;
    let links = s.links.lock().unwrap();
    let hidden: Vec<&str> = known["hidden"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    Ok(known["assigned"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, _)| !hidden.contains(&key.as_str()))
        .map(|(key, channel)| Lane {
            key: key.clone(),
            channel: channel.as_str().unwrap_or_default().into(),
            label: known["labels"][key].as_str().unwrap_or(key).into(),
            app: links.stream_apps.get(key).cloned().unwrap_or_else(|| key.clone()),
        })
        .collect())
}

/// The strips `name` means. An application with several streams is all of
/// them; a part of a name counts when only one application has it.
fn resolve(name: &str, channels: &[String], lanes: &[Lane]) -> Result<Vec<Strip>, String> {
    let name = name.trim();
    let lower = name.to_lowercase();
    match lower.as_str() {
        "master" => return Ok(vec![Strip::Master]),
        "dj" => return Ok(vec![Strip::Dj]),
        bus if crate::BUS_NAMES.contains(&bus) => return Ok(vec![Strip::Bus(lower)]),
        _ => {}
    }
    let of = |l: &Lane| Strip::Channel(l.channel.clone(), l.channel.starts_with("stream-").then(|| l.key.clone()));
    if let Some(l) = lanes.iter().find(|l| l.channel == lower) {
        return Ok(vec![of(l)]);
    }
    if channels.contains(&lower) {
        return Ok(vec![Strip::Channel(lower, None)]);
    }
    if let Some(l) = lanes.iter().find(|l| l.key == name || l.label.to_lowercase() == lower) {
        // "Chromium" may be one stream's label and the application of more.
        if l.app.to_lowercase() != lower {
            return Ok(vec![of(l)]);
        }
    }
    let app: Vec<&Lane> = lanes.iter().filter(|l| l.app.to_lowercase() == lower).collect();
    if !app.is_empty() {
        return Ok(app.into_iter().map(of).collect());
    }
    let part: Vec<&Lane> = lanes
        .iter()
        .filter(|l| !lower.is_empty() && (l.app.to_lowercase().contains(&lower) || l.label.to_lowercase().contains(&lower)))
        .collect();
    let apps: std::collections::BTreeSet<&str> = part.iter().map(|l| l.app.as_str()).collect();
    if apps.len() == 1 {
        return Ok(part.into_iter().map(of).collect());
    }
    let playing = if lanes.is_empty() {
        "no application is in the mixer".to_string()
    } else {
        format!("in the mixer: {}", lanes.iter().map(|l| l.label.as_str()).collect::<Vec<_>>().join(", "))
    };
    Err(if apps.is_empty() {
        format!("no mixer strip '{name}' ({playing})")
    } else {
        format!("'{name}' is more than one strip ({playing})")
    })
}

pub(super) fn strips(s: &Shared, name: &str) -> Result<Vec<Strip>, String> {
    // A fixed strip (master, a bus, a deck, a mic) needs no look at what
    // plays: a controller's fader never waits for the graph keeper.
    let streams = |c: &String| c.starts_with("stream-") || c.starts_with("app-");
    if let Ok(found) = resolve(name, &s.params.names, &[])
        && !found.iter().any(|f| matches!(f, Strip::Channel(c, _) if streams(c)))
    {
        return Ok(found);
    }
    let found = resolve(name, &s.params.names, &lanes(s)?)?;
    let remote = s.links.lock().unwrap().remote_lanes();
    for strip in &found {
        if let Strip::Channel(c, _) = strip
            && let Some(mic) = remote.get(c)
        {
            return Err(format!("'{name}' plays through {mic} now: use that strip"));
        }
    }
    Ok(found)
}

/// The loudest of the strips `name` means, dB: what a change starts from.
pub(super) fn strip_gain_db(s: &Shared, name: &str) -> Result<f32, String> {
    let p = &*s.params;
    Ok(strips(s, name)?
        .iter()
        .map(|strip| match strip {
            Strip::Master => 0.0,
            Strip::Dj => s.session.lock().unwrap().mixer.group_db,
            Strip::Bus(b) => crate::BUS_NAMES.iter().position(|n| n == b).map_or(0.0, |b| linear_to_db(p.bus_of(b).0)),
            Strip::Channel(c, _) => p.channel(c).map_or(0.0, |c| linear_to_db(p.gain_of(c))),
        })
        .fold(f32::NEG_INFINITY, f32::max))
}

/// One change on every strip `name` means, through the mixer's own requests.
fn each(s: &Shared, name: &str, request: impl Fn(&Strip) -> Result<Value, String>) -> Result<(), String> {
    for strip in strips(s, name)? {
        let mut req = request(&strip)?;
        if let Strip::Channel(channel, key) = &strip {
            req["channel"] = json!(channel);
            if let Some(key) = key {
                req["stream_key"] = json!(key);
            }
        }
        handle(s, &req)?;
    }
    Ok(())
}

pub(super) fn set_strip_gain(s: &Shared, name: &str, db: f32) -> Result<(), String> {
    each(s, name, |strip| {
        Ok(match strip {
            Strip::Master => json!({"op": "master", "db": db}),
            Strip::Dj => json!({"op": "dj_group", "gain_db": db}),
            Strip::Bus(bus) => json!({"op": "bus", "bus": bus, "db": db}),
            Strip::Channel(..) => json!({"op": "gain", "db": db}),
        })
    })
}

pub(super) fn set_strip_mute(s: &Shared, name: &str, muted: bool) -> Result<(), String> {
    each(s, name, |strip| {
        Ok(match strip {
            Strip::Master => json!({"op": "master", "mute": muted}),
            Strip::Dj => json!({"op": "dj_group", "mute": muted}),
            Strip::Bus(bus) => json!({"op": "bus", "bus": bus, "mute": muted}),
            Strip::Channel(..) => json!({"op": "mute", "muted": muted}),
        })
    })
}

pub(super) fn set_strip_send(s: &Shared, name: &str, bus: &str, db: Option<f32>, pre: Option<bool>) -> Result<(), String> {
    each(s, name, |strip| {
        let mut req = match strip {
            Strip::Master | Strip::Bus(_) => return Err(format!("'{name}' has no sends")),
            Strip::Dj => json!({"op": "send", "channel": "dj", "bus": bus, "db": db}),
            Strip::Channel(..) => json!({"op": "send", "bus": bus, "db": db}),
        };
        if let Some(pre) = pre {
            req["pre"] = json!(pre);
        }
        Ok(req)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lane(n: usize, label: &str, app: &str) -> Lane {
        Lane { key: format!("stream:{n}:1:1"), channel: format!("stream-{n}"), label: label.into(), app: app.into() }
    }

    fn stream(n: usize) -> Strip {
        Strip::Channel(format!("stream-{n}"), Some(format!("stream:{n}:1:1")))
    }

    #[test]
    fn a_name_finds_its_strips_or_says_what_there_is() {
        let channels: Vec<String> = ["bus", "deck-a", "mic-1", "stream-1", "stream-2", "stream-3"].map(String::from).into();
        let lanes = [lane(1, "Chromium 1", "Chromium"), lane(2, "Chromium 2", "Chromium"), lane(3, "Spotify", "spotify")];
        let find = |n: &str| resolve(n, &channels, &lanes);
        assert_eq!(find("Master").unwrap(), [Strip::Master]);
        assert_eq!(find("dj").unwrap(), [Strip::Dj]);
        assert_eq!(find("AUX1").unwrap(), [Strip::Bus("aux1".into())]);
        assert_eq!(find("mic-1").unwrap(), [Strip::Channel("mic-1".into(), None)]);
        assert_eq!(find("chromium").unwrap(), [stream(1), stream(2)], "all of the application's streams");
        assert_eq!(find("Chromium 2").unwrap(), [stream(2)]);
        assert_eq!(find("stream-3").unwrap(), [stream(3)], "with its owner, so a departed stream is refused");
        assert_eq!(find("spot").unwrap(), [stream(3)]);

        assert!(find("i").unwrap_err().contains("more than one"));
        assert!(find("Firefox").unwrap_err().contains("Chromium 1, Chromium 2, Spotify"));
        assert!(find("").is_err());
        assert!(resolve("Firefox", &channels, &[]).unwrap_err().contains("no application"));
    }
}

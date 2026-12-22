//! Where takes go and what they are called, the same from a window and from
//! an agent.

use std::path::PathBuf;

/// "Patch Recordings" in the user's music folder.
pub fn dir() -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let music = std::fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|s| {
            s.lines().find_map(|line| {
                let value = line.trim().strip_prefix("XDG_MUSIC_DIR=")?.trim().trim_matches('"');
                let path = if let Some(rest) = value.strip_prefix("$HOME/") {
                    home.join(rest)
                } else if value == "$HOME" {
                    home.clone()
                } else {
                    value.into()
                };
                path.is_absolute().then_some(path)
            })
        })
        .unwrap_or_else(|| home.join("Music"));
    music.join("Patch Recordings")
}

/// A new take's file name: when (UTC), and what it records.
pub fn name(label: &str) -> String {
    let stamp = patch_engine::librarian::timestamp_utc().replace(':', "");
    let clean: String = label
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { ' ' })
        .collect();
    format!(
        "Patch {stamp} {}-{}.wav",
        clean.split_whitespace().collect::<Vec<_>>().join(" "),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
    )
}

#[test]
fn a_take_is_named_after_its_label_without_path_characters() {
    let n = name("a/../b: Mix");
    assert!(n.starts_with("Patch 2") && n.contains(" a b Mix-") && n.ends_with(".wav"), "{n}");
    assert!(!n.contains('/'));
}

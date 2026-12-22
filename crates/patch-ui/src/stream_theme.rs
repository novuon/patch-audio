//! The theme Patch windows take while they are on the `STREAM` display.
//!
//! The Patch Streamer widget writes the choice to
//! `~/.config/omarchy-patch/stream-theme.toml` (`theme = "nord"`); without
//! the file, or with an empty name, windows on STREAM keep the desktop's
//! theme. The name is an installed Omarchy theme: the user's own
//! (`~/.config/omarchy/themes/<name>`) before the stock one.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A chosen STREAM theme: its name and directory, and a stamp that changes
/// whenever the choice or the theme's colours do.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamTheme {
    pub name: String,
    pub dir: PathBuf,
    pub stamp: Option<SystemTime>,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn config_file() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".config")))?;
    Some(config.join("omarchy-patch/stream-theme.toml"))
}

/// A theme name as Omarchy writes them: no path, nothing hidden.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn stamp(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Where the theme `name` lives, if it is installed.
pub fn theme_dir(name: &str) -> Option<PathBuf> {
    if !valid_name(name) {
        return None;
    }
    let stock = std::env::var_os("OMARCHY_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/share/omarchy"))
        .join("themes");
    let own = home().map(|h| h.join(".config/omarchy/themes"));
    own.into_iter()
        .chain([stock])
        .map(|root| root.join(name))
        .find(|d| d.join("colors.toml").is_file())
}

/// The theme `contents` (the settings file) asks for, if it is installed.
fn parse(contents: &str) -> Option<String> {
    let v: toml::Table = toml::from_str(contents).ok()?;
    let name = v.get("theme")?.as_str()?.trim();
    valid_name(name).then(|| name.to_string())
}

/// The STREAM theme, when one is chosen and installed.
pub fn current() -> Option<StreamTheme> {
    let file = config_file()?;
    let name = parse(&std::fs::read_to_string(&file).ok()?)?;
    let dir = theme_dir(&name)?;
    let stamp = [stamp(&file), stamp(&dir.join("colors.toml")), stamp(&dir.join("patch.toml"))]
        .into_iter()
        .flatten()
        .max();
    Some(StreamTheme { name, dir, stamp })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_theme_name_and_refuses_paths() {
        assert_eq!(parse(r#"theme = "nord""#).as_deref(), Some("nord"));
        assert_eq!(parse(r#"theme = " tokyo-night ""#).as_deref(), Some("tokyo-night"));
        assert_eq!(parse(r#"theme = """#), None);
        assert_eq!(parse(r#"theme = "../etc""#), None);
        assert_eq!(parse(r#"theme = "a/b""#), None);
        assert_eq!(parse(r#"theme = ".hidden""#), None);
        assert_eq!(parse("not toml ="), None);
    }
}

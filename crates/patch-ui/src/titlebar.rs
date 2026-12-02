//! The Patch logo on the window titlebars of Omarchy's floating workspaces.
//!
//! Omarchy's titlebar plugin (`omarchy-hyprland-titlebars`) draws the icon of
//! the desktop entry that claims a window's class, and with app icons on it
//! draws no title, so a window no entry claims gets an empty bar. Patch's
//! windows have the class `omarchy.patch`; `omarchy-patch.desktop` claims it
//! with `StartupWMClass` and names the titlebar's icon with
//! `X-Omarchy-Titlebar-Icon`: the Module alone (no Ink tile).
//!
//! Drawn as the Unit headers draw it (`Module` in `ui/primitives.slint`):
//! the socket in the theme's bright text (Paper on a dark theme), the plug
//! in Patch Red, or in the theme's accent when Settings · Style's "Unit logo
//! follows theme accent" is on. The socket's opening is cut out, so the
//! titlebar shows through it.
//!
//! The plugin keeps an icon it has drawn until the path changes, so each
//! pair of colours is its own file (`titlebar/logo-<socket>-<plug>.svg`) and the entry is
//! rewritten to name it: the plugin rereads entries when their directory
//! changes, within two seconds, and every open titlebar redraws.

use std::path::{Path, PathBuf};

/// Patch Red, the brand (docs/brand.md).
pub const PATCH_RED: &str = "#f0243b";

/// The Module: the socket in `unit`, the plug in `plug`. Geometry as
/// `integration/desktop/omarchy-patch.svg` (docs/patch-style.md, The Module),
/// with the socket's opening and the air around the plug cut out, so the mark
/// stands on any titlebar. Square, centred.
pub fn svg(unit: &str, plug: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="62" height="62" viewBox="19 19 62 62">
  <!-- Patch's mark for window titlebars (crates/patch-ui/src/titlebar.rs). -->
  <path fill="{unit}" fill-rule="evenodd" d="M20.86 32.175H52.79A1.86 1.86 0 0 1 54.65 34.035V43.8H44.42A0.62 0.62 0 0 0 43.8 44.42V55.58A0.62 0.62 0 0 0 44.42 56.2H54.65V65.965A1.86 1.86 0 0 1 52.79 67.825H20.86A1.86 1.86 0 0 1 19 65.965V34.035A1.86 1.86 0 0 1 20.86 32.175Z"/>
  <rect fill="{plug}" x="45.35" y="45.35" width="13.95" height="9.3" rx="0.62"/>
  <rect fill="{plug}" x="57.75" y="38.375" width="23.25" height="23.25" rx="1.86"/>
</svg>
"##
    )
}

/// The socket's and the plug's colours, as the Unit headers' Module.
fn colours(logo_accent: bool) -> (String, String) {
    let p = crate::load_palette();
    let hex = |c: slint::Color| format!("#{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue());
    (hex(p.text_bright), if logo_accent { hex(p.accent) } else { PATCH_RED.into() })
}

fn data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
}

/// `entry` with `key=value` in its `[Desktop Entry]` group, replacing the
/// key's line there or adding one after the group's last line.
pub fn set_key(entry: &str, key: &str, value: &str) -> String {
    let line = format!("{key}={value}");
    let mut out: Vec<String> = Vec::new();
    let mut in_group = false;
    let mut done = false;
    let mut group_end = None;
    for l in entry.lines() {
        if l.starts_with('[') {
            if in_group && !done {
                group_end = Some(out.len());
            }
            in_group = l == "[Desktop Entry]";
        } else if in_group && l.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
            if !done {
                out.push(line.clone());
                done = true;
            }
            continue;
        }
        out.push(l.to_string());
    }
    if !done {
        // After the group's last non-blank line.
        let mut at = group_end.unwrap_or(out.len());
        while at > 0 && out[at - 1].trim().is_empty() {
            at -= 1;
        }
        out.insert(at, line);
    }
    let mut text = out.join("\n");
    text.push('\n');
    text
}

/// Write `text` to `path` through a rename, so a reader never sees half.
fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// Draw the logo in the chosen colour and point Patch's desktop entry at
/// it. Does nothing when the entry isn't the user's own (no Patch install
/// in `~/.local/share/applications`), and writes only what changed.
pub fn sync(logo_accent: bool) -> Result<(), String> {
    let data = data_home().ok_or("no home directory")?;
    let entry_path = data.join("applications/omarchy-patch.desktop");
    let Ok(entry) = std::fs::read_to_string(&entry_path) else {
        return Ok(());
    };
    let (unit, plug) = colours(logo_accent);
    let dir = data.join("omarchy-patch/titlebar");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = format!("logo-{}-{}.svg", &unit[1..], &plug[1..]);
    let icon = dir.join(&name);
    let drawn = svg(&unit, &plug);
    if std::fs::read_to_string(&icon).ok().as_deref() != Some(drawn.as_str()) {
        write_atomic(&icon, &drawn).map_err(|e| e.to_string())?;
    }
    let text = set_key(&entry, "StartupWMClass", "omarchy.patch");
    let text = set_key(&text, "X-Omarchy-Titlebar-Icon", &icon.to_string_lossy());
    if text != entry {
        write_atomic(&entry_path, &text).map_err(|e| e.to_string())?;
    }
    // Earlier colours go once the entry names this one.
    if let Ok(files) = std::fs::read_dir(&dir) {
        for f in files.flatten() {
            let n = f.file_name();
            let n = n.to_string_lossy();
            if n.starts_with("logo-") && n.ends_with(".svg") && n != name {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
    Ok(())
}

/// [`sync`] off the UI thread (it reads the theme and writes files), with
/// the saved "Unit logo follows theme accent".
pub fn sync_in_background() {
    let _ = std::thread::Builder::new()
        .name("patch-titlebar".into())
        .spawn(|| {
            let _ = sync(crate::style::load().logo_accent);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_gains_or_replaces_its_keys_in_its_own_group() {
        let entry = "[Desktop Entry]\nName=Patch\nIcon=omarchy-patch\n\n[Desktop Action x]\nName=X\n";
        let once = set_key(entry, "StartupWMClass", "omarchy.patch");
        assert_eq!(once, "[Desktop Entry]\nName=Patch\nIcon=omarchy-patch\nStartupWMClass=omarchy.patch\n\n[Desktop Action x]\nName=X\n");
        assert_eq!(set_key(&once, "StartupWMClass", "omarchy.patch"), once);
        let icon = set_key(&once, "X-Omarchy-Titlebar-Icon", "/a.svg");
        let again = set_key(&icon, "X-Omarchy-Titlebar-Icon", "/b.svg");
        assert!(again.contains("X-Omarchy-Titlebar-Icon=/b.svg") && !again.contains("/a.svg"));
        assert_eq!(again.matches("X-Omarchy-Titlebar-Icon").count(), 1);
        assert!(again.find("/b.svg").unwrap() < again.find("[Desktop Action").unwrap());
        // A group-less tail entry still gets its key.
        assert_eq!(set_key("[Desktop Entry]\nName=P", "A", "1"), "[Desktop Entry]\nName=P\nA=1\n");
    }

    #[test]
    fn the_mark_is_square_in_its_two_colours() {
        let s = svg("#112233", "#445566");
        assert!(s.contains(r#"viewBox="19 19 62 62""#));
        assert_eq!(s.matches(r##"fill="#112233""##).count(), 1);
        assert_eq!(s.matches(r##"fill="#445566""##).count(), 2);
        // No Ink tile: the titlebar shows through.
        assert!(!s.contains("#141114"));
    }
}

//! Start the standalone viewer outside the lifetime of the control window.
use crate::ui::{PatchWindow, VisualState};
use slint::ComponentHandle;
use std::{path::PathBuf, process::Command};

pub fn open(w: &PatchWindow) {
    let v = w.global::<VisualState>();
    let auto = v.get_tokyo_auto_flight();
    v.set_tokyo_message("Opening Tokyo…".into());
    let win = w.as_weak();
    std::thread::spawn(move || {
        let message = launch(auto).err().unwrap_or_default();
        let _ = win.upgrade_in_event_loop(move |w| {
            w.global::<VisualState>().set_tokyo_message(message.into());
        });
    });
}

fn viewer(clients: &serde_json::Value) -> Option<&str> {
    clients.as_array()?.iter().find_map(|client| {
        if client["class"] != "electron"
            || !matches!(client["title"].as_str()?, "Patch Tokyo · Auto Flight" | "Patch · AI DJ — Tokyo")
        {
            return None;
        }
        let address = client["address"].as_str()?;
        u64::from_str_radix(address.strip_prefix("0x")?, 16).ok()?;
        Some(address)
    })
}

/// The viewer's start script, if it is installed (it is not part of Patch).
pub fn viewer_path() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .map(|data| data.join("omarchy-patch/adapters/tunnel/open"))
        .filter(|p| p.is_file())
}

fn launch(auto: bool) -> Result<(), String> {
    if let Some(clients) = Command::new("hyprctl").args(["clients", "-j"]).output().ok()
        .and_then(|out| serde_json::from_slice(&out.stdout).ok())
        && let Some(address) = viewer(&clients)
    {
        let focus = format!("hl.dsp.focus({{ window = \"address:{address}\" }})");
        return Command::new("hyprctl").args(["dispatch", &focus]).status()
            .map_err(|e| e.to_string())?.success().then_some(())
            .ok_or_else(|| "Tokyo is already open".into());
    }
    let launcher = viewer_path().ok_or("Tokyo viewer is not installed")?;
    // A named transient service also covers double-clicks before the window maps.
    let mut cmd = Command::new("systemd-run");
    cmd.args(["--user", "--collect", "--quiet", "--unit=patch-tokyo", "--property=Type=exec"])
        .arg(launcher).arg("--tokyo");
    if auto { cmd.arg("--auto-flight"); }
    let output = cmd.output().map_err(|e| format!("Cannot start Tokyo · {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(())
}

#[test]
fn finds_only_tokyo_viewers() {
    for title in ["Patch Tokyo · Auto Flight", "Patch · AI DJ — Tokyo"] {
        let list = serde_json::json!([
            {"class":"electron","title":"Patch · AI DJ — Flow","address":"0x1"},
            {"class":"electron","title":title,"address":"0xabc"}
        ]);
        assert_eq!(viewer(&list), Some("0xabc"));
    }
}

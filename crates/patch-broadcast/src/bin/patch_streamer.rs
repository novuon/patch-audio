//! `patch-streamer`: standalone lightweight CLI & detached daemon binary built
//! directly from `patch-broadcast` (no Slint, no full Patch app required),
//! speaking the exact same `$XDG_RUNTIME_DIR/omarchy-patch/broadcast.sock` IPC
//! protocol as `omarchy-patch`.

use patch_broadcast::{daemon, stream_screen, video};
use serde_json::json;
use std::io::Read;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("patch-streamer: {e}");
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    match refs.as_slice() {
        [] | ["-h"] | ["--help"] | ["help"] => {
            print_help();
            Ok(())
        }
        ["--version"] | ["-V"] => {
            println!("patch-streamer {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        ["broadcast-daemon"] => {
            let json = std::env::var(daemon::CONFIG_ENV)
                .map_err(|_| "no broadcast config in environment".to_string())?;
            daemon::run_from_json(&json).map_err(|e| e.to_string())
        }
        ["broadcast-daemon", json] => daemon::run_from_json(json).map_err(|e| e.to_string()),
        ["status"] => {
            let out = match daemon::status() {
                Some(s) => s,
                None => json!({
                    "live": false,
                    "state": "offline",
                    "outcome": daemon::last_outcome(),
                }),
            };
            println!(
                "{}",
                serde_json::to_string(&out).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        ["stop"] => {
            match daemon::stop_and_wait() {
                Ok(r) => {
                    println!("{}", serde_json::to_string(&r).map_err(|e| e.to_string())?);
                    Ok(())
                }
                Err(e) if e == "not broadcasting" => {
                    println!("{}", json!({"stopped": false, "state": "offline"}));
                    Ok(())
                }
                Err(e) => Err(e),
            }
        }
        ["start-env"] => {
            let input = std::env::var("PATCH_STREAMER_CONFIG")
                .map_err(|_| "missing PATCH_STREAMER_CONFIG environment variable".to_string())?;
            let mut v: serde_json::Value = serde_json::from_str(&input)
                .map_err(|e| format!("invalid config JSON: {e}"))?;
            fill_default_source(&mut v);
            let config = daemon::config_from_json(&v)?;
            start_and_report(&config)
        }
        ["start-json"] => {
            let mut input = String::new();
            std::io::stdin()
                .read_to_string(&mut input)
                .map_err(|e| format!("failed reading config JSON from stdin: {e}"))?;
            let mut v: serde_json::Value = serde_json::from_str(&input)
                .map_err(|e| format!("invalid config JSON: {e}"))?;
            fill_default_source(&mut v);
            let config = daemon::config_from_json(&v)?;
            start_and_report(&config)
        }
        ["start", kind, target, rest @ ..] => {
            let config = parse_start_args(kind, target, rest)?;
            start_and_report(&config)
        }
        ["monitors"] => {
            let status = stream_screen::stream_status()?;
            println!(
                "{}",
                serde_json::to_string(&status).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        ["sources"] => {
            let sources: Vec<_> = stream_screen::list_audio_sources()
                .into_iter()
                .map(|s| s.to_json())
                .collect();
            println!(
                "{}",
                serde_json::to_string(&json!({ "sources": sources })).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        ["stream-display", "status"] | ["stream-display"] => {
            let status = stream_screen::stream_status()?;
            println!(
                "{}",
                serde_json::to_string(&status).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        ["stream-display", "start"] => {
            let status = stream_screen::stream_start()?;
            println!(
                "{}",
                serde_json::to_string(&status).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        ["stream-display", "stop"] => {
            let status = stream_screen::stream_stop()?;
            println!(
                "{}",
                serde_json::to_string(&status).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        ["stream-display", "clean", which @ ("on" | "off")] => {
            let status = stream_screen::stream_clean(*which == "on")?;
            println!(
                "{}",
                serde_json::to_string(&status).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        ["stream-display", "toggle"] => {
            let status = stream_screen::stream_toggle()?;
            println!(
                "{}",
                serde_json::to_string(&status).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        other => Err(format!(
            "unknown command `{}` (try `patch-streamer --help`)",
            other.join(" ")
        )),
    }
}

fn default_audio_source() -> (String, String) {
    let list = stream_screen::list_audio_sources();
    if let Some(s) = list.iter().find(|s| s.default).or_else(|| list.first()) {
        (s.source.clone(), s.label.clone())
    } else {
        ("device:patch.engine.program".into(), "Patch program".into())
    }
}

fn fill_default_source(v: &mut serde_json::Value) {
    let empty_src = v["source"].as_str().is_none_or(|s| s.trim().is_empty());
    if empty_src {
        let (src, label) = default_audio_source();
        v["source"] = json!(src);
        if v["label"].as_str().is_none_or(|s| s.trim().is_empty()) {
            v["label"] = json!(label);
        }
    }
    if v["codec"].as_str().is_none_or(|s| s.trim().is_empty()) {
        v["codec"] = json!("aac");
    }
}

fn parse_start_args(kind: &str, target: &str, rest: &[&str]) -> Result<daemon::Config, String> {
    let (default_src, default_label) = default_audio_source();
    let mut v = json!({
        "kind": kind,
        "target": target,
        "source": default_src,
        "label": default_label,
        "codec": if matches!(kind, "rtmp" | "srt") { "aac" } else { "opus" },
        "bitrate": 128,
        "rate": 48_000,
        "channels": 2,
        "name": "Patch Streamer",
    });

    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            "--key-stdin" => {
                let mut secret = String::new();
                std::io::stdin()
                    .read_to_string(&mut secret)
                    .map_err(|e| format!("failed reading key from stdin: {e}"))?;
                v["key"] = json!(secret.trim_end_matches(&['\r', '\n'][..]));
                i += 1;
            }
            "--password-stdin" => {
                let mut secret = String::new();
                std::io::stdin()
                    .read_to_string(&mut secret)
                    .map_err(|e| format!("failed reading password from stdin: {e}"))?;
                v["password"] = json!(secret.trim_end_matches(&['\r', '\n'][..]));
                i += 1;
            }
            flag => {
                let val = rest
                    .get(i + 1)
                    .copied()
                    .ok_or_else(|| format!("missing value for {flag}"))?;
                match flag {
                    "--mount" => v["mount"] = json!(val),
                    "--user" => v["user"] = json!(val),
                    "--password" => v["password"] = json!(val),
                    "--key" => v["key"] = json!(val),
                    "--picture" => v["picture"] = json!(val),
                    "--preset" => v["video_preset"] = json!(val),
                    "--video-bitrate" => {
                        let n: u64 = val
                            .parse()
                            .map_err(|_| format!("invalid --video-bitrate {val}"))?;
                        v["video_bitrate"] = json!(n);
                    }
                    "--codec" => v["codec"] = json!(val),
                    "--name" => v["name"] = json!(val),
                    "--source" => {
                        v["source"] = json!(val);
                        v["label"] = json!(val);
                    }
                    "--label" => v["label"] = json!(val),
                    "--bitrate" => {
                        let n: u64 = val
                            .parse()
                            .map_err(|_| format!("invalid --bitrate {val}"))?;
                        v["bitrate"] = json!(n);
                    }
                    "--rate" => {
                        let n: u64 = val
                            .parse()
                            .map_err(|_| format!("invalid --rate {val}"))?;
                        v["rate"] = json!(n);
                    }
                    other => return Err(format!("unknown option {other}")),
                }
                i += 2;
            }
        }
    }

    daemon::config_from_json(&v)
}

fn start_and_report(config: &daemon::Config) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let asked = daemon::start(&exe, config)?;
    let status = daemon::wait_until_live(asked, Duration::from_secs(12))?;
    println!(
        "{}",
        serde_json::to_string(&status).map_err(|e| e.to_string())?
    );
    if let Some(video::Picture::Output(name)) = config.picture()
        && status["picture_live"] != true
    {
        eprintln!("note: waiting for Wayland output {name} frames");
    }
    Ok(())
}

fn print_help() {
    println!(
        "\
patch-streamer {} — OBS-free Wayland + PipeWire live streamer

USAGE:
  patch-streamer status
  patch-streamer stop
  patch-streamer start <rtmp|srt|icecast|file> <target> [options]
  patch-streamer start-json < config.json
  patch-streamer monitors
  patch-streamer sources
  patch-streamer stream-display [status|start|stop|toggle]
  patch-streamer stream-display clean <on|off>   STREAM without the bar or window chrome

OPTIONS (start):
  --picture <output:STREAM|output:DP-1|performer|visualiser|none>
  --preset <1080p60|1080p30|720p60|720p30>
  --video-bitrate <kbps>
  --source <device:<name>|stream:<id>>
  --key <rtmp-key-or-srt-passphrase> | --key-stdin
  --mount <mount> --user <user> --password <pw> | --password-stdin
  --codec <aac|opus|mp3> --bitrate <kbps> --rate <44100|48000> --name <title>",
        env!("CARGO_PKG_VERSION")
    );
}

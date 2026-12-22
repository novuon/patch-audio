.pragma library

var MAX_JSON_BYTES = 262144;

// Neutralize HTML/markup-shaped characters before passing dynamic text into
// Omarchy-owned components whose internal Text.textFormat cannot be set.
function plainText(value) {
  if (value === null || value === undefined) return "";
  return String(value)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .slice(0, 512);
}

// Device names go into Omarchy's Dropdown, whose text format the plugin
// can't set: drop markup characters and cap the length.
function safeLabel(value) {
  return String(value === undefined || value === null ? "" : value).replace(/[<>&]/g, "").slice(0, 96);
}

function parseJson(text) {
  if (!text || text.length > MAX_JSON_BYTES) return null;
  var trimmed = String(text).trim();
  if (!trimmed) return null;
  try {
    return JSON.parse(trimmed);
  } catch (e) {
    return null;
  }
}

function formatClock(seconds) {
  var s = Math.max(0, Math.floor(Number(seconds) || 0));
  var h = Math.floor(s / 3600);
  var m = Math.floor((s % 3600) / 60);
  var sec = s % 60;
  var pad = function(n) { return n < 10 ? "0" + n : String(n); };
  return pad(h) + ":" + pad(m) + ":" + pad(sec);
}

function formatMegabytes(bytes) {
  var b = Number(bytes) || 0;
  return (b / 1000000).toFixed(1);
}

function ampToDb(amp) {
  var a = Number(amp) || 0;
  if (a <= 0.0001) return "-∞";
  var db = 20 * Math.log(a) / Math.LN10;
  if (!isFinite(db)) return "-∞";
  return db.toFixed(1);
}

function ampToMeter(amp) {
  var a = Number(amp) || 0;
  if (a <= 0.0001) return 0.0;
  var db = 20 * Math.log(a) / Math.LN10;
  if (!isFinite(db)) return 0.0;
  // Map -60 dB .. 0 dB to 0.0 .. 1.0
  var norm = (db + 60.0) / 60.0;
  return Math.max(0.0, Math.min(1.0, norm));
}

function statusState(st) {
  if (!st || typeof st !== "object") return "offline";
  var s = String(st.state || "offline");
  if (s === "live" || s === "connecting" || s === "reconnecting" || s === "error") return s;
  if (s === "offline" && st.outcome && st.outcome.error) return "error";
  return "offline";
}

function isActive(st) {
  var s = statusState(st);
  return s === "live" || s === "connecting" || s === "reconnecting";
}

function statusNote(st) {
  if (!st || typeof st !== "object") return "";
  if (st.error) return String(st.error).slice(0, 240);
  if (st.note) return String(st.note).slice(0, 240);
  if (st.state === "offline" && st.outcome && st.outcome.error) {
    return String(st.outcome.error).slice(0, 240);
  }
  return "";
}

function buildVideoOptions(monitors, streamLabel, monitorTpl, noneLabel) {
  var opts = [];
  var seenStream = false;
  if (Array.isArray(monitors)) {
    for (var i = 0; i < monitors.length; i++) {
      var m = monitors[i];
      if (!m || !m.name) continue;
      var name = String(m.name);
      if (name === "STREAM") {
        seenStream = true;
        opts.unshift({ value: "output:STREAM", label: streamLabel });
      } else {
        // "LG Ultra HD · DP-1 (3840×2160)": the screen's own name first.
        var described = String(m.description || "").replace(/\s+0x[0-9A-Fa-f]+$/, "").trim();
        var label = monitorTpl
          .replace("%1", described || name)
          .replace("%2", name)
          .replace("%3", String(m.width || 0))
          .replace("%4", String(m.height || 0));
        if (!described) label = label.replace(name + " · " + name, name);
        opts.push({ value: "output:" + name, label: safeLabel(label) });
      }
    }
  }
  if (!seenStream) {
    opts.unshift({ value: "output:STREAM", label: streamLabel });
  }
  opts.push({ value: "none", label: noneLabel });
  return opts;
}

function buildAudioOptions(sources) {
  var opts = [];
  if (Array.isArray(sources)) {
    for (var i = 0; i < sources.length; i++) {
      var s = sources[i];
      if (!s || !s.source) continue;
      opts.push({ value: String(s.source), label: safeLabel(s.label || s.source) });
    }
  }
  if (opts.length === 0) {
    opts.push({ value: "device:patch.engine.program", label: "Program · Patch engine" });
  }
  return opts;
}

function defaultAudioValue(sources) {
  if (Array.isArray(sources)) {
    for (var i = 0; i < sources.length; i++) {
      if (sources[i] && sources[i].default && sources[i].source) {
        return String(sources[i].source);
      }
    }
    if (sources.length > 0 && sources[0] && sources[0].source) {
      return String(sources[0].source);
    }
  }
  return "device:patch.engine.program";
}

function buildStartPayload(form) {
  // Twitch is a saved service profile. Only the transport goes to the daemon.
  var twitch = form.kind === "twitch";
  var kind = twitch ? "rtmp" : String(form.kind || "rtmp");
  var isVideoKind = (kind === "rtmp" || kind === "srt");
  var payload = {
    kind: kind,
    target: twitch ? "rtmps://ingest.global-contribute.live-video.net/app" : String(form.target || "").trim(),
    source: String(form.source || ""),
    label: String(form.sourceLabel || form.source || "Audio"),
    mount: String(form.mount || "patch"),
    user: String(form.user || "source"),
    password: kind === "icecast" ? String(form.password || "") : "",
    key: !isVideoKind ? "" : String((twitch ? form.twitchKey : form.key) || "").trim(),
    codec: isVideoKind ? "aac" : String(form.codec || "opus"),
    bitrate: Number(form.bitrate) || 128,
    rate: Number(form.rate) || 48000,
    channels: 2,
    name: "Patch Streamer",
    picture: isVideoKind ? String(form.picture || "output:STREAM") : "none"
  };
  if (twitch && payload.picture === "none") payload.picture = "output:STREAM";
  if (isVideoKind && form.preset) {
    payload.video_preset = String(form.preset);
  }
  return payload;
}

function lastErrorLine(stderrText) {
  if (!stderrText) return "";
  var lines = String(stderrText).trim().split(/\r?\n/);
  for (var i = lines.length - 1; i >= 0; i--) {
    var line = lines[i].trim();
    if (line.length > 0) return line.slice(0, 240);
  }
  return "";
}

var KINDS = ["rtmp", "twitch", "srt", "icecast", "file"];

function validKind(kind) {
  return KINDS.indexOf(String(kind)) >= 0;
}

// What is still missing before Go Live: "" when ready, else "server",
// "key" or "file". An RTMP stream needs the stream key (OBS asks for it
// too) unless the key is already part of the URL the service gave.
function missingSetting(kind, target, key) {
  var t = String(target || "").trim();
  if (kind === "twitch") return String(key || "").trim() ? "" : "key";
  if (kind === "file") return t === "" ? "file" : "";
  if (t === "") return "server";
  if (kind === "rtmp" && String(key || "").trim() === "") {
    var path = t.replace(/^[a-z]+:\/\/[^\/]*/i, "");
    // rtmp://host/app has one path part; rtmp://host/app/key has two.
    if (path.split("/").filter(function(p) { return p !== ""; }).length < 2) return "key";
  }
  return "";
}

function labelFor(options, value) {
  if (Array.isArray(options)) {
    for (var i = 0; i < options.length; i++) {
      if (options[i] && options[i].value === value) return String(options[i].label);
    }
  }
  return String(value || "");
}

// The destination without credentials: host (and path) only, never a user,
// password, query or the key part of a URL.
function displayTarget(kind, target) {
  var t = String(target || "").trim();
  if (kind === "file") return t.slice(0, 200);
  var m = t.match(/^([a-z]+):\/\/(?:[^@\/]*@)?([^\/?#]+)(\/[^?#]*)?/i);
  if (!m) return "";
  var path = (m[3] || "").split("/").filter(function(p) { return p !== ""; });
  return m[2] + (path.length > 0 ? "/" + path[0] : "");
}

// One named rule follows STREAM even if Hyprland assigns a new workspace.
// Replacing it also overrides an earlier hide rule when bars are requested.
function floatingBarRule(show) {
  return 'hl.window_rule({name="patch-stream-floating-bars",enabled=true,' +
    'match={class="^omarchy[.]patch$",workspace="m[STREAM]",float=true},' +
    'tag="' + (show ? "+" : "-") + 'omarchy-titlebar",["hyprbars:no_bar"]=' +
    (show ? "false" : "true") + '})';
}

// A window title as an exact Hyprland regex inside a Lua string.
function titleRegex(title) {
  var clean = String(title).replace(/[\u0000-\u001f\u007f]/g, "")
  var re = "^" + clean.replace(/[.*+?^${}()|[\]\\]/g, "\\$&") + "$"
  return '"' + re.replace(/\\/g, "\\\\").replace(/"/g, '\\"') + '"'
}

// Opacity for windows of one title, on STREAM only.
function opacityRule(index, title, alpha) {
  var a = Math.max(0.2, Math.min(1, Number(alpha) || 1)).toFixed(2)
  return 'hl.window_rule({name="patch-stream-opacity-' + index + '",enabled=true,' +
    'match={title=' + titleRegex(title) + ',workspace="m[STREAM]"},' +
    'opacity="' + a + ' override ' + a + ' override ' + a + ' override"})'
}

function opacityRuleOff(index) {
  return 'hl.window_rule({name="patch-stream-opacity-' + index + '",enabled=false,match={title="^$"}})'
}

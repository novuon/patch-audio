pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls
import Quickshell
import Quickshell.Io
import Quickshell.Hyprland
import qs.Ui
import qs.Commons
import qs.Commons as Commons
import "Model.js" as Model

// Patch Streamer — streams a display or Patch's visuals with PipeWire audio
// to RTMP/RTMPS, SRT, Icecast or a file, from the bar, without OBS. Speaks the
// same broadcast.sock protocol as Patch's Broadcast Unit.
//
// The popup reads top to bottom the way a stream is run: see what goes out
// (preview, level), go live, then the picture, the sound and the stream
// settings (server URL and stream key, kept like OBS keeps them).
Panel {
  id: root
  moduleName: "patch.streamer"
  ipcTarget: "patch.streamer"
  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  readonly property string homeDir: Quickshell.env("HOME") || ""
  readonly property string cli: root.homeDir !== ""
    ? (root.homeDir + "/.local/bin/patch-streamer")
    : "patch-streamer"
  readonly property string settingsPath: root.homeDir !== ""
    ? (root.homeDir + "/.config/patch-streamer/settings.json")
    : ""
  readonly property string helper: decodeURIComponent(
    Qt.resolvedUrl("helper.py").toString().replace(/^file:\/\//, "")
  )

  // Material Design broadcast glyph (md-broadcast U+F0439).
  readonly property string iconGlyph: "\u{F0439}"
  readonly property color fg: Commons.Color.popups.text
  readonly property color muted: Qt.rgba(root.fg.r, root.fg.g, root.fg.b, 0.62)
  readonly property color faint: Qt.rgba(root.fg.r, root.fg.g, root.fg.b, 0.14)
  readonly property var fonts: Style.font
  readonly property string ff: root.fonts.family

  Commons.Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  // ---- State ---------------------------------------------------------------

  property var statusObj: null
  property var monitorObj: null
  property var audioSources: []
  property bool busy: false
  property bool streamBusy: false
  property string actionMessage: ""
  property string errorMessage: ""
  property bool settingsLoaded: false
  property bool secretsLoaded: false
  // The popup's two tabs: "stream" (see it, go live, picture and sound) and
  // "broadcast" (where it goes: server URL and stream key, as in OBS).
  property string tab: "stream"
  property real previewLevel: 0.0

  // Saved in settings.json; the secrets go to a separate owner-only file.
  property string destKind: "rtmp"
  property string destTarget: ""
  property string destKey: ""
  property string twitchKey: ""
  readonly property bool twitch: root.destKind === "twitch"
  property string srtPassphrase: ""
  property string destMount: "patch"
  property string destUser: "source"
  property string destPassword: ""
  property string videoPicture: "output:STREAM"
  property string videoPreset: "1080p60"
  property string audioSource: ""
  property string audioLabel: ""

  readonly property string bcState: Model.statusState(root.statusObj)
  readonly property bool isActive: Model.isActive(root.statusObj)
  readonly property bool isLive: root.bcState === "live"
  readonly property bool sendsVideo: root.twitch || root.destKind === "rtmp" || root.destKind === "srt"
  readonly property bool streamOnline: Boolean(root.monitorObj && root.monitorObj.online)
  readonly property int streamWindows: root.monitorObj ? (Number(root.monitorObj.windows) || 0) : 0
  readonly property real meterLevel: root.isActive && root.statusObj
    ? Model.ampToMeter(root.statusObj.level) : Model.ampToMeter(root.previewLevel)
  readonly property string peakText: root.isActive && root.statusObj
    ? Model.ampToDb(root.statusObj.peak) : Model.ampToDb(root.previewLevel)
  readonly property int dropoutsCount: root.isActive && root.statusObj ? (Number(root.statusObj.dropouts) || 0) : 0
  readonly property string uptimeText: root.isActive && root.statusObj ? Model.formatClock(root.statusObj.wall) : ""
  readonly property string sentMbText: root.isActive && root.statusObj ? Model.formatMegabytes(root.statusObj.bytes) : "0.0"
  readonly property bool pictureWaiting: root.isActive && root.statusObj && root.statusObj.picture && root.statusObj.picture_live === false
  readonly property string statusNoteText: root.errorMessage !== "" ? root.errorMessage : Model.statusNote(root.statusObj)
  readonly property string missingSetting: Model.missingSetting(root.destKind, root.destTarget, root.twitch ? root.twitchKey : root.destKey)
  readonly property bool ready: root.missingSetting === ""

  readonly property var videoOptions: Model.buildVideoOptions(
    root.monitorObj ? root.monitorObj.monitors : [],
    strings.t("video.stream"),
    strings.t("video.monitor"),
    strings.t("video.none")
  )
  readonly property var audioOptions: Model.buildAudioOptions(root.audioSources)
  readonly property var presetOptions: [
    { value: "1080p60", label: strings.t("preset.1080p60") },
    { value: "1080p30", label: strings.t("preset.1080p30") },
    { value: "720p60", label: strings.t("preset.720p60") },
    { value: "720p30", label: strings.t("preset.720p30") }
  ]
  readonly property var kindOptions: [
    { value: "rtmp", label: strings.t("kind.rtmp") },
    { value: "twitch", label: strings.t("kind.twitch") },
    { value: "srt", label: strings.t("kind.srt") },
    { value: "icecast", label: strings.t("kind.icecast") },
    { value: "file", label: strings.t("kind.file") }
  ]

  // ---- Behaviour -----------------------------------------------------------

  function statusHeading() {
    if (root.bcState === "live") return strings.t("state.live")
    if (root.bcState === "connecting") return strings.t("state.connecting")
    if (root.bcState === "reconnecting") return strings.t("state.reconnecting")
    if (root.bcState === "error") return strings.t("state.error")
    return strings.t("state.offline")
  }

  function tooltipLabel() {
    if (root.bcState === "live") return strings.t("tooltip.live").arg(Model.plainText(root.uptimeText))
    if (root.bcState === "connecting") return strings.t("tooltip.connecting")
    if (root.bcState === "reconnecting") return strings.t("tooltip.reconnecting")
    if (root.bcState === "error") return strings.t("tooltip.error")
    return strings.t("tooltip.offline")
  }

  function missingText() {
    if (root.missingSetting === "file") return strings.t("missing.file")
    if (root.missingSetting === "key") return strings.t("missing.key")
    return strings.t("missing.server")
  }

  function previewNoteText() {
    if (!previewView.online)
      return root.videoPicture === "output:STREAM" ? strings.t("preview.streamOff") : strings.t("preview.displayGone")
    return strings.t("preview.waiting")
  }

  function refreshStatus() {
    if (!statusProc.running) statusProc.running = true
  }

  function refreshDevices() {
    if (!monitorsProc.running) monitorsProc.running = true
    if (!sourcesProc.running) sourcesProc.running = true
  }

  function saveSettings() {
    if (root.settingsPath === "" || !root.settingsLoaded) return
    if (saveProc.running) { saveRetry.restart(); return }
    saveProc.environment = {
      PATCH_STREAMER_SETTINGS_PATH: root.settingsPath,
      PATCH_STREAMER_SETTINGS_JSON: JSON.stringify({
        kind: root.destKind,
        target: root.destTarget,
        mount: root.destMount,
        user: root.destUser,
        picture: root.videoPicture,
        preset: root.videoPreset,
        source: root.audioSource,
        sourceLabel: root.audioLabel,
        clean: root.cleanWanted,
        floatingTitleBars: root.floatingTitleBars,
        background: { on: root.bgOn, source: root.bgSource, path: root.bgPath, seconds: root.bgSeconds }
      }, null, 2)
    }
    saveProc.running = true
  }

  function saveSecrets() {
    if (!root.secretsLoaded) return
    if (saveSecretsProc.running) { saveSecretsRetry.restart(); return }
    saveSecretsProc.environment = {
      PATCH_STREAMER_SECRETS: JSON.stringify({
        rtmpKey: root.destKey,
        twitchKey: root.twitchKey,
        srtPassphrase: root.srtPassphrase,
        icecastPassword: root.destPassword
      })
    }
    saveSecretsProc.running = true
  }

  function toggleStreamDisplay() {
    if (root.streamBusy || streamToggleProc.running) return
    root.streamBusy = true
    root.holdCapture()
    streamToggleStart.restart()
  }

  Timer { id: streamToggleStart; interval: 150; onTriggered: streamToggleProc.running = true }

  function startBroadcast() {
    if (root.busy || root.isActive) return
    if (!root.ready) {
      root.tab = "broadcast"
      return
    }
    root.errorMessage = ""
    root.actionMessage = strings.t("action.starting")
    root.busy = true
    root.saveSettings()
    startProc.environment = {
      PATCH_STREAMER_CONFIG: JSON.stringify(Model.buildStartPayload({
        kind: root.destKind,
        target: root.destTarget,
        twitchKey: root.twitchKey,
        key: root.destKind === "srt" ? root.srtPassphrase : root.destKey,
        mount: root.destMount,
        user: root.destUser,
        password: root.destPassword,
        picture: root.videoPicture,
        preset: root.videoPreset,
        source: root.audioSource,
        sourceLabel: root.audioLabel
      }))
    }
    startProc.running = true
  }

  function stopBroadcast() {
    if (root.busy || !root.isActive) return
    root.errorMessage = ""
    root.actionMessage = strings.t("action.stopping")
    root.busy = true
    stopProc.running = true
  }

  // ---- Background processes (arguments only; no shell) ---------------------

  Process {
    id: statusProc
    command: [root.cli, "status"]
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var parsed = Model.parseJson(text)
        if (parsed) root.statusObj = parsed
      }
    }
  }

  Process {
    id: monitorsProc
    command: [root.cli, "monitors"]
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var parsed = Model.parseJson(text)
        if (parsed) root.monitorObj = parsed
      }
    }
  }

  Process {
    id: sourcesProc
    command: [root.cli, "sources"]
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var parsed = Model.parseJson(text)
        if (parsed && Array.isArray(parsed.sources)) {
          root.audioSources = parsed.sources
          if (root.audioSource === "") {
            root.audioSource = Model.defaultAudioValue(parsed.sources)
            root.audioLabel = Model.labelFor(root.audioOptions, root.audioSource)
          }
        }
      }
    }
  }

  Process {
    id: streamToggleProc
    command: [root.cli, "stream-display", "toggle"]
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var parsed = Model.parseJson(text)
        if (parsed) root.monitorObj = parsed
      }
    }
    stderr: StdioCollector { id: streamErr; waitForEnd: true }
    onExited: function(code) {
      root.streamBusy = false
      if (code !== 0) root.errorMessage = Model.lastErrorLine(streamErr.text)
      else if (root.cleanWanted && root.streamOnline) root.applyClean()
      root.refreshDevices()
    }
  }

  Process {
    id: startProc
    command: [root.cli, "start-env"]
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var parsed = Model.parseJson(text)
        if (parsed) root.statusObj = parsed
      }
    }
    stderr: StdioCollector { id: startErr; waitForEnd: true }
    onExited: function(code) {
      root.busy = false
      root.actionMessage = ""
      root.errorMessage = code !== 0
        ? (Model.lastErrorLine(startErr.text) || strings.t("error.missingBinary"))
        : ""
      root.refreshStatus()
    }
  }

  Process {
    id: stopProc
    command: [root.cli, "stop"]
    stderr: StdioCollector { id: stopErr; waitForEnd: true }
    onExited: function(code) {
      root.busy = false
      root.actionMessage = ""
      if (code !== 0) root.errorMessage = Model.lastErrorLine(stopErr.text)
      root.refreshStatus()
    }
  }

  Process {
    id: loadSettingsProc
    command: ["cat", root.settingsPath]
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var parsed = Model.parseJson(text)
        if (parsed && typeof parsed === "object") {
          if (parsed.kind && Model.validKind(parsed.kind)) root.destKind = String(parsed.kind)
          if (parsed.target !== undefined) root.destTarget = String(parsed.target).slice(0, 2048)
          if (parsed.mount) root.destMount = String(parsed.mount).slice(0, 256)
          if (parsed.user) root.destUser = String(parsed.user).slice(0, 256)
          if (parsed.picture && String(parsed.picture).startsWith("output:") || parsed.picture === "none")
            root.videoPicture = String(parsed.picture).slice(0, 80)
          if (root.twitch && root.videoPicture === "none") root.videoPicture = "output:STREAM"
          if (parsed.preset) root.videoPreset = String(parsed.preset).slice(0, 16)
          if (parsed.source) root.audioSource = String(parsed.source).slice(0, 256)
          if (parsed.sourceLabel) root.audioLabel = String(parsed.sourceLabel).slice(0, 256)
          root.cleanWanted = parsed.clean === true
          root.floatingTitleBars = parsed.floatingTitleBars === true
          const b = parsed.background
          if (b && typeof b === "object") {
            root.bgOn = b.on === true
            if (b.source === "theme" || b.source === "path") root.bgSource = b.source
            if (typeof b.path === "string") root.bgPath = b.path.slice(0, 1024)
            if (Number.isInteger(b.seconds)) root.bgSeconds = Math.max(0, Math.min(86400, b.seconds))
          }
        }
      }
    }
    onExited: {
      root.settingsLoaded = true
      // First run, or nothing set up yet: open the stream settings (once the
      // saved key is known too; settings also load at start, keys never do).
      if (root.secretsLoaded && !root.ready && !root.isActive) root.tab = "broadcast"
    }
  }

  Process {
    id: loadSecretsProc
    command: ["python3", root.helper, "secrets-load"]
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var parsed = Model.parseJson(text)
        if (parsed && typeof parsed === "object") {
          if (root.twitchKey === "") root.twitchKey = String(parsed.twitchKey || "")
          if (root.destKey === "") root.destKey = String(parsed.rtmpKey || "")
          if (root.srtPassphrase === "") root.srtPassphrase = String(parsed.srtPassphrase || "")
          if (root.destPassword === "") root.destPassword = String(parsed.icecastPassword || "")
        }
      }
    }
    onExited: {
      root.secretsLoaded = true
      if (root.settingsLoaded && !root.ready && !root.isActive) root.tab = "broadcast"
    }
  }

  Process {
    id: saveSecretsProc
    command: ["python3", root.helper, "secrets-save"]
    stderr: StdioCollector { id: secretsErr; waitForEnd: true }
    onExited: function(code) {
      if (code !== 0) root.errorMessage = strings.t("error.saveSecrets")
    }
  }

  Timer { id: saveSecretsRetry; interval: 300; onTriggered: root.saveSecrets() }
  Timer { id: saveSecretsSoon; interval: 400; onTriggered: root.saveSecrets() }

  Process {
    id: saveProc
    command: [
      "python3", "-c",
      "import os, pathlib; p = pathlib.Path(os.environ['PATCH_STREAMER_SETTINGS_PATH']); p.parent.mkdir(parents=True, exist_ok=True); t = p.with_name(p.name + '.tmp'); t.write_text(os.environ['PATCH_STREAMER_SETTINGS_JSON']); os.replace(t, p)"
    ]
  }

  Timer { id: saveRetry; interval: 300; onTriggered: root.saveSettings() }

  // Preview: the compositor draws the picture live (StreamView), only while
  // the popup is open; no screenshots, nothing else runs for it.
  readonly property bool previewWanted: root.opened && root.sendsVideo && root.videoPicture.startsWith("output:")
  readonly property string previewScreen: root.videoPicture.startsWith("output:") ? root.videoPicture.slice(7) : ""
  // STREAM's clean screen: only the part below the bar goes out.
  readonly property var streamCrop: root.monitorObj && root.monitorObj.clean && root.monitorObj.crop ? root.monitorObj.crop : null

  // Level meter before going live (while live, the engine's own level shows).
  readonly property bool meterWanted: root.opened && !root.isActive && root.audioSource.startsWith("device:")

  function restartMeter() {
    meterProc.running = false
    root.previewLevel = 0
    if (root.meterWanted) meterRestart.restart()
  }

  onMeterWantedChanged: root.restartMeter()
  onAudioSourceChanged: root.restartMeter()

  Timer { id: meterRestart; interval: 50; onTriggered: if (root.meterWanted) meterProc.running = true }

  Process {
    id: meterProc
    command: ["python3", root.helper, "meter", root.audioSource]
    stdout: SplitParser {
      onRead: function(line) {
        const v = Number(line)
        if (isFinite(v)) root.previewLevel = Math.max(0, Math.min(1, v))
      }
    }
  }

  Timer {
    interval: (root.opened || root.isActive) ? 1000 : 12000
    running: true
    repeat: true
    triggeredOnStart: true
    onTriggered: root.refreshStatus()
  }

  onOpenedChanged: {
    if (!opened) return
    if (!root.settingsLoaded && root.settingsPath !== "") loadSettingsProc.running = true
    if (!root.secretsLoaded) loadSecretsProc.running = true
    root.refreshStatus()
    root.refreshDevices()
  }

  // ---- Clean screen and the arranger -----------------------------------------

  // Hyprbars belongs to the compositor. Leave Patch's own frame, the
  // broadcast crop and the floating window rectangles alone.
  property bool floatingTitleBars: false
  readonly property bool ownsBarRule: root.settingsLoaded && arrangerIpc.enabled
  onOwnsBarRuleChanged: if (root.ownsBarRule) { barsAgain.restart(); root.reloadThemes(); opacityAgain.restart() }

  function setFloatingTitleBars(show) {
    root.floatingTitleBars = show
    root.saveSettings()
    barsAgain.restart()
  }

  Timer {
    id: barsAgain
    interval: 100
    onTriggered: {
      if (!root.ownsBarRule) return
      if (barsProc.running) { restart(); return }
      barsProc.command = ["hyprctl", "eval", Model.floatingBarRule(root.floatingTitleBars)]
      barsProc.running = true
    }
  }

  Process {
    id: barsProc
    stdout: StdioCollector { id: barsResult; waitForEnd: true }
    onExited: function(code) {
      if (code !== 0 || barsResult.text.trim() !== "ok")
        root.errorMessage = strings.t("error.floatingBars")
    }
  }

  // Clean screen: STREAM streams without the bar, and Patch windows on it
  // without their header and key hints. Kept in settings and put back when
  // STREAM comes on, Hyprland reloads, or a Patch window arrives on STREAM.
  property bool cleanWanted: false
  property bool cleanBusy: false

  function setClean(on) {
    root.cleanWanted = on
    root.saveSettings()
    root.applyClean()
  }

  function applyClean() {
    if (cleanProc.running || cleanStart.running) { cleanAgain.restart(); return }
    root.cleanBusy = true
    root.holdCapture()
    cleanProc.command = [root.cli, "stream-display", "clean", root.cleanWanted ? "on" : "off"]
    cleanStart.restart()
  }

  Timer { id: cleanStart; interval: 150; onTriggered: cleanProc.running = true }

  // Quickshell aborts the whole shell when a display changes size under one
  // of its live captures. Every live picture of STREAM is dropped first, and
  // made again once the change has settled.
  property bool captureHold: false

  function holdCapture() {
    root.captureHold = true
    captureRelease.restart()
  }

  Timer {
    id: captureRelease
    interval: 700
    onTriggered: {
      if (cleanProc.running || cleanStart.running || streamToggleProc.running || streamToggleStart.running) restart()
      else root.captureHold = false
    }
  }

  // Changes made elsewhere (a Hyprland reload resets STREAM's size, STREAM
  // turned on or off): drop the pictures as soon as Hyprland says so.
  Connections {
    target: Hyprland
    function onRawEvent(event) {
      const name = event.name
      if (name === "configreloaded" || name === "monitoraddedv2" || name === "monitorremovedv2"
          || name === "monitoradded" || name === "monitorremoved")
        root.holdCapture()
      // Hyprland applies a rule's title bar setting when a window arrives and
      // keeps it after the window leaves STREAM: giving the rule again makes it
      // look at every window, so one back on the desktop gets its bar back.
      if (root.ownsBarRule && (name === "configreloaded" || name === "monitoraddedv2" || name === "monitoradded"
          || name === "movewindowv2" || name === "changefloatingmode"))
        barsAgain.restart()
      // A new Omarchy theme reloads Hyprland: STREAM follows it unless it has its own.
      if (root.ownsBarRule && name === "configreloaded") { root.reloadThemes(); root.opacityRules = 0; opacityAgain.restart() }
    }
  }

  Timer { id: cleanAgain; interval: 300; onTriggered: root.applyClean() }

  Process {
    id: cleanProc
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var parsed = Model.parseJson(text)
        if (parsed) root.monitorObj = parsed
      }
    }
    stderr: StdioCollector { id: cleanErr; waitForEnd: true }
    onExited: function(code) {
      root.cleanBusy = false
      // With STREAM off there is nothing to clean yet: it applies when STREAM comes on.
      if (code !== 0 && root.streamOnline) root.errorMessage = Model.lastErrorLine(cleanErr.text)
    }
  }

  // ---- STREAM's look: its own background and theme ---------------------------
  //
  // The background is drawn on STREAM only, by the copy of this widget that
  // owns the arranger. The theme is what Patch windows wear while they are on
  // STREAM (Patch reads ~/.config/omarchy-patch/stream-theme.toml); other apps
  // keep the desktop's theme.

  property bool bgOn: false
  property string bgSource: "theme"   // "theme": the STREAM theme's pictures; "path": a file or folder
  property string bgPath: ""
  property int bgSeconds: 180          // 0: one picture stays
  property var bgPictures: []
  property var themeNames: []
  property string desktopTheme: ""
  property string streamTheme: ""      // "" = as the desktop
  readonly property string lookTheme: root.streamTheme !== "" ? root.streamTheme : root.desktopTheme

  function setBackground(on) { root.bgOn = on; root.saveSettings(); picturesAgain.restart() }
  function setBackgroundSource(source, path) {
    root.bgSource = source
    if (path !== undefined) root.bgPath = String(path).slice(0, 1024)
    root.saveSettings()
    picturesAgain.restart()
  }
  function setBackgroundSeconds(s) { root.bgSeconds = s; root.saveSettings() }
  function nextBackground() { if (bgLoader.item) bgLoader.item.next() }
  function previousBackground() { if (bgLoader.item) bgLoader.item.previous() }
  function setStreamTheme(name) {
    root.streamTheme = name
    streamThemeProc.command = ["python3", root.helper, "stream-theme", name]
    streamThemeProc.running = true
    picturesAgain.restart()
  }
  function reloadThemes() { if (!themesProc.running) themesProc.running = true }


  Process {
    id: themesProc
    command: ["python3", root.helper, "themes"]
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        const v = Model.parseJson(text)
        if (!v || !Array.isArray(v.themes)) return
        root.themeNames = v.themes.map(String).slice(0, 200)
        root.desktopTheme = String(v.desktop || "")
        root.streamTheme = String(v.stream || "")
        picturesAgain.restart()
      }
    }
  }

  Process {
    id: streamThemeProc
    stderr: StdioCollector { id: streamThemeErr; waitForEnd: true }
    onExited: function(code) { if (code !== 0) root.errorMessage = Model.lastErrorLine(streamThemeErr.text) }
  }

  Timer {
    id: picturesAgain
    interval: 150
    onTriggered: {
      if (!root.bgOn || !root.ownsBarRule) return
      if (picturesProc.running) { restart(); return }
      picturesProc.command = root.bgSource === "path"
        ? ["python3", root.helper, "pictures", "path", root.bgPath]
        : ["python3", root.helper, "pictures", "theme", root.lookTheme]
      picturesProc.running = true
    }
  }

  Process {
    id: picturesProc
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        const v = Model.parseJson(text)
        root.bgPictures = Array.isArray(v) ? v.map(String) : []
      }
    }
  }

  Loader {
    id: bgLoader
    active: root.ownsBarRule && root.bgOn
    sourceComponent: StreamBackground {
      pictures: root.bgPictures
      seconds: root.bgSeconds
    }
  }

  // Window opacity on STREAM, per window title (set in the arranger, kept in
  // ~/.config/omarchy-stream-preview/opacity.json): one named Hyprland rule per
  // title, for windows on STREAM only. Hyprland applies it whenever such a
  // window is there; a window on the desktop stays opaque.
  property var opacityByTitle: ({})
  property int opacityRules: 0

  FileView {
    id: opacityFile
    path: (Quickshell.env("XDG_CONFIG_HOME") || ((Quickshell.env("HOME") || "") + "/.config")) + "/omarchy-stream-preview/opacity.json"
    printErrors: false
    watchChanges: true
    onFileChanged: reload()
    onLoaded: {
      try {
        const data = JSON.parse(opacityFile.text())
        const saved = data && typeof data.windows === "object" ? data.windows : {}
        const out = {}
        for (const k in saved) out[String(k).slice(0, 160)] = Math.max(20, Math.min(100, Number(saved[k]) || 100))
        root.applyOpacity(out)
      } catch (e) {}
    }
  }

  function applyOpacity(map) {
    root.opacityByTitle = map
    opacityAgain.restart()
  }

  Timer {
    id: opacityAgain
    interval: 80
    onTriggered: {
      if (!root.ownsBarRule) return
      if (opacityProc.running) { restart(); return }
      const titles = Object.keys(root.opacityByTitle).filter(k => root.opacityByTitle[k] < 100).sort().slice(0, 64)
      const lua = []
      titles.forEach(function(title, i) {
        lua.push(Model.opacityRule(i, title, root.opacityByTitle[title] / 100))
      })
      for (let i = titles.length; i < root.opacityRules; i++) lua.push(Model.opacityRuleOff(i))
      root.opacityRules = titles.length
      if (lua.length === 0) return
      opacityProc.command = ["hyprctl", "eval", lua.join("\n")]
      opacityProc.running = true
    }
  }

  Process { id: opacityProc }

  // Every bar has a copy of this widget; only the one that answers the
  // arranger's IPC target keeps the clean screen and shows the arranger.
  Connections {
    target: Hyprland
    enabled: root.cleanWanted && arrangerIpc.enabled
    function onRawEvent(event) {
      const name = event.name
      if (name === "monitoraddedv2" || name === "configreloaded" || name === "movewindowv2"
          || (name === "openwindow" && String(event.data).indexOf(",omarchy.patch,") !== -1))
        cleanAgain.restart()
    }
  }

  // The arranger opens by `omarchy-shell patch.streamer.arranger toggle`
  // (Super+Alt+V) or from the popup, always in the same bar's copy;
  // `... cleanToggle` switches the clean screen.
  property bool arrangerOpen: false
  property bool arrangerLoaded: false

  ShellIpc {
    id: arrangerIpc
    target: "patch.streamer.arranger"
    function toggle(): void { root.arrangerLoaded = true; root.arrangerOpen = !root.arrangerOpen; root.reloadThemes() }
    function open(): void { root.arrangerLoaded = true; root.arrangerOpen = true; root.reloadThemes() }
    function close(): void { root.arrangerOpen = false }
    function barsToggle(): void { root.setFloatingTitleBars(!root.floatingTitleBars) }
    function cleanToggle(): void { root.setClean(!root.cleanWanted) }
    // STREAM's look: `... backgroundToggle`, `backgroundNext`, `backgroundPrevious`,
    // `theme <name>` ("" or "desktop" for the desktop's).
    function backgroundToggle(): void { root.setBackground(!root.bgOn) }
    function backgroundNext(): void { root.nextBackground() }
    function backgroundPrevious(): void { root.previousBackground() }
    function theme(name: string): void { root.setStreamTheme(name === "desktop" ? "" : name) }
  }

  function openArranger() {
    if (root.opened) root.close()
    Quickshell.execDetached(["omarchy-shell", "patch.streamer.arranger", "open"])
  }

  Loader {
    active: root.arrangerLoaded
    sourceComponent: Arranger {
      panel: root
      shown: root.arrangerOpen
      onCloseRequested: root.arrangerOpen = false
    }
  }

  Component.onCompleted: if (root.settingsPath !== "" && !root.settingsLoaded) loadSettingsProc.running = true

  // ---- Bar button ----------------------------------------------------------

  BarIconButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    text: root.iconGlyph
    active: root.isLive || root.bcState === "reconnecting" || root.bcState === "error"
    tooltipText: root.tooltipLabel()
    onPressed: root.toggle()
  }

  // ---- Small building blocks -----------------------------------------------

  component Caption: Text {
    textFormat: Text.PlainText
    color: root.muted
    font.family: root.ff
    font.pixelSize: root.fonts.caption
  }

  component CopyButton: Button {
    id: copyControl
    required property string value
    property string label: strings.t("action.copy")
    text: copied.running ? strings.t("action.copied") : label
    bordered: true
    fontFamily: root.ff
    width: Math.max(implicitWidth, Style.space(76))
    foreground: root.fg
    enabled: value !== "" && !copyProc.running
    onClicked: {
      copyProc.stdinEnabled = true
      copyProc.running = true
    }

    Process {
      id: copyProc
      command: ["wl-copy", "--sensitive", "--type", "text/plain;charset=utf-8"]
      onStarted: {
        write(copyControl.value)
        stdinEnabled = false
      }
      onExited: function(code) {
        if (code === 0) copied.restart()
        else root.errorMessage = strings.t("error.copyValue")
      }
    }

    Timer { id: copied; interval: 1500 }
  }

  // A labelled input with an optional Copy button. Secrets stay masked: they
  // can be pasted, replaced and copied, never shown (a stream can be watching).
  component Field: Column {
    id: field
    required property string label
    required property string value
    property string placeholder: ""
    property bool secret: false
    property bool copyable: true
    signal edited(string value)
    signal finished()
    width: parent ? parent.width : 0
    spacing: Style.space(4)

    Caption { text: field.label }

    Row {
      width: parent.width
      spacing: Style.space(6)

      TextField {
        width: parent.width - (copy.visible ? copy.width + parent.spacing : 0)
        text: field.value
        password: field.secret
        placeholderText: field.placeholder
        enabled: !root.isActive && !root.busy
        foreground: root.fg
        Accessible.name: field.label
        onTextEdited: field.edited(text)
        onEditingFinished: field.finished()
      }

      CopyButton {
        id: copy
        visible: field.copyable
        value: field.value
      }
    }
  }

  // ---- Popup ---------------------------------------------------------------
  //
  // One grid: every section is a bordered card with the same inner padding,
  // so dropdowns, fields, switches and buttons share their left and right
  // edges. Two tabs keep it short: Stream (see it, go live, picture, sound)
  // and Broadcast (where it goes, as in OBS's Settings → Stream).

  readonly property int pad: Style.space(12)
  readonly property color line: Qt.rgba(root.fg.r, root.fg.g, root.fg.b, 0.16)

  onTabChanged: if (root.tab !== "broadcast") { root.saveSettings(); root.saveSecrets() }

  // A titled, bordered card.
  component Card: Column {
    id: card
    property string title: ""
    default property alias content: cardBody.data
    width: parent ? parent.width : 0
    spacing: Style.space(6)

    PanelSectionHeader { visible: card.title !== ""; text: card.title; foreground: root.fg }

    Rectangle {
      width: parent.width
      height: cardBody.implicitHeight + root.pad * 2
      radius: Style.cornerRadius
      color: Qt.rgba(root.fg.r, root.fg.g, root.fg.b, 0.025)
      border.width: 1
      border.color: root.line

      Column {
        id: cardBody
        x: root.pad
        y: root.pad
        width: parent.width - root.pad * 2
        spacing: Style.space(10)
      }
    }
  }

  component Divider: Rectangle {
    width: parent ? parent.width : 0
    height: 1
    color: root.line
  }

  // A setting with a switch, the switch flush with the card's right edge.
  component SwitchRow: Item {
    id: row
    required property string title
    property string detail: ""
    property color detailColor: root.muted
    property bool checked: false
    property bool busy: false
    property bool interactive: true
    signal toggled()
    width: parent ? parent.width : 0
    height: Math.max(rowText.implicitHeight, rowSwitch.implicitHeight)

    Column {
      id: rowText
      anchors.left: parent.left
      anchors.right: rowSwitch.left
      anchors.rightMargin: Style.space(12)
      anchors.verticalCenter: parent.verticalCenter
      spacing: Style.space(2)

      Text {
        width: parent.width
        textFormat: Text.PlainText
        text: row.title
        color: root.fg
        font.family: root.ff
        font.pixelSize: root.fonts.body
      }
      Caption {
        visible: row.detail !== ""
        width: parent.width
        wrapMode: Text.WordWrap
        text: row.detail
        color: row.detailColor
      }
    }

    OnOff {
      id: rowSwitch
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      foreground: root.fg
      background: Commons.Color.popups.background
      checked: row.checked
      busy: row.busy
      interactive: row.interactive
      onToggled: row.toggled()
    }
  }

  // Equal-width choices across the full width (tabs, services).
  component Segmented: Row {
    id: seg
    property var options: []
    property string value: ""
    property bool interactive: true
    signal picked(string value)
    width: parent ? parent.width : 0
    spacing: Style.space(6)

    Repeater {
      model: seg.options
      delegate: Button {
        required property var modelData
        width: (seg.width - seg.spacing * (seg.options.length - 1)) / Math.max(1, seg.options.length)
        text: modelData.label
        selected: modelData.value === seg.value
        bordered: true
        foreground: root.fg
        fontFamily: root.ff
        enabled: seg.interactive
        onClicked: seg.picked(modelData.value)
      }
    }
  }

  KeyboardPanel {
    id: panel
    anchorItem: button
    owner: root
    bar: root.bar
    open: root.opened
    contentWidth: panel.fittedContentWidth(Style.space(420))
    contentHeight: panel.fittedContentHeight(panelColumn.implicitHeight, Style.space(1100))

    Flickable {
      id: panelScroll
      anchors.fill: parent
      contentWidth: width
      contentHeight: panelColumn.implicitHeight
      clip: true
      boundsBehavior: Flickable.StopAtBounds
      flickableDirection: Flickable.VerticalFlick
      interactive: contentHeight > height
      ScrollBar.vertical: ScrollBar { id: panelScrollbar; policy: ScrollBar.AsNeeded }

      Column {
        id: panelColumn
        width: panelScroll.width - (panelScroll.interactive ? panelScrollbar.implicitWidth + Style.space(4) : 0)
        spacing: Style.space(12)

        // -- State: ON AIR / OFF AIR with the time on air ----------------------
        Item {
          width: parent.width
          height: heading.implicitHeight

          Row {
            spacing: Style.space(8)
            anchors.verticalCenter: parent.verticalCenter

            Rectangle {
              width: Style.space(9)
              height: width
              radius: width / 2
              anchors.verticalCenter: parent.verticalCenter
              color: root.isLive || root.bcState === "error" ? Commons.Color.urgent
                : root.isActive ? Commons.Color.accent
                : root.faint
              SequentialAnimation on opacity {
                running: root.isLive && Style.duration(1000) > 0
                loops: Animation.Infinite
                alwaysRunToEnd: true
                NumberAnimation { to: 0.35; duration: Style.duration(900); easing.type: Easing.InOutSine }
                NumberAnimation { to: 1.0; duration: Style.duration(900); easing.type: Easing.InOutSine }
              }
            }

            Text {
              id: heading
              textFormat: Text.PlainText
              text: root.statusHeading()
              font.bold: true
              color: root.isLive || root.bcState === "error" ? Commons.Color.urgent : root.fg
              font.family: root.ff
              font.pixelSize: root.fonts.title
            }
          }

          Text {
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            textFormat: Text.PlainText
            text: root.uptimeText
            color: root.fg
            font.family: root.ff
            font.pixelSize: root.fonts.title
            font.features: { "tnum": 1 }
          }
        }

        // -- Tabs ----------------------------------------------------------------
        Segmented {
          options: [
            { value: "stream", label: strings.t("tab.stream") },
            { value: "broadcast", label: strings.t("tab.broadcast") }
          ]
          value: root.tab
          onPicked: function(v) { root.tab = v }
        }

        // ======================= Stream tab =====================================
        Column {
          visible: root.tab === "stream"
          width: parent.width
          spacing: Style.space(12)

          // -- Preview and level ------------------------------------------------
          Column {
            width: parent.width
            spacing: Style.space(6)

            Rectangle {
              id: previewBox
              visible: root.sendsVideo
              width: parent.width
              height: Math.round(width * 9 / 16)
              radius: Style.cornerRadius
              color: "#0d0d0d"
              border.width: 1
              border.color: root.line
              clip: true
              Accessible.name: strings.t("preview.label")

              StreamView {
                id: previewView
                anchors.fill: parent
                anchors.margins: 1
                screenName: root.previewScreen
                crop: root.previewScreen === "STREAM" ? root.streamCrop : null
                live: root.previewWanted
                paused: root.captureHold
              }

              // Nothing to show: say why, and offer the fix where there is one.
              Column {
                visible: !previewView.hasPicture
                anchors.centerIn: parent
                width: parent.width - Style.space(32)
                spacing: Style.space(8)

                Text {
                  width: parent.width
                  horizontalAlignment: Text.AlignHCenter
                  wrapMode: Text.WordWrap
                  textFormat: Text.PlainText
                  text: root.videoPicture === "none" ? strings.t("preview.audioOnly") : root.previewNoteText()
                  color: "#d8d8d8"
                  font.family: root.ff
                  font.pixelSize: root.fonts.bodySmall
                }

                Button {
                  visible: !previewView.online && root.videoPicture === "output:STREAM"
                  anchors.horizontalCenter: parent.horizontalCenter
                  text: root.streamBusy ? strings.t("streamDisplay.starting") : strings.t("streamDisplay.turnOn")
                  bordered: true
                  foreground: "#f0f0f0"
                  enabled: !root.streamBusy
                  onClicked: root.toggleStreamDisplay()
                }
              }

              // LIVE badge over the picture.
              Rectangle {
                visible: root.isLive
                anchors.left: parent.left
                anchors.top: parent.top
                anchors.margins: Style.space(8)
                radius: Style.space(3)
                color: Commons.Color.urgent
                width: liveText.implicitWidth + Style.space(12)
                height: liveText.implicitHeight + Style.space(4)

                Text {
                  id: liveText
                  anchors.centerIn: parent
                  textFormat: Text.PlainText
                  text: strings.t("preview.live")
                  color: "#ffffff"
                  font.family: root.ff
                  font.pixelSize: root.fonts.caption
                  font.bold: true
                }
              }
            }

            Rectangle {
              width: parent.width
              height: Style.space(6)
              radius: Style.space(3)
              color: root.faint

              Rectangle {
                height: parent.height
                radius: parent.radius
                width: Math.max(0, Math.min(parent.width, parent.width * root.meterLevel))
                color: root.meterLevel > 0.95 ? Commons.Color.urgent : Commons.Color.accent
                Behavior on width { NumberAnimation { duration: Style.duration(90); easing.type: Easing.OutCubic } }
              }
            }

            Item {
              width: parent.width
              height: peak.implicitHeight

              Caption {
                id: peak
                text: strings.t("metrics.peak").arg(root.peakText)
                font.features: { "tnum": 1 }
              }

              Caption {
                anchors.right: parent.right
                visible: root.isActive
                text: strings.tn("metrics.dropouts", root.dropoutsCount).arg(Commons.I18n.formatNumber(root.dropoutsCount))
                  + "  ·  " + strings.t("metrics.sent").arg(root.sentMbText)
                color: root.dropoutsCount > 0 ? Commons.Color.urgent : root.muted
                font.features: { "tnum": 1 }
              }
            }
          }

          // -- Go Live / End stream ---------------------------------------------
          Button {
            width: parent.width
            text: root.busy ? root.actionMessage
              : root.isActive ? strings.t("action.stop")
              : root.destKind === "file" ? strings.t("action.record")
              : strings.t("action.goLive")
            bordered: true
            active: root.isActive
            selected: !root.isActive && root.ready
            fontSize: root.fonts.subtitle
            verticalPadding: Style.space(9)
            enabled: !root.busy
            foreground: root.isActive ? Commons.Color.urgent : root.fg
            onClicked: if (root.isActive) root.stopBroadcast(); else root.startBroadcast()
          }

          Text {
            visible: text !== ""
            width: parent.width
            wrapMode: Text.WordWrap
            textFormat: Text.PlainText
            text: root.statusNoteText !== "" ? root.statusNoteText
              : root.pictureWaiting ? strings.t("metrics.pictureWaiting")
              : (!root.isActive && !root.ready && root.settingsLoaded && root.secretsLoaded) ? root.missingText()
              : ""
            color: root.statusNoteText !== "" && (root.bcState === "error" || root.errorMessage !== "")
              ? Commons.Color.urgent : root.muted
            font.family: root.ff
            font.pixelSize: root.fonts.caption
          }

          // -- Picture ------------------------------------------------------------
          Card {
            visible: root.sendsVideo
            title: strings.t("section.picture")

            Dropdown {
              width: parent.width
              label: strings.t("field.video")
              value: root.videoPicture
              options: root.twitch ? root.videoOptions.filter(o => o.value !== "none") : root.videoOptions
              enabled: !root.isActive
              foreground: root.fg
              fontFamily: root.ff
              onChanged: function(v) {
                root.videoPicture = v
                root.saveSettings()
              }
            }

            Dropdown {
              visible: root.videoPicture !== "none"
              width: parent.width
              label: strings.t("field.preset")
              value: root.videoPreset
              options: root.presetOptions
              enabled: !root.isActive
              foreground: root.fg
              fontFamily: root.ff
              onChanged: function(v) {
                root.videoPreset = v
                root.saveSettings()
              }
            }

            Divider { visible: root.videoPicture === "output:STREAM" }

            // The virtual STREAM display: only when it is the picture.
            SwitchRow {
              visible: root.videoPicture === "output:STREAM"
              title: strings.t("streamDisplay.toggle")
              detail: root.streamOnline
                ? strings.tn("streamDisplay.online", root.streamWindows).arg(Commons.I18n.formatNumber(root.streamWindows))
                : strings.t("streamDisplay.offline")
              detailColor: root.streamOnline ? Commons.Color.accent : root.muted
              checked: root.streamOnline
              busy: root.streamBusy
              interactive: !root.isActive
              onToggled: root.toggleStreamDisplay()
            }

            SwitchRow {
              visible: root.videoPicture === "output:STREAM"
              title: strings.t("clean.toggle")
              detail: strings.t("clean.caption")
              checked: root.cleanWanted
              busy: root.cleanBusy
              onToggled: root.setClean(!root.cleanWanted)
            }

            Button {
              visible: root.videoPicture === "output:STREAM" && root.streamOnline
              width: parent.width
              text: strings.t("streamDisplay.arranger")
              bordered: true
              foreground: root.fg
              fontFamily: root.ff
              onClicked: root.openArranger()
            }
          }

          // -- Sound ---------------------------------------------------------------
          Card {
            title: strings.t("section.sound")

            Dropdown {
              width: parent.width
              label: strings.t("field.audio")
              value: root.audioSource
              options: root.audioOptions
              enabled: !root.isActive
              foreground: root.fg
              fontFamily: root.ff
              onChanged: function(v) {
                root.audioSource = v
                root.audioLabel = Model.labelFor(root.audioOptions, v)
                root.saveSettings()
              }
            }
          }

          // -- Where it goes (set on the Broadcast tab) ----------------------------
          Item {
            width: parent.width
            height: Math.max(destText.implicitHeight, changeButton.implicitHeight)

            Column {
              id: destText
              anchors.left: parent.left
              anchors.right: changeButton.left
              anchors.rightMargin: Style.space(12)
              anchors.verticalCenter: parent.verticalCenter
              spacing: Style.space(2)

              Caption { text: strings.t("summary.to") }
              Text {
                width: parent.width
                elide: Text.ElideMiddle
                textFormat: Text.PlainText
                text: root.twitch ? strings.t("kind.twitch") : root.destTarget !== ""
                  ? strings.t("summary.target").arg(Model.labelFor(root.kindOptions, root.destKind)).arg(Model.displayTarget(root.destKind, root.destTarget))
                  : root.missingText()
                color: root.fg
                font.family: root.ff
                font.pixelSize: root.fonts.body
              }
            }

            Button {
              id: changeButton
              anchors.right: parent.right
              anchors.verticalCenter: parent.verticalCenter
              text: strings.t("action.change")
              bordered: true
              foreground: root.fg
              fontFamily: root.ff
              onClicked: root.tab = "broadcast"
            }
          }
        }

        // ======================= Broadcast tab ==================================
        Column {
          visible: root.tab === "broadcast"
          width: parent.width
          spacing: Style.space(12)

          Card {
            title: strings.t("section.service")

            Segmented {
              options: root.kindOptions
              value: root.destKind
              interactive: !root.isActive && !root.busy
              onPicked: function(v) {
                root.destKind = v
                if (root.twitch && root.videoPicture === "none") root.videoPicture = "output:STREAM"
                root.saveSettings()
              }
            }

            Caption {
              width: parent.width
              wrapMode: Text.WordWrap
              text: root.twitch ? strings.t("hint.twitch")
                : root.destKind === "srt" ? strings.t("hint.srt")
                : root.destKind === "icecast" ? strings.t("hint.icecast")
                : root.destKind === "file" ? strings.t("hint.file")
                : strings.t("hint.rtmp")
            }
          }

          Card {
            title: root.twitch ? strings.t("kind.twitch") : strings.t("section.settings")

            Button {
              visible: root.twitch && !root.isActive
              text: strings.t("action.twitchDashboard")
              bordered: true
              foreground: root.fg
              fontFamily: root.ff
              onClicked: Qt.openUrlExternally("https://dashboard.twitch.tv/settings/stream")
            }

            Field {
              visible: root.twitch
              label: strings.t("field.twitchKey")
              value: root.twitchKey
              secret: true
              copyable: false
              placeholder: strings.t("placeholder.key")
              onEdited: function(v) { root.twitchKey = v; saveSecretsSoon.restart() }
            }

            Field {
              visible: !root.twitch
              label: root.destKind === "file" ? strings.t("field.file") : strings.t("field.server")
              value: root.destTarget
              copyable: root.destKind !== "file"
              placeholder: root.destKind === "srt" ? strings.t("placeholder.srt")
                : root.destKind === "icecast" ? strings.t("placeholder.icecast")
                : root.destKind === "file" ? strings.t("placeholder.file")
                : strings.t("placeholder.rtmp")
              onEdited: function(v) { root.destTarget = v }
              onFinished: root.saveSettings()
            }

            Field {
              visible: root.destKind === "rtmp"
              label: strings.t("field.key")
              value: root.destKey
              secret: true
              placeholder: strings.t("placeholder.key")
              onEdited: function(v) { root.destKey = v; saveSecretsSoon.restart() }
            }

            Field {
              visible: root.destKind === "srt"
              label: strings.t("field.passphrase")
              value: root.srtPassphrase
              secret: true
              copyable: false
              onEdited: function(v) { root.srtPassphrase = v; saveSecretsSoon.restart() }
            }

            Row {
              visible: root.destKind === "icecast"
              width: parent.width
              spacing: Style.space(8)

              Field {
                width: (parent.width - parent.spacing) / 2
                label: strings.t("field.mount")
                value: root.destMount
                copyable: false
                placeholder: "patch"
                onEdited: function(v) { root.destMount = v }
                onFinished: root.saveSettings()
              }
              Field {
                width: (parent.width - parent.spacing) / 2
                label: strings.t("field.user")
                value: root.destUser
                copyable: false
                placeholder: "source"
                onEdited: function(v) { root.destUser = v }
                onFinished: root.saveSettings()
              }
            }

            Field {
              visible: root.destKind === "icecast"
              label: strings.t("field.password")
              value: root.destPassword
              secret: true
              copyable: false
              onEdited: function(v) { root.destPassword = v; saveSecretsSoon.restart() }
            }

            Caption {
              width: parent.width
              wrapMode: Text.WordWrap
              text: root.isActive ? strings.t("broadcast.locked") : strings.t("broadcast.private")
            }
          }
        }
      }
    }
  }
}

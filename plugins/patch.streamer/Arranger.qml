import QtQuick
import QtQuick.Controls
import Quickshell
import Quickshell.Io
import Quickshell.Hyprland
import qs.Ui
import qs.Commons
import qs.Commons as Commons

// The STREAM arranger: the STREAM display drawn live by the compositor, with
// its windows outlined on top. Drag a window to move it, an edge or corner to
// resize it (edges snap; hold Alt to place freely); the window follows live.
// Everything talks to Hyprland over its socket: no screenshots, no helper
// processes, so it opens at once and runs at the display's frame rate.
Item {
  id: arr

  property var panel: null // the Patch Streamer bar widget (STREAM on/off, clean screen)
  property bool shown: false
  signal closeRequested()

  readonly property string windowTitle: "STREAM arranger"
  readonly property string homeDir: Quickshell.env("HOME") || ""
  readonly property string configDir: (Quickshell.env("XDG_CONFIG_HOME") || (arr.homeDir + "/.config")) + "/omarchy-stream-preview"

  readonly property int minW: 160
  readonly property int minH: 100

  readonly property color fg: Commons.Color.foreground
  readonly property color bg: Commons.Color.background
  readonly property color accent: Commons.Color.accent
  readonly property color muted: Qt.rgba(arr.fg.r, arr.fg.g, arr.fg.b, 0.62)
  readonly property color faint: Qt.rgba(arr.fg.r, arr.fg.g, arr.fg.b, 0.12)
  readonly property string ff: Style.font.family

  Commons.Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  // ---- What Hyprland says ---------------------------------------------------

  property var mon: null        // STREAM's monitor object, or null when it is off
  property var streamWins: []   // windows on STREAM, in STREAM coordinates
  property var otherWins: []    // every other window that could be sent there
  property string snapshotKey: ""

  readonly property bool online: arr.mon !== null
  // Clean screen: STREAM is larger by the bars, and only the crop the engine
  // streams (written by `patch-streamer stream-display clean on`) goes out.
  property var cropFile: null
  readonly property var crop: arr.cropFor(arr.mon)
  readonly property bool clean: arr.crop !== null
  readonly property int canvasW: arr.clean ? arr.crop.w : (arr.online ? arr.mon.width : 1920)
  readonly property int canvasH: arr.clean ? arr.crop.h : (arr.online ? arr.mon.height : 1080)
  readonly property int ox: arr.online ? arr.mon.x + (arr.clean ? arr.crop.x : 0) : 0
  readonly property int oy: arr.online ? arr.mon.y + (arr.clean ? arr.crop.y : 0) : 0

  // The crop counts only while STREAM can hold it (a Hyprland reload resets STREAM).
  function cropFor(m) {
    const c = arr.cropFile
    if (!m || !c) return null
    return c.x + c.w <= m.width && c.y + c.h <= m.height ? c : null
  }

  FileView {
    id: cleanFile
    path: (Quickshell.env("XDG_RUNTIME_DIR") || "/tmp") + "/omarchy-patch/stream-clean.json"
    printErrors: false
    onLoaded: {
      try {
        const c = JSON.parse(cleanFile.text())
        const ok = ["x", "y", "w", "h"].every(k => Number.isInteger(c[k]) && c[k] >= 0) && c.w > 0 && c.h > 0
        arr.cropFile = ok ? { x: c.x, y: c.y, w: c.w, h: c.h } : null
      } catch (e) { arr.cropFile = null }
    }
    onLoadFailed: arr.cropFile = null
  }
  readonly property int wsId: arr.online && arr.mon.activeWorkspace ? arr.mon.activeWorkspace.id : -9999

  function validAddress(a) { return /^0x[0-9a-fA-F]{1,16}$/.test(String(a || "")) }

  function snapshot() {
    let m = null
    const mons = Hyprland.monitors.values
    for (let i = 0; i < mons.length; i++) {
      if (mons[i].name === "STREAM") {
        const o = mons[i].lastIpcObject
        if (o && o.width) m = o
      }
    }
    const onStream = []
    const others = []
    const ws = m && m.activeWorkspace ? m.activeWorkspace.id : -9999
    const c = arr.cropFor(m)
    const x0 = m ? m.x + (c ? c.x : 0) : 0
    const y0 = m ? m.y + (c ? c.y : 0) : 0
    const tops = Hyprland.toplevels.values
    for (let i = 0; i < tops.length; i++) {
      const c = tops[i].lastIpcObject
      if (!c || !arr.validAddress(c.address) || c.mapped === false || c.hidden === true) continue
      if (c.title === arr.windowTitle) continue
      if (!c.workspace || c.workspace.id === undefined) continue
      const title = String(c.title || c["class"] || "").slice(0, 160)
      if (c.workspace.id === ws) {
        // Hyprland's lists arrive as sequences, not JS arrays: check by length.
        if (!c.at || !c.size || c.at.length !== 2 || c.size.length !== 2) continue
        onStream.push({
          address: c.address, title: title, app: String(c["class"] || ""),
          x: c.at[0] - x0, y: c.at[1] - y0, w: c.size[0], h: c.size[1],
          floating: c.floating === true
        })
      } else if (c.workspace.id > 0) {
        others.push({
          address: c.address, title: title, app: String(c["class"] || ""),
          ws: String(c.workspace.name || c.workspace.id)
        })
      }
    }
    others.sort((a, b) => a.ws.localeCompare(b.ws, undefined, { numeric: true }) || a.title.localeCompare(b.title))
    const key = JSON.stringify([m, c, onStream, others])
    if (key === arr.snapshotKey) return
    arr.snapshotKey = key
    arr.mon = m
    arr.streamWins = onStream
    arr.otherWins = others
    // A placed window shows where it was put until Hyprland reports it there.
    if (arr.pending) {
      const w = arr.findWin(arr.pending.address)
      if (!w || (Math.abs(w.x - arr.pending.x) < 2 && Math.abs(w.y - arr.pending.y) < 2
          && Math.abs(w.w - arr.pending.w) < 2 && Math.abs(w.h - arr.pending.h) < 2))
        arr.pending = null
    }
    if (arr.selected !== "" && !arr.findWin(arr.selected)) arr.selected = ""
  }

  function refresh() {
    cleanFile.reload()
    arr.snapshot()
    Hyprland.refreshToplevels()
    Hyprland.refreshMonitors()
  }

  Timer {
    interval: arr.drag ? 120 : 250
    running: arr.shown
    repeat: true
    triggeredOnStart: true
    onTriggered: arr.refresh()
  }

  // ---- Selection, dragging, placing -----------------------------------------

  property string selected: ""
  property var drag: null      // { address, mode, px, py, start: {x,y,w,h} }
  property var live: null      // the rectangle being dragged
  property var pending: null   // last placed rectangle, until Hyprland agrees
  property var guides: []      // snap lines: { v: bool, at: number }
  property bool liveDirty: false
  property string gridMode: "off"
  property string hint: ""

  readonly property var selectedWin: arr.findWin(arr.selected)

  function findWin(address) {
    for (let i = 0; i < arr.streamWins.length; i++)
      if (arr.streamWins[i].address === address) return arr.streamWins[i]
    return null
  }

  function rectOf(w) {
    if (arr.live && arr.live.address === w.address) return arr.live
    if (arr.pending && arr.pending.address === w.address) return arr.pending
    return w
  }

  function place(address, r) {
    if (!arr.validAddress(address)) return
    const win = "\"address:" + address + "\""
    const w = Math.max(arr.minW, Math.round(r.w))
    const h = Math.max(arr.minH, Math.round(r.h))
    Hyprland.dispatch("hl.dsp.window.float({ window = " + win + ", action = \"on\" })")
    Hyprland.dispatch("hl.dsp.window.resize({ window = " + win + ", x = " + w + ", y = " + h + ", relative = false })")
    Hyprland.dispatch("hl.dsp.window.move({ window = " + win + ", x = " + Math.round(arr.ox + r.x) + ", y = " + Math.round(arr.oy + r.y) + ", relative = false })")
  }

  function placeSelected(r) {
    const w = arr.selectedWin
    if (!w) return
    const rect = { address: w.address, x: Math.round(r.x), y: Math.round(r.y), w: Math.max(arr.minW, Math.round(r.w)), h: Math.max(arr.minH, Math.round(r.h)) }
    arr.pending = rect
    arr.place(w.address, rect)
    pendingExpiry.restart()
  }

  Timer { id: pendingExpiry; interval: 1500; onTriggered: arr.pending = null }

  // While dragging, the window follows about 30 times a second.
  Timer {
    interval: 33
    running: arr.drag !== null
    repeat: true
    onTriggered: {
      if (!arr.liveDirty || !arr.live) return
      arr.liveDirty = false
      arr.place(arr.live.address, arr.live)
    }
  }

  function preset(kind) {
    const w = arr.selectedWin
    if (!w) return
    const W = arr.canvasW, H = arr.canvasH
    const r = rectOf(w)
    if (kind === "fill") arr.placeSelected({ x: 0, y: 0, w: W, h: H })
    else if (kind === "center") {
      const cw = Math.min(W, r.w), ch = Math.min(H, r.h)
      arr.placeSelected({ x: Math.round((W - cw) / 2), y: Math.round((H - ch) / 2), w: cw, h: ch })
    }
    else if (kind === "left") arr.placeSelected({ x: 0, y: 0, w: Math.floor(W / 2), h: H })
    else if (kind === "right") arr.placeSelected({ x: Math.floor(W / 2), y: 0, w: W - Math.floor(W / 2), h: H })
    else if (kind === "top") arr.placeSelected({ x: 0, y: 0, w: W, h: Math.floor(H / 2) })
    else if (kind === "bottom") arr.placeSelected({ x: 0, y: Math.floor(H / 2), w: W, h: H - Math.floor(H / 2) })
  }

  function nudge(dx, dy, resize) {
    const w = arr.selectedWin
    if (!w) return
    const r = rectOf(w)
    if (resize) arr.placeSelected({ x: r.x, y: r.y, w: r.w + dx, h: r.h + dy })
    else arr.placeSelected({ x: r.x + dx, y: r.y + dy, w: r.w, h: r.h })
  }

  function sendToStream(address) {
    if (!arr.validAddress(address) || !arr.online) return
    Hyprland.dispatch("hl.dsp.window.move({ window = \"address:" + address + "\", workspace = \"" + arr.wsId + "\", follow = false })")
    arr.selected = address
    arr.hint = strings.t("arranger.hint.sent")
    soon.restart()
  }

  function backToDesktop(address) {
    if (!arr.validAddress(address)) return
    let ws = 1
    const mons = Hyprland.monitors.values
    for (let i = 0; i < mons.length; i++) {
      const o = mons[i].lastIpcObject
      if (o && o.focused && o.name !== "STREAM" && o.activeWorkspace) ws = o.activeWorkspace.id
    }
    Hyprland.dispatch("hl.dsp.window.move({ window = \"address:" + address + "\", workspace = \"" + ws + "\", follow = false })")
    if (arr.selected === address) arr.selected = ""
    arr.hint = strings.t("arranger.hint.returned")
    soon.restart()
  }

  Timer { id: soon; interval: 120; onTriggered: arr.refresh() }

  // ---- Snapping -------------------------------------------------------------

  function snapTargets(exclude) {
    const W = arr.canvasW, H = arr.canvasH
    const xs = [0, W / 2, W], ys = [0, H / 2, H]
    if (arr.gridMode === "thirds") { xs.push(W / 3, 2 * W / 3); ys.push(H / 3, 2 * H / 3) }
    else if (arr.gridMode === "64") {
      for (let x = 64; x < W; x += 64) xs.push(x)
      for (let y = 64; y < H; y += 64) ys.push(y)
    }
    for (let i = 0; i < arr.streamWins.length; i++) {
      const w = arr.streamWins[i]
      if (w.address === exclude) continue
      xs.push(w.x, w.x + w.w, w.x + w.w / 2)
      ys.push(w.y, w.y + w.h, w.y + w.h / 2)
    }
    return { xs: xs, ys: ys }
  }

  function nearest(value, targets, limit) {
    let best = null, dist = limit + 1
    for (let i = 0; i < targets.length; i++) {
      const d = Math.abs(value - targets[i])
      if (d < dist) { dist = d; best = targets[i] }
    }
    return best
  }

  function snapRect(r, mode, exclude, limit) {
    const t = arr.snapTargets(exclude)
    const lines = []
    if (mode === "move") {
      let bx = null, gx = null
      for (const a of [r.x, r.x + r.w, r.x + r.w / 2]) {
        const s = arr.nearest(a, t.xs, limit)
        if (s !== null && (bx === null || Math.abs(s - a) < Math.abs(bx))) { bx = s - a; gx = s }
      }
      if (bx !== null) { r.x = Math.round(r.x + bx); lines.push({ v: true, at: gx }) }
      let by = null, gy = null
      for (const a of [r.y, r.y + r.h, r.y + r.h / 2]) {
        const s = arr.nearest(a, t.ys, limit)
        if (s !== null && (by === null || Math.abs(s - a) < Math.abs(by))) { by = s - a; gy = s }
      }
      if (by !== null) { r.y = Math.round(r.y + by); lines.push({ v: false, at: gy }) }
    } else {
      if (mode.indexOf("w") !== -1) {
        const s = arr.nearest(r.x, t.xs, limit)
        if (s !== null && r.x + r.w - s >= arr.minW) { r.w = r.x + r.w - s; r.x = s; lines.push({ v: true, at: s }) }
      }
      if (mode.indexOf("e") !== -1) {
        const s = arr.nearest(r.x + r.w, t.xs, limit)
        if (s !== null && s - r.x >= arr.minW) { r.w = s - r.x; lines.push({ v: true, at: s }) }
      }
      if (mode.indexOf("n") !== -1) {
        const s = arr.nearest(r.y, t.ys, limit)
        if (s !== null && r.y + r.h - s >= arr.minH) { r.h = r.y + r.h - s; r.y = s; lines.push({ v: false, at: s }) }
      }
      if (mode.indexOf("s") !== -1) {
        const s = arr.nearest(r.y + r.h, t.ys, limit)
        if (s !== null && s - r.y >= arr.minH) { r.h = s - r.y; lines.push({ v: false, at: s }) }
      }
    }
    arr.guides = lines
    return r
  }

  // ---- Opacity (kept per window title, as before; applied on STREAM only) ---

  property var opacityByTitle: ({})

  FileView {
    id: opacityFile
    path: arr.configDir + "/opacity.json"
    printErrors: false
    onLoaded: {
      try {
        const data = JSON.parse(opacityFile.text())
        const saved = data && typeof data.windows === "object" ? data.windows : {}
        const out = {}
        for (const k in saved) out[String(k).slice(0, 160)] = Math.max(20, Math.min(100, Number(saved[k]) || 100))
        arr.opacityByTitle = out
      } catch (e) { arr.opacityByTitle = {} }
    }
  }

  readonly property int selectedOpacity: arr.selectedWin && arr.opacityByTitle[arr.selectedWin.title] !== undefined
    ? arr.opacityByTitle[arr.selectedWin.title] : 100

  function setOpacity(percent) {
    const w = arr.selectedWin
    if (!w) return
    const p = Math.max(20, Math.min(100, Math.round(percent)))
    const next = {}
    for (const k in arr.opacityByTitle) next[k] = arr.opacityByTitle[k]
    next[w.title] = p
    arr.opacityByTitle = next
    // The bar widget turns this into a rule for windows of that title on
    // STREAM: it holds whenever such a window is on STREAM (sent back, opened
    // by a layout), and the window is opaque on the desktop.
    if (arr.panel) arr.panel.applyOpacity(next)
    opacitySave.restart()
  }

  Timer {
    id: opacitySave
    interval: 400
    onTriggered: saveConfig.exec({
      command: ["python3", "-c", "import os, pathlib; p = pathlib.Path(os.environ['P']); p.parent.mkdir(parents=True, exist_ok=True); t = p.with_name(p.name + '.tmp'); t.write_text(os.environ['J']); os.replace(t, p)"],
      environment: { P: arr.configDir + "/opacity.json", J: JSON.stringify({ windows: arr.opacityByTitle }, null, 2) + "\n" }
    })
  }

  Process { id: saveConfig }

  // ---- STREAM's look ---------------------------------------------------------
  // Its theme and background live in the bar widget (arr.panel), which draws
  // the background and tells Patch the theme; these are the controls.

  function themeLabel(name) {
    return String(name).split(/[-_]/).filter(w => w !== "").map(w => w.charAt(0).toUpperCase() + w.slice(1)).join(" ")
  }

  readonly property var themeOptions: {
    const p = arr.panel
    if (!p) return []
    const same = p.desktopTheme !== "" ? strings.t("look.theme.desktopNamed").replace("{theme}", arr.themeLabel(p.desktopTheme))
                                       : strings.t("look.theme.desktop")
    return [{ value: "", label: same }].concat(p.themeNames.map(n => ({ value: n, label: arr.themeLabel(n) })))
  }

  readonly property var secondsOptions: [
    { value: "0", label: strings.t("look.bg.still") },
    { value: "60", label: strings.t("look.bg.every1") },
    { value: "180", label: strings.t("look.bg.every3") },
    { value: "600", label: strings.t("look.bg.every10") },
    { value: "1800", label: strings.t("look.bg.every30") }
  ]

  // ---- The window ------------------------------------------------------------

  onShownChanged: {
    if (arr.shown) {
      opacityFile.reload()
      arr.hint = ""
      win.visible = true
      Qt.callLater(() => keys.forceActiveFocus())
    } else {
      win.visible = false
      arr.drag = null
      arr.live = null
      arr.guides = []
    }
  }

  component Caption: Text {
    textFormat: Text.PlainText
    color: arr.muted
    font.family: arr.ff
    font.pixelSize: Style.font.caption
    wrapMode: Text.WordWrap
  }

  component SideButton: Button {
    bordered: true
    foreground: arr.fg
    fontSize: Style.font.bodySmall
  }

  // One window in the side lists, the same shape in both: its title (cut
  // short with an ellipsis), the app underneath, and a short note on the
  // right (where it sits, or which workspace it would come from).
  component WindowRow: Rectangle {
    id: wr
    property string title: ""
    property string app: ""
    property string note: ""
    property bool selected: false
    signal clicked()
    width: parent ? parent.width : 0
    height: Math.max(Style.spacing.controlHeight, wrText.implicitHeight + Style.space(12))
    radius: Style.cornerRadius
    color: wr.selected ? Qt.rgba(arr.fg.r, arr.fg.g, arr.fg.b, 0.14)
      : wrMouse.containsMouse ? Qt.rgba(arr.fg.r, arr.fg.g, arr.fg.b, 0.07) : "transparent"
    border.width: 1
    border.color: Qt.rgba(arr.fg.r, arr.fg.g, arr.fg.b, wr.selected ? 0.55 : 0.18)

    Column {
      id: wrText
      anchors.left: parent.left
      anchors.right: wrNote.left
      anchors.leftMargin: Style.space(10)
      anchors.rightMargin: Style.space(10)
      anchors.verticalCenter: parent.verticalCenter
      spacing: Style.space(1)
      Text {
        width: parent.width
        textFormat: Text.PlainText
        elide: Text.ElideRight
        text: wr.title
        color: arr.fg
        font.family: arr.ff
        font.pixelSize: Style.font.bodySmall
      }
      Text {
        width: parent.width
        visible: wr.app !== "" && wr.app !== wr.title
        textFormat: Text.PlainText
        elide: Text.ElideRight
        text: wr.app
        color: arr.muted
        font.family: arr.ff
        font.pixelSize: Style.font.caption
      }
    }
    Text {
      id: wrNote
      anchors.right: parent.right
      anchors.rightMargin: Style.space(10)
      anchors.verticalCenter: parent.verticalCenter
      textFormat: Text.PlainText
      text: wr.note
      color: arr.muted
      font.family: arr.ff
      font.pixelSize: Style.font.caption
    }
    MouseArea {
      id: wrMouse
      anchors.fill: parent
      hoverEnabled: true
      cursorShape: Qt.PointingHandCursor
      onClicked: wr.clicked()
    }
  }

  FloatingWindow {
    id: win
    title: arr.windowTitle
    color: arr.bg
    visible: false
    implicitWidth: 1240
    implicitHeight: 760
    minimumSize: Qt.size(900, 560)

    onVisibleChanged: if (!visible && arr.shown) arr.closeRequested()

    FocusScope {
      id: keys
      anchors.fill: parent
      focus: true

      Keys.onPressed: function(event) {
        if (event.key === Qt.Key_Escape) { arr.closeRequested(); event.accepted = true; return }
        const step = (event.modifiers & Qt.ShiftModifier) ? 1 : 8
        const resize = (event.modifiers & Qt.ControlModifier) !== 0
        let dx = 0, dy = 0
        if (event.key === Qt.Key_Left) dx = -step
        else if (event.key === Qt.Key_Right) dx = step
        else if (event.key === Qt.Key_Up) dy = -step
        else if (event.key === Qt.Key_Down) dy = step
        else return
        arr.nudge(dx, dy, resize)
        event.accepted = true
      }

      // -- Canvas ------------------------------------------------------------
      Item {
        id: canvasArea
        anchors.left: parent.left
        anchors.top: parent.top
        anchors.bottom: parent.bottom
        anchors.right: side.left
        anchors.margins: Style.space(16)

        Row {
          id: toolbar
          anchors.left: parent.left
          anchors.right: parent.right
          anchors.top: parent.top
          spacing: Style.space(12)

          Text {
            anchors.verticalCenter: parent.verticalCenter
            textFormat: Text.PlainText
            text: "STREAM"
            color: arr.fg
            font.family: arr.ff
            font.pixelSize: Style.font.body
            font.bold: true
          }

          Text {
            anchors.verticalCenter: parent.verticalCenter
            textFormat: Text.PlainText
            text: !arr.online ? strings.t("arranger.off")
              : arr.clean ? strings.t("arranger.cleanOn")
              : strings.t("arranger.withBar")
            color: arr.muted
            font.family: arr.ff
            font.pixelSize: Style.font.bodySmall
          }

          Item { width: 1; height: 1 }

          Text {
            anchors.verticalCenter: parent.verticalCenter
            textFormat: Text.PlainText
            text: strings.t("arranger.grid")
            color: arr.muted
            font.family: arr.ff
            font.pixelSize: Style.font.bodySmall
          }

          ButtonGroup {
            anchors.verticalCenter: parent.verticalCenter
            options: [
              { value: "off", label: strings.t("arranger.grid.off") },
              { value: "thirds", label: strings.t("arranger.grid.thirds") },
              { value: "64", label: strings.t("arranger.grid.64") }
            ]
            value: arr.gridMode
            foreground: arr.fg
            background: arr.bg
            fontSize: Style.font.bodySmall
            focusable: false
            onChanged: function(v) { arr.gridMode = v }
          }
        }

        Rectangle {
          id: stage
          anchors.left: parent.left
          anchors.right: parent.right
          anchors.top: toolbar.bottom
          anchors.bottom: hintText.top
          anchors.topMargin: Style.space(12)
          anchors.bottomMargin: Style.space(8)
          color: "#0b0b0b"
          radius: Style.cornerRadius

          StreamView {
            id: view
            anchors.fill: parent
            screenName: "STREAM"
            crop: arr.crop
            live: arr.shown
            paused: arr.panel !== null && arr.panel.captureHold
          }

          // Grid lines.
          Repeater {
            model: arr.gridMode === "thirds" ? 4 : 0
            delegate: Rectangle {
              required property int index
              readonly property bool vertical: index < 2
              readonly property real at: (index % 2 + 1) / 3
              x: vertical ? view.picX + view.picW * at : view.picX
              y: vertical ? view.picY : view.picY + view.picH * at
              width: vertical ? 1 : view.picW
              height: vertical ? view.picH : 1
              color: Qt.rgba(1, 1, 1, 0.22)
            }
          }
          Canvas {
            visible: arr.gridMode === "64"
            x: view.picX; y: view.picY; width: view.picW; height: view.picH
            onVisibleChanged: requestPaint()
            onWidthChanged: requestPaint()
            onHeightChanged: requestPaint()
            onPaint: {
              const ctx = getContext("2d")
              ctx.clearRect(0, 0, width, height)
              ctx.strokeStyle = "rgba(255,255,255,0.12)"
              ctx.lineWidth = 1
              ctx.beginPath()
              const s = view.zoom
              for (let x = 64; x < arr.canvasW; x += 64) { ctx.moveTo(Math.round(x * s) + 0.5, 0); ctx.lineTo(Math.round(x * s) + 0.5, height) }
              for (let y = 64; y < arr.canvasH; y += 64) { ctx.moveTo(0, Math.round(y * s) + 0.5); ctx.lineTo(width, Math.round(y * s) + 0.5) }
              ctx.stroke()
            }
          }

          // Window outlines.
          Repeater {
            model: arr.streamWins.length
            delegate: Rectangle {
              required property int index
              readonly property var w: arr.streamWins[index] || null
              readonly property var r: w ? arr.rectOf(w) : null
              readonly property bool isSelected: w !== null && w.address === arr.selected
              visible: r !== null
              x: r ? view.picX + r.x * view.zoom : 0
              y: r ? view.picY + r.y * view.zoom : 0
              width: r ? r.w * view.zoom : 0
              height: r ? r.h * view.zoom : 0
              color: isSelected ? Qt.rgba(arr.accent.r, arr.accent.g, arr.accent.b, 0.10) : "transparent"
              border.width: isSelected ? 2 : 1
              border.color: isSelected ? arr.accent : Qt.rgba(1, 1, 1, 0.55)

              Rectangle {
                visible: parent.width > 60 && parent.height > 24
                x: 4; y: 4
                width: Math.min(parent.width - 8, label.implicitWidth + 10)
                height: label.implicitHeight + 4
                radius: 3
                color: parent.isSelected ? arr.accent : Qt.rgba(0, 0, 0, 0.66)
                Text {
                  id: label
                  anchors.centerIn: parent
                  width: Math.min(implicitWidth, parent.parent.width - 18)
                  elide: Text.ElideRight
                  textFormat: Text.PlainText
                  text: parent.parent.w ? parent.parent.w.title : ""
                  color: "#ffffff"
                  font.family: arr.ff
                  font.pixelSize: Style.font.caption
                }
              }

              // Size readout while dragging.
              Rectangle {
                visible: arr.live !== null && parent.isSelected
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                anchors.margins: 4
                width: sizeText.implicitWidth + 10
                height: sizeText.implicitHeight + 4
                radius: 3
                color: Qt.rgba(0, 0, 0, 0.72)
                Text {
                  id: sizeText
                  anchors.centerIn: parent
                  textFormat: Text.PlainText
                  text: parent.parent.r ? (Math.round(parent.parent.r.x) + ", " + Math.round(parent.parent.r.y) + " · " + Math.round(parent.parent.r.w) + "×" + Math.round(parent.parent.r.h)) : ""
                  color: "#ffffff"
                  font.family: arr.ff
                  font.pixelSize: Style.font.caption
                }
              }
            }
          }

          // Snap guides.
          Repeater {
            model: arr.guides.length
            delegate: Rectangle {
              required property int index
              readonly property var g: arr.guides[index] || ({ v: true, at: 0 })
              x: g.v ? view.picX + g.at * view.zoom : view.picX
              y: g.v ? view.picY : view.picY + g.at * view.zoom
              width: g.v ? 1 : view.picW
              height: g.v ? view.picH : 1
              color: arr.accent
            }
          }

          MouseArea {
            id: mouse
            x: view.picX; y: view.picY; width: view.picW; height: view.picH
            enabled: arr.online
            hoverEnabled: true
            acceptedButtons: Qt.LeftButton

            readonly property real edge: 8
            readonly property real corner: 14

            function hit(px, py) {
              const order = []
              const sel = arr.findWin(arr.selected)
              if (sel) order.push(sel)
              for (let i = arr.streamWins.length - 1; i >= 0; i--)
                if (arr.streamWins[i] !== sel) order.push(arr.streamWins[i])
              const s = view.zoom
              for (const w of order) {
                const r = arr.rectOf(w)
                const x0 = r.x * s, y0 = r.y * s, x1 = (r.x + r.w) * s, y1 = (r.y + r.h) * s
                if (px < x0 - edge || px > x1 + edge || py < y0 - edge || py > y1 + edge) continue
                const near = (a, b, d) => Math.abs(a - b) <= d
                let m = ""
                if (near(py, y0, corner) && near(px, x0, corner)) m = "nw"
                else if (near(py, y0, corner) && near(px, x1, corner)) m = "ne"
                else if (near(py, y1, corner) && near(px, x0, corner)) m = "sw"
                else if (near(py, y1, corner) && near(px, x1, corner)) m = "se"
                else if (near(py, y0, edge)) m = "n"
                else if (near(py, y1, edge)) m = "s"
                else if (near(px, x0, edge)) m = "w"
                else if (near(px, x1, edge)) m = "e"
                else if (px >= x0 && px <= x1 && py >= y0 && py <= y1) m = "move"
                if (m !== "") return { address: w.address, mode: m }
              }
              return null
            }

            function shapeFor(mode) {
              if (mode === "move") return Qt.SizeAllCursor
              if (mode === "n" || mode === "s") return Qt.SizeVerCursor
              if (mode === "e" || mode === "w") return Qt.SizeHorCursor
              if (mode === "ne" || mode === "sw") return Qt.SizeBDiagCursor
              if (mode === "nw" || mode === "se") return Qt.SizeFDiagCursor
              return Qt.ArrowCursor
            }

            onPositionChanged: function(m) {
              if (!arr.drag) {
                const h = hit(m.x, m.y)
                cursorShape = shapeFor(h ? h.mode : "")
                return
              }
              const d = arr.drag, s = view.zoom
              const dx = (m.x - d.px) / s, dy = (m.y - d.py) / s
              const r = { address: d.address, x: d.start.x, y: d.start.y, w: d.start.w, h: d.start.h }
              if (d.mode === "move") { r.x += dx; r.y += dy }
              else {
                if (d.mode.indexOf("e") !== -1) r.w = Math.max(arr.minW, d.start.w + dx)
                if (d.mode.indexOf("s") !== -1) r.h = Math.max(arr.minH, d.start.h + dy)
                if (d.mode.indexOf("w") !== -1) { const nw = Math.max(arr.minW, d.start.w - dx); r.x = d.start.x + d.start.w - nw; r.w = nw }
                if (d.mode.indexOf("n") !== -1) { const nh = Math.max(arr.minH, d.start.h - dy); r.y = d.start.y + d.start.h - nh; r.h = nh }
              }
              if (!(m.modifiers & Qt.AltModifier)) arr.snapRect(r, d.mode, d.address, 9 / s)
              else arr.guides = []
              r.x = Math.round(r.x); r.y = Math.round(r.y); r.w = Math.round(r.w); r.h = Math.round(r.h)
              arr.live = r
              arr.liveDirty = true
            }

            onPressed: function(m) {
              keys.forceActiveFocus()
              const h = hit(m.x, m.y)
              if (!h) { arr.selected = ""; return }
              arr.selected = h.address
              const w = arr.findWin(h.address)
              const r = arr.rectOf(w)
              arr.drag = { address: h.address, mode: h.mode, px: m.x, py: m.y, start: { x: r.x, y: r.y, w: r.w, h: r.h } }
              cursorShape = shapeFor(h.mode)
            }

            onReleased: {
              if (!arr.drag) return
              const r = arr.live
              arr.drag = null
              arr.guides = []
              if (r) {
                arr.pending = r
                arr.place(r.address, r)
                pendingExpiry.restart()
              }
              arr.live = null
              arr.liveDirty = false
            }

            onDoubleClicked: function(m) {
              const h = hit(m.x, m.y)
              if (h && h.mode === "move") { arr.selected = h.address; arr.preset("fill") }
            }
          }

          // STREAM off: say so, and offer to turn it on.
          Column {
            visible: !arr.online
            anchors.centerIn: parent
            spacing: Style.space(10)
            Text {
              anchors.horizontalCenter: parent.horizontalCenter
              textFormat: Text.PlainText
              text: strings.t("preview.streamOff")
              color: "#d8d8d8"
              font.family: arr.ff
              font.pixelSize: Style.font.body
            }
            Button {
              anchors.horizontalCenter: parent.horizontalCenter
              text: arr.panel && arr.panel.streamBusy ? strings.t("streamDisplay.starting") : strings.t("streamDisplay.turnOn")
              bordered: true
              foreground: "#f0f0f0"
              enabled: arr.panel !== null && !arr.panel.streamBusy
              onClicked: arr.panel.toggleStreamDisplay()
            }
          }
        }

        Caption {
          id: hintText
          anchors.left: parent.left
          anchors.right: parent.right
          anchors.bottom: parent.bottom
          text: arr.hint !== "" ? arr.hint : strings.t("arranger.hint.keys")
        }
      }

      // -- Side panel ----------------------------------------------------------
      Rectangle {
        id: side
        anchors.top: parent.top
        anchors.bottom: parent.bottom
        anchors.right: parent.right
        width: Style.space(320)
        color: Qt.rgba(arr.fg.r, arr.fg.g, arr.fg.b, 0.035)

        Flickable {
          id: sideScroll
          anchors.fill: parent
          anchors.margins: Style.space(16)
          contentWidth: width
          contentHeight: sideColumn.implicitHeight
          clip: true
          boundsBehavior: Flickable.StopAtBounds
          ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }

          Column {
            id: sideColumn
            width: sideScroll.width
            spacing: Style.space(10)

            // STREAM display and clean screen.
            PanelSectionHeader { text: strings.t("arranger.section.display"); foreground: arr.fg }

            Item {
              width: parent.width
              height: Math.max(streamLabel.implicitHeight, streamToggle.implicitHeight)
              Column {
                id: streamLabel
                anchors.left: parent.left
                anchors.right: streamToggle.left
                anchors.rightMargin: Style.space(8)
                anchors.verticalCenter: parent.verticalCenter
                Text {
                  textFormat: Text.PlainText
                  text: strings.t("streamDisplay.toggle")
                  color: arr.fg
                  font.family: arr.ff
                  font.pixelSize: Style.font.body
                }
              }
              OnOff {
                foreground: arr.fg
                background: arr.bg
                id: streamToggle
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                checked: arr.online
                busy: arr.panel !== null && arr.panel.streamBusy
                interactive: arr.panel !== null && !arr.panel.isActive
                onToggled: arr.panel.toggleStreamDisplay()
              }
            }

            Item {
              width: parent.width
              height: Math.max(cleanLabel.implicitHeight, cleanToggle.implicitHeight)
              Column {
                id: cleanLabel
                anchors.left: parent.left
                anchors.right: cleanToggle.left
                anchors.rightMargin: Style.space(8)
                anchors.verticalCenter: parent.verticalCenter
                spacing: Style.space(2)
                Text {
                  textFormat: Text.PlainText
                  text: strings.t("clean.toggle")
                  color: arr.fg
                  font.family: arr.ff
                  font.pixelSize: Style.font.body
                }
                Caption { width: parent.width; text: strings.t("clean.caption") }
              }
              OnOff {
                foreground: arr.fg
                background: arr.bg
                id: cleanToggle
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                checked: arr.panel !== null && arr.panel.cleanWanted
                busy: arr.panel !== null && arr.panel.cleanBusy
                interactive: arr.online
                onToggled: { arr.panel.setClean(!arr.panel.cleanWanted); soon.restart() }
              }
            }

            Item {
              width: parent.width
              height: Math.max(barsLabel.implicitHeight, barsToggle.implicitHeight)
              Column {
                id: barsLabel
                anchors.left: parent.left
                anchors.right: barsToggle.left
                anchors.rightMargin: Style.space(8)
                anchors.verticalCenter: parent.verticalCenter
                spacing: Style.space(2)
                Text {
                  textFormat: Text.PlainText
                  text: strings.t("bars.toggle")
                  color: arr.fg
                  font.family: arr.ff
                  font.pixelSize: Style.font.body
                }
                Caption { width: parent.width; text: strings.t("bars.caption") }
              }
              OnOff {
                foreground: arr.fg
                background: arr.bg
                id: barsToggle
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                checked: arr.panel !== null && arr.panel.floatingTitleBars
                interactive: arr.panel !== null && arr.panel.settingsLoaded
                onToggled: arr.panel.setFloatingTitleBars(!arr.panel.floatingTitleBars)
              }
            }

            // The selected window.
            PanelSectionHeader { text: strings.t("arranger.section.window"); foreground: arr.fg }

            Caption {
              width: parent.width
              visible: arr.selectedWin === null
              text: strings.t("arranger.pick")
            }

            Column {
              visible: arr.selectedWin !== null
              width: parent.width
              spacing: Style.space(8)

              Text {
                width: parent.width
                elide: Text.ElideRight
                textFormat: Text.PlainText
                text: arr.selectedWin ? arr.selectedWin.title : ""
                color: arr.fg
                font.family: arr.ff
                font.pixelSize: Style.font.body
                font.bold: true
              }

              Grid {
                columns: 2
                columnSpacing: Style.space(12)
                rowSpacing: Style.space(6)
                Repeater {
                  model: [
                    { key: "x", label: "X", max: 7680 },
                    { key: "y", label: "Y", max: 4320 },
                    { key: "w", label: strings.t("arranger.width"), max: 7680 },
                    { key: "h", label: strings.t("arranger.height"), max: 4320 }
                  ]
                  delegate: NumberField {
                    required property var modelData
                    label: modelData.label
                    from: modelData.key === "w" ? arr.minW : modelData.key === "h" ? arr.minH : -modelData.max
                    to: modelData.max
                    value: arr.selectedWin ? Math.round(arr.rectOf(arr.selectedWin)[modelData.key]) : 0
                    foreground: arr.fg
                    fontSize: Style.font.bodySmall
                    onModified: function(v) {
                      if (!arr.selectedWin) return
                      const r = arr.rectOf(arr.selectedWin)
                      const n = { x: r.x, y: r.y, w: r.w, h: r.h }
                      n[modelData.key] = v
                      arr.placeSelected(n)
                    }
                  }
                }
              }

              Grid {
                width: parent.width
                columns: 3
                spacing: Style.space(6)
                Repeater {
                  model: [
                    { kind: "fill", label: strings.t("arranger.preset.fill") },
                    { kind: "center", label: strings.t("arranger.preset.center") },
                    { kind: "left", label: strings.t("arranger.preset.left") },
                    { kind: "right", label: strings.t("arranger.preset.right") },
                    { kind: "top", label: strings.t("arranger.preset.top") },
                    { kind: "bottom", label: strings.t("arranger.preset.bottom") }
                  ]
                  delegate: SideButton {
                    required property var modelData
                    width: (sideColumn.width - Style.space(12)) / 3
                    text: modelData.label
                    onClicked: arr.preset(modelData.kind)
                  }
                }
              }

              Item {
                width: parent.width
                height: Math.max(opacityLabel.implicitHeight, opacitySlider.implicitHeight)
                Text {
                  id: opacityLabel
                  anchors.left: parent.left
                  anchors.verticalCenter: parent.verticalCenter
                  textFormat: Text.PlainText
                  text: strings.t("arranger.opacity")
                  color: arr.fg
                  font.family: arr.ff
                  font.pixelSize: Style.font.bodySmall
                }
                PanelSlider {
                  id: opacitySlider
                  anchors.left: opacityLabel.right
                  anchors.leftMargin: Style.space(10)
                  anchors.right: opacityValue.left
                  anchors.rightMargin: Style.space(10)
                  anchors.verticalCenter: parent.verticalCenter
                  minimum: 20
                  maximum: 100
                  step: 5
                  integer: true
                  value: arr.selectedOpacity
                  onMoved: function(v) { arr.setOpacity(v) }
                }
                Text {
                  id: opacityValue
                  anchors.right: parent.right
                  anchors.verticalCenter: parent.verticalCenter
                  width: Style.space(40)
                  horizontalAlignment: Text.AlignRight
                  textFormat: Text.PlainText
                  text: Math.round(opacitySlider.liveValue) + "%"
                  color: arr.muted
                  font.family: arr.ff
                  font.pixelSize: Style.font.bodySmall
                }
              }

              SideButton {
                width: parent.width
                text: strings.t("arranger.back")
                onClicked: arr.backToDesktop(arr.selected)
              }
            }

            // Windows on STREAM.
            PanelSectionHeader { text: strings.t("arranger.section.onStream"); foreground: arr.fg }

            Caption {
              width: parent.width
              visible: arr.streamWins.length === 0
              text: arr.online ? strings.t("arranger.empty") : strings.t("preview.streamOff")
            }

            Repeater {
              model: arr.streamWins.length
              delegate: WindowRow {
                required property int index
                readonly property var w: arr.streamWins[index] || null
                width: sideColumn.width
                title: w ? w.title : ""
                app: w ? w.app : ""
                note: !w ? "" : w.floating ? strings.t("arranger.floating") : strings.t("arranger.tiled")
                selected: w !== null && w.address === arr.selected
                onClicked: if (w) { arr.selected = w.address; keys.forceActiveFocus() }
              }
            }

            // Everything else, to send to STREAM.
            PanelSectionHeader { text: strings.t("arranger.section.add"); foreground: arr.fg; visible: arr.online }

            Repeater {
              model: arr.online ? arr.otherWins.length : 0
              delegate: WindowRow {
                required property int index
                readonly property var w: arr.otherWins[index] || null
                width: sideColumn.width
                title: w ? w.title : ""
                app: w ? w.app : ""
                note: w ? strings.t("arranger.fromWs").arg(w.ws) : ""
                onClicked: if (w) arr.sendToStream(w.address)
              }
            }

            // STREAM's own theme and background.
            PanelSectionHeader { text: strings.t("look.section"); foreground: arr.fg }

            Dropdown {
              width: parent.width
              label: strings.t("look.theme")
              value: arr.panel ? arr.panel.streamTheme : ""
              options: arr.themeOptions
              foreground: arr.fg
              fontFamily: arr.ff
              onChanged: function(v) { arr.panel.setStreamTheme(v) }
            }
            Caption { width: parent.width; text: strings.t("look.theme.caption") }

            Item {
              width: parent.width
              height: Math.max(bgLabel.implicitHeight, bgToggle.implicitHeight)
              Column {
                id: bgLabel
                anchors.left: parent.left
                anchors.right: bgToggle.left
                anchors.rightMargin: Style.space(8)
                anchors.verticalCenter: parent.verticalCenter
                spacing: Style.space(2)
                Text {
                  textFormat: Text.PlainText
                  text: strings.t("look.bg.toggle")
                  color: arr.fg
                  font.family: arr.ff
                  font.pixelSize: Style.font.body
                }
                Caption {
                  width: parent.width
                  text: !(arr.panel && arr.panel.bgOn) ? strings.t("look.bg.caption")
                    : arr.panel.bgPictures.length === 0 ? strings.t("look.bg.none")
                    : arr.panel.bgPictures.length === 1 ? strings.t("look.bg.one")
                    : strings.t("look.bg.count").replace("{n}", arr.panel.bgPictures.length)
                }
              }
              OnOff {
                foreground: arr.fg
                background: arr.bg
                id: bgToggle
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                checked: arr.panel !== null && arr.panel.bgOn
                interactive: arr.panel !== null && arr.panel.settingsLoaded
                onToggled: arr.panel.setBackground(!arr.panel.bgOn)
              }
            }

            Dropdown {
              visible: arr.panel !== null && arr.panel.bgOn
              width: parent.width
              label: strings.t("look.bg.source")
              value: arr.panel ? arr.panel.bgSource : "theme"
              options: [
                { value: "theme", label: strings.t("look.bg.fromTheme").replace("{theme}", arr.panel ? arr.themeLabel(arr.panel.lookTheme) : "") },
                { value: "path", label: strings.t("look.bg.fromPath") }
              ]
              foreground: arr.fg
              fontFamily: arr.ff
              onChanged: function(v) { arr.panel.setBackgroundSource(v) }
            }

            Column {
              visible: arr.panel !== null && arr.panel.bgOn && arr.panel.bgSource === "path"
              width: parent.width
              spacing: Style.space(4)
              Caption { text: strings.t("look.bg.path") }
              TextField {
                width: parent.width
                text: arr.panel ? arr.panel.bgPath : ""
                placeholderText: "~/Pictures/stream"
                foreground: arr.fg
                Accessible.name: strings.t("look.bg.path")
                onEditingFinished: arr.panel.setBackgroundSource("path", text)
              }
            }

            Dropdown {
              visible: arr.panel !== null && arr.panel.bgOn && arr.panel.bgPictures.length > 1
              width: parent.width
              label: strings.t("look.bg.seconds")
              value: arr.panel ? String(arr.panel.bgSeconds) : "180"
              options: arr.secondsOptions
              foreground: arr.fg
              fontFamily: arr.ff
              onChanged: function(v) { arr.panel.setBackgroundSeconds(parseInt(v)) }
            }

            Row {
              visible: arr.panel !== null && arr.panel.bgOn && arr.panel.bgPictures.length > 1
              spacing: Style.space(6)
              SideButton { width: (sideColumn.width - Style.space(6)) / 2; text: strings.t("look.bg.prev"); onClicked: arr.panel.previousBackground() }
              SideButton { width: (sideColumn.width - Style.space(6)) / 2; text: strings.t("look.bg.next"); onClicked: arr.panel.nextBackground() }
            }
          }
        }
      }
    }
  }
}

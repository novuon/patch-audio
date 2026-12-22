// STREAM's own background: a picture, or a set of pictures that take turns,
// drawn on the STREAM display only, below every window and above Omarchy's
// desktop background. The desktop keeps its own wallpaper.
import QtQuick
import Quickshell
import Quickshell.Wayland

Variants {
  id: bg

  property var pictures: []     // absolute paths
  property int seconds: 0       // 0: the first picture stays
  property int index: 0

  function next() { if (bg.pictures.length > 1) bg.index = (bg.index + 1) % bg.pictures.length }
  function previous() { if (bg.pictures.length > 1) bg.index = (bg.index - 1 + bg.pictures.length) % bg.pictures.length }

  onPicturesChanged: if (bg.index >= bg.pictures.length) bg.index = 0

  readonly property string current: bg.pictures.length > 0 ? bg.pictures[bg.index % bg.pictures.length] : ""

  Timer {
    interval: Math.max(5, bg.seconds) * 1000
    running: bg.seconds > 0 && bg.pictures.length > 1
    repeat: true
    onTriggered: bg.next()
  }

  model: Quickshell.screens.filter(s => s.name === "STREAM")

  PanelWindow {
    required property var modelData
    screen: modelData
    anchors { left: true; right: true; top: true; bottom: true }
    exclusionMode: ExclusionMode.Ignore
    WlrLayershell.layer: WlrLayer.Bottom
    WlrLayershell.namespace: "patch-stream-background"
    WlrLayershell.keyboardFocus: WlrKeyboardFocus.None
    mask: Region {}
    color: "black"

    // Two pictures: the new one fades in over the old.
    Image {
      id: under
      anchors.fill: parent
      fillMode: Image.PreserveAspectCrop
      asynchronous: true
      cache: false
      sourceSize.width: parent.width
      sourceSize.height: parent.height
      onStatusChanged: if (status === Image.Ready && over.source === under.source && !fade.running) over.opacity = 0
    }
    Image {
      id: over
      anchors.fill: parent
      fillMode: Image.PreserveAspectCrop
      asynchronous: true
      cache: false
      sourceSize.width: parent.width
      sourceSize.height: parent.height
      opacity: 0
      onStatusChanged: if (status === Image.Ready) fade.restart()
      // Faded in: the picture moves underneath, and this one clears only once
      // it shows there (pictures load in the background: no black between).
      NumberAnimation on opacity { id: fade; running: false; from: 0; to: 1; duration: 1200; easing.type: Easing.InOutQuad
        onFinished: under.source = over.source }
    }

    function show(path) {
      const url = path === "" ? "" : "file://" + path.split("/").map(encodeURIComponent).join("/")
      if (url === "" || under.source.toString() === "") { fade.stop(); over.source = ""; over.opacity = 0; under.source = url }
      else if (url !== under.source.toString()) over.source = url
    }
    Component.onCompleted: show(bg.current)
    Connections { target: bg; function onCurrentChanged() { show(bg.current) } }
  }
}

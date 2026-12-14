import QtQuick
import qs.Commons
import qs.Commons as Commons

// An on/off switch that reads at a glance in every theme: off is an empty
// outline with a dim knob on the left, on is a solid track with the knob on
// the right. (The shell's ToggleSwitch fills both states with near-equal
// greys in monochrome themes, so on and off looked the same.)
Item {
  id: sw

  property bool checked: false
  property bool busy: false
  property bool interactive: true
  property color foreground: Commons.Color.foreground
  property color background: Commons.Color.background
  signal toggled()

  readonly property bool rounded: Style.cornerRadius > 0
  readonly property int trackHeight: Math.max(20, Math.round(Style.spacing.controlHeight * 0.55))
  readonly property int trackWidth: Math.round(trackHeight * 1.9)
  readonly property int inset: Math.max(3, Math.round(trackHeight * 0.16))
  readonly property int knob: trackHeight - inset * 2

  implicitWidth: trackWidth
  implicitHeight: trackHeight
  opacity: sw.interactive ? 1 : 0.45

  Rectangle {
    id: track
    anchors.fill: parent
    radius: sw.rounded ? height / 2 : 0
    color: sw.checked ? sw.foreground : "transparent"
    border.width: 1
    border.color: sw.checked
      ? sw.foreground
      : Qt.rgba(sw.foreground.r, sw.foreground.g, sw.foreground.b, mouse.containsMouse && sw.interactive ? 0.7 : 0.42)
    Behavior on color { ColorAnimation { duration: Style.duration(120) } }

    Rectangle {
      width: sw.knob
      height: sw.knob
      radius: sw.rounded ? height / 2 : 0
      y: sw.inset
      x: sw.checked ? track.width - width - sw.inset : sw.inset
      color: sw.checked ? sw.background : Qt.rgba(sw.foreground.r, sw.foreground.g, sw.foreground.b, 0.5)
      opacity: sw.busy ? 0.55 : 1
      Behavior on x { NumberAnimation { duration: Style.duration(120); easing.type: Easing.OutCubic } }
      Behavior on color { ColorAnimation { duration: Style.duration(120) } }
    }
  }

  MouseArea {
    id: mouse
    anchors.fill: parent
    anchors.margins: -Style.space(4)
    enabled: sw.interactive
    hoverEnabled: true
    cursorShape: Qt.PointingHandCursor
    onClicked: if (!sw.busy) sw.toggled()
  }
}

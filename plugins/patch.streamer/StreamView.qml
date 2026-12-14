import QtQuick
import Quickshell
import Quickshell.Wayland

// One display, drawn live by the compositor (no screenshots), scaled to fit
// and centred. With a crop (STREAM's clean screen), only that part shows:
// exactly what goes out. `zoom`, `picX` and `picY` turn display pixels into
// this item's pixels, for drawing on top of the picture.
//
// Quickshell aborts when a display changes size under a live capture, so
// whoever is about to resize one sets `paused`: the capture is dropped, not
// just frozen, and made afresh at the new size afterwards.
Item {
  id: view

  property string screenName: ""
  property var crop: null // { x, y, w, h } in the display's own (logical) pixels
  property bool live: true
  property bool paused: false

  readonly property var screen: {
    const screens = Quickshell.screens
    for (let i = 0; i < screens.length; i++)
      if (screens[i].name === view.screenName) return screens[i]
    return null
  }
  readonly property bool online: view.screen !== null
  readonly property bool hasPicture: view.online && capture.item !== null && capture.item.hasContent

  // The frame as captured, which is right at once when the display changes
  // size (the screen object can lag behind). STREAM has scale 1, so these are
  // also its own pixels, which the crop uses.
  readonly property size frameSize: capture.item && capture.item.hasContent ? capture.item.sourceSize : Qt.size(0, 0)
  readonly property real fullW: view.frameSize.width > 0 ? view.frameSize.width : (view.screen ? view.screen.width : 1920)
  readonly property real fullH: view.frameSize.height > 0 ? view.frameSize.height : (view.screen ? view.screen.height : 1080)
  readonly property real srcX: view.crop ? view.crop.x : 0
  readonly property real srcY: view.crop ? view.crop.y : 0
  readonly property real srcW: view.crop ? view.crop.w : view.fullW
  readonly property real srcH: view.crop ? view.crop.h : view.fullH
  // (Not `scale`: that is every Item's own transform.)
  readonly property real zoom: Math.max(0.0001, Math.min(view.width / view.srcW, view.height / view.srcH))
  // The picture's rectangle inside this item.
  readonly property real picX: Math.round((view.width - view.srcW * view.zoom) / 2)
  readonly property real picY: Math.round((view.height - view.srcH * view.zoom) / 2)
  readonly property real picW: view.srcW * view.zoom
  readonly property real picH: view.srcH * view.zoom

  // Only the picture (the crop) shows: clipped to its own rectangle, so the
  // bands around it don't spill into the letterbox.
  Item {
    x: view.picX
    y: view.picY
    width: view.picW
    height: view.picH
    clip: true

    Loader {
      id: capture
      active: view.live && view.visible && view.online && !view.paused
      x: -view.srcX * view.zoom
      y: -view.srcY * view.zoom
      width: view.fullW * view.zoom
      height: view.fullH * view.zoom

      sourceComponent: ScreencopyView {
        captureSource: view.screen
        live: true
        paintCursor: false
      }
    }
  }
}

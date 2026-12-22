# Patch Streamer

Go live from the Omarchy bar without OBS. Patch Streamer sends a display or the
virtual `STREAM` display, with PipeWire audio, to any RTMP/RTMPS service (X, YouTube, Twitch…), an SRT listener, an
Icecast server or a file. It runs the same broadcast engine as Patch's
Broadcast Unit (`patch-streamer`, from `crates/patch-broadcast`).

## Use

Open the widget. It reads top to bottom the way you run a stream:

1. **Preview and level**: a live picture of what will be sent and the sound
   level, before and during the stream.
2. **Go Live / End stream**, with the time on air, dropouts and data sent.
3. **Picture**: the source (a display, `STREAM` or no picture) and the quality. With `STREAM` chosen, turn the virtual display on
   or off, switch **Clean screen** on, and open the arranger.
4. **Sound**: the audio source.
5. **Stream settings**: the same as OBS's *Settings → Stream*. Paste the
   **Server URL** and **Stream key** your streaming service gives you, once.
   They are remembered; **Copy URL** and **Copy key** copy them again.

## Twitch

On **Broadcast**, select **Twitch** and open **Twitch stream settings**.
Copy the primary stream key from the Creator Dashboard and paste it into
the masked field. The widget saves it separately from your custom RTMP key.
On **Stream**, check the picture and sound, then choose **Go Live**.
Twitch uses automatic server selection over RTMPS. End the current broadcast
before switching destinations.

## The STREAM arranger

**Arrange windows on STREAM** (or `omarchy-shell patch.streamer.arranger toggle`,
which you can bind to a key) opens STREAM drawn live by the compositor, with
its windows outlined on top. Drag a window to move it and an edge or corner to
resize it; edges snap to the picture, its centre lines, the grid and the other
windows (hold Alt to place freely). Double-click fills the picture. The side
panel sets exact positions, presets and opacity, and sends other windows to
STREAM and back. Arrow keys nudge 8 px, Shift 1 px, Ctrl resizes.

**STREAM's look**, in the same panel, gives STREAM its own theme and
background, apart from the desktop's:

- **Theme on STREAM**: Patch windows on STREAM take this Omarchy theme's
  colours, and go back to the desktop's when they leave. Other apps keep the
  desktop theme (an Omarchy theme applies to the whole system). Needs Patch
  0.8.12 or later.
- **Own background**: a picture, or a folder of pictures taking turns with a
  crossfade, drawn on STREAM only. By default the STREAM theme's own
  backgrounds.

Both have shortcut commands: `omarchy-shell patch.streamer.arranger
backgroundToggle`, `backgroundNext`, `backgroundPrevious`, and `theme <name>`
(`theme desktop` for the desktop's).

**Floating title bars** in the arranger’s Display section controls Omarchy’s
extra title bars on floating Patch windows on STREAM. It defaults to off. A
window sent back to the desktop gets its title bar back there.
The choice survives display and compositor reloads. Window positions, sizes
and Patch headers stay unchanged. The shortcut command is
`omarchy-shell patch.streamer.arranger barsToggle`.

**Clean screen** streams STREAM without the bar: STREAM grows by the bar's
height and only the 1920×1080 below it is sent. Patch windows on STREAM show
their picture alone, without header and key hints, and get them back when they
leave STREAM. The setting is remembered and put back when STREAM comes on.
`omarchy-shell patch.streamer.arranger cleanToggle` switches it from a key.

## Privacy

The stream key, SRT passphrase and Icecast password are never shown, so an
open popup on stream can't leak them. They are saved in
`$XDG_STATE_HOME/patch-streamer/secrets.json` (default
`~/.local/state/patch-streamer/`) with mode 0600, never in the settings file,
and are handed to the engine through its environment, not its command line.
They are never on any command line, which every account on the computer can
read: FFmpeg codes the stream into a pipe, and `patch-streamer` connects to
the server itself through FFmpeg's libavformat.

The preview, the arranger's picture and the level meter run only while they are open.

## Requirements

- Omarchy 4.6 with Hyprland and PipeWire.
- `patch-streamer` 0.8.11 or later (for `STREAM`, Clean screen and credentials kept off FFmpeg's command line) in `~/.local/bin/`.
  [Patch](https://patchaudio.app) 0.8.11 or later puts it there when it is installed on Omarchy
  (`curl -fsSL https://get.patchaudio.app | bash`). Without Patch, copy `bin/patch-streamer` from a
  [Patch release kit](https://github.com/novuon/patch-releases/releases) to `~/.local/bin/`.
- FFmpeg (with its shared libavformat, as Arch's `ffmpeg` package has), `pactl`, `parec`, Python 3 and `wl-copy` (from `wl-clipboard`).

## Install

```sh
omarchy plugin add https://github.com/novuon/omarchy-patch-streamer.git --enable
```

From a Patch release kit, copy `plugins/patch.streamer` to
`~/.config/omarchy/plugins/` and run `omarchy bar put patch.streamer --section right`.

## Remove

End any stream, then run `omarchy plugin remove patch.streamer`. To forget the
saved keys too: `rm -r ~/.local/state/patch-streamer ~/.config/patch-streamer`.

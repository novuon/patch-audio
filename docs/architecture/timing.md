# Timing: what you see is what you hear

A level or a beat light must be *seen* when its sound is *heard*. Two paths
start at the engine's cycle (its stamp, `nsec`):

| Path | What is in it | Measured 2026-12-19 |
| --- | --- | --- |
| Sound | the driver's tracked delay, what the device has beyond its buffer, the trim | on-board 5–8 ms; USB 2.0 DAC 20 ms (12 ms of it in queued USB transfers, which PipeWire does not count) |
| Screen | window draws → second refresh after it → middle of the scan: 2.5 refreshes; set by the UI's tick instead: 3 | 42 and 50 ms at 60 Hz (Hyprland, `wp_presentation`: 32.7 ms from commit to scan-out) |

So the screen is usually the slower one, by 20–45 ms, and anything drawn from
sound already mixed is late. `engine_delay_ns` (patch-pipewire) is sound
minus screen and may be **negative**; never clamp it at zero (that was the
bug: everything came ~30 ms late). Below zero, what will be heard is shown:

* **Playheads and beats** move on from the last stamp at the deck's speed
  (`EngineFeed::heads_now`). Windows that show beats place them when they draw
  (`glide`), not at the tick.
* **The decks' levels** come from `patch_engine::ahead`: what each deck has
  rendered ahead (43 ms), through stems, trim, EQ, fader, the Booth and the
  master, on the collector's thread and only while a screen asks (the
  status's `ahead`). The callback does no work for it.
* **What cannot be known** stays live, so at most that much late: live inputs
  and applications, Beat FX, plugins, the program while one of those is in
  it, and a deck for ~40 ms after a jump.

A press goes by what is heard: `deck_beat` takes the screen's lead off again
(`AudioProvider::screen_lead`). With a slow output (Bluetooth) the delay is
positive and nothing is read ahead. Needs no calibration; the microphone
measurement and the trim stay overrides for troubleshooting.

## The decks' waveforms never wait

One UI thread draws every window, so anything that holds it, or the GPU,
stops the scrolling waveforms (measured 2026-12-19, with an AI set playing):

* **Stem separation uses the same GPU.** While it ran (10 s per track), decks
  fell to 36 frames a second and up to 40 % of frames came late. Patch's
  windows ask for a high-priority GPU context (`vendor/i-slint-backend-winit`)
  and `demucs_adapter.py` rests after each millisecond or more of GPU work:
  3 s longer, the same stems bit for bit.
* **The library is written every few seconds while the AI plays.** Never read
  it or walk all of its tracks on the UI thread: the cue table is read on a
  thread, only the rows on screen are made, and a Library window out of sight
  is rebuilt when it is next seen (44 and 52 ms stalls before).

To check: `PATCH_TRACE_RENDER=<file>` (late frames per window),
`PATCH_TRACE_LOOP=1` (every tick and draw), `PATCH_TRACE_FRAMES=1` (what each
update spent), with the DJ windows on screen for a whole transition.

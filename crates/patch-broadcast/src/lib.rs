//! Broadcast Unit & Patch Streamer: sending audio (and live video) somewhere else.
//!
//! One detached process captures a PipeWire audio source (and optionally a Patch
//! window or Wayland monitor) and hands it to an encoder that pushes it to an
//! Icecast, RTMP/RTMPS, or SRT server, or writes it to a file. It runs detached
//! so a stream keeps going when windows close, Patch restarts, or the bar reloads.
//!
//! It is controlled over `$XDG_RUNTIME_DIR/omarchy-patch/broadcast.sock`:
//! one JSON line per request — `status`, `stop` — so Patch's UI, `omarchy-patch`,
//! the standalone `patch-streamer` binary, and the Omarchy bar plugin all share
//! the exact same daemon and protocol with zero redundancy.

pub mod daemon;
mod relay;
pub mod stream_screen;
pub mod video;
pub mod wayland;

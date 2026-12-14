//! The broadcast's picture (RTMP / SRT): either the live frames of a Patch
//! window — the Performer or the Visualiser, UI and GPU stage as drawn — or a
//! Wayland monitor output (such as the headless `STREAM` display or `DP-1`),
//! paced onto the audio clock. The encoder gets exact frames per second of
//! sound, whatever rate the source draws at, so picture and sound never drift
//! apart; while no frame comes (window closed or output offline) the picture
//! is black.
//!
//! Window → broadcast, over `broadcast.picture.sock`: `PATCHVF1`, width and
//! height (u32, little-endian), then frames of width × height × 4 bytes
//! (R, G, B, unused; top row first). Wayland capture feeds `SharedLatest`
//! directly in-process. Broadcast → ffmpeg, over `broadcast.video.sock`: the
//! paced frames, raw `rgb0`.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const WIDTH: u32 = 1280;
pub const HEIGHT: u32 = 720;
pub const FPS: u32 = 30;
pub const FRAME_BYTES: usize = WIDTH as usize * HEIGHT as usize * 4;
const MAGIC: &[u8; 8] = b"PATCHVF1";
/// A frame older than this is no longer the picture (the window or output
/// stopped drawing): black instead of a frozen image.
const FRESH: Duration = Duration::from_millis(1500);

/// Video output geometry, frame rate, and target bitrate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoSpec {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
}

impl VideoSpec {
    pub const P720_30: VideoSpec = VideoSpec {
        width: 1280,
        height: 720,
        fps: 30,
        bitrate_kbps: 4000,
    };
    pub const P720_60: VideoSpec = VideoSpec {
        width: 1280,
        height: 720,
        fps: 60,
        bitrate_kbps: 4500,
    };
    pub const P1080_30: VideoSpec = VideoSpec {
        width: 1920,
        height: 1080,
        fps: 30,
        bitrate_kbps: 4500,
    };
    pub const P1080_60: VideoSpec = VideoSpec {
        width: 1920,
        height: 1080,
        fps: 60,
        bitrate_kbps: 6000,
    };

    pub fn parse_preset(s: &str) -> Option<VideoSpec> {
        match s.trim().to_ascii_lowercase().as_str() {
            "720p30" | "720p" => Some(Self::P720_30),
            "720p60" => Some(Self::P720_60),
            "1080p30" => Some(Self::P1080_30),
            "1080p60" | "1080p" => Some(Self::P1080_60),
            _ => None,
        }
    }

    pub fn preset_name(self) -> String {
        match (self.width, self.height, self.fps) {
            (1280, 720, 30) => "720p30".into(),
            (1280, 720, 60) => "720p60".into(),
            (1920, 1080, 30) => "1080p30".into(),
            (1920, 1080, 60) => "1080p60".into(),
            (w, h, f) => format!("{w}x{h}@{f}"),
        }
    }

    pub fn frame_bytes(self) -> usize {
        self.width as usize * self.height as usize * 4
    }

    pub fn gop(self) -> u32 {
        // Keyframe every 2 seconds (YouTube / Twitch / SRT standard).
        self.fps.max(1) * 2
    }
}

impl Default for VideoSpec {
    fn default() -> Self {
        Self::P720_30
    }
}

/// Where a window sends its frames.
pub fn picture_socket() -> PathBuf {
    patch_core::ipc::runtime_dir().join("broadcast.picture.sock")
}

/// Where ffmpeg reads the paced frames.
pub fn encoder_socket() -> PathBuf {
    patch_core::ipc::runtime_dir().join("broadcast.video.sock")
}

/// Which picture goes out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Picture {
    /// The Broadcast DJ display (`performer`): the audience picture.
    Performer,
    Visualiser,
    /// A Wayland monitor output captured via `wlr-screencopy` (e.g. `STREAM`, `DP-1`).
    Output(String),
}

impl Picture {
    pub fn encode(&self) -> String {
        match self {
            Picture::Performer => "performer".into(),
            Picture::Visualiser => "visualiser".into(),
            Picture::Output(name) => format!("output:{name}"),
        }
    }

    pub fn parse(s: &str) -> Option<Picture> {
        match s {
            "performer" => Some(Picture::Performer),
            "visualiser" => Some(Picture::Visualiser),
            other => {
                let name = other.strip_prefix("output:")?;
                if valid_output_name(name) {
                    Some(Picture::Output(name.to_owned()))
                } else {
                    None
                }
            }
        }
    }

    pub fn label(&self) -> String {
        match self {
            Picture::Performer => "Performer".into(),
            Picture::Visualiser => "Visualiser".into(),
            Picture::Output(name) => format!("Display {name}"),
        }
    }

    /// The Patch window surface name, if this picture comes from a Patch window.
    pub fn surface(&self) -> Option<&'static str> {
        match self {
            Picture::Performer => Some("performer"),
            Picture::Visualiser => Some("visualiser"),
            Picture::Output(_) => None,
        }
    }

    /// Default video geometry/FPS for this source.
    pub fn default_spec(&self) -> VideoSpec {
        match self {
            Picture::Performer | Picture::Visualiser => VideoSpec::P720_30,
            Picture::Output(_) => VideoSpec::P1080_60,
        }
    }
}

fn valid_output_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

// ---- window side ----------------------------------------------------------

/// The window side: the UI thread fills a frame and swaps it in; a thread
/// of its own sends the newest one (never blocking the UI). Dropped, the
/// thread ends and the connection closes.
pub struct FrameSink {
    back: std::cell::RefCell<Vec<u8>>,
    shared: Arc<(Mutex<SinkSlot>, Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[derive(Default)]
struct SinkSlot {
    front: Vec<u8>,
    seq: u64,
    closed: bool,
}

impl FrameSink {
    pub fn new() -> FrameSink {
        let shared = Arc::new((Mutex::new(SinkSlot::default()), Condvar::new()));
        let s = shared.clone();
        let thread = std::thread::Builder::new()
            .name("patch-bc-picture".into())
            .spawn(move || send_frames(&s))
            .ok();
        FrameSink { back: Default::default(), shared, thread }
    }

    /// Hand over the next frame: `fill` writes all `FRAME_BYTES` of it.
    pub fn submit(&self, fill: impl FnOnce(&mut [u8])) {
        let mut back = self.back.borrow_mut();
        back.resize(FRAME_BYTES, 0);
        fill(&mut back);
        let (slot, cv) = &*self.shared;
        let mut slot = slot.lock().unwrap();
        std::mem::swap(&mut slot.front, &mut *back);
        slot.seq += 1;
        cv.notify_one();
    }
}

impl Default for FrameSink {
    fn default() -> Self {
        FrameSink::new()
    }
}

impl Drop for FrameSink {
    fn drop(&mut self) {
        let (slot, cv) = &*self.shared;
        slot.lock().unwrap().closed = true;
        cv.notify_one();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn send_frames(shared: &(Mutex<SinkSlot>, Condvar)) {
    let (slot, cv) = shared;
    let mut frame = Vec::new();
    let mut sent = 0u64;
    let mut conn: Option<UnixStream> = None;
    let mut tried = Instant::now() - Duration::from_secs(1);
    loop {
        {
            let mut s = slot.lock().unwrap();
            while s.seq == sent && !s.closed {
                s = cv.wait(s).unwrap();
            }
            if s.closed {
                return;
            }
            std::mem::swap(&mut frame, &mut s.front);
            sent = s.seq;
        }
        if conn.is_none() && tried.elapsed() >= Duration::from_secs(1) {
            tried = Instant::now();
            conn = UnixStream::connect(picture_socket()).ok().and_then(|mut c| {
                let mut head = MAGIC.to_vec();
                head.extend(WIDTH.to_le_bytes());
                head.extend(HEIGHT.to_le_bytes());
                c.write_all(&head).ok().map(|_| c)
            });
        }
        if let Some(c) = conn.as_mut()
            && frame.len() == FRAME_BYTES
            && c.write_all(&frame).is_err()
        {
            conn = None;
        }
    }
}

// ---- broadcast side -------------------------------------------------------

/// The newest frame a source sent, and when.
pub struct Latest {
    frame: Vec<u8>,
    at: Option<Instant>,
    /// The connection whose window is the picture: it keeps it while it
    /// draws; another takes over once it stops (two windows never take
    /// turns).
    owner: u64,
}

/// A window that sent nothing for this long has stopped drawing.
const TAKE_OVER: Duration = Duration::from_millis(500);

pub type SharedLatest = Arc<Mutex<Latest>>;

pub fn latest() -> SharedLatest {
    latest_for(VideoSpec::P720_30)
}

pub fn latest_for(spec: VideoSpec) -> SharedLatest {
    Arc::new(Mutex::new(Latest {
        frame: vec![0; spec.frame_bytes()],
        at: None,
        owner: 0,
    }))
}

/// Push a captured `rgb0` frame directly into `latest` (used by in-process
/// Wayland monitor capture). `frame` must match `latest`'s byte length.
pub fn push_frame(latest: &SharedLatest, frame: &mut Vec<u8>) {
    let mut l = latest.lock().unwrap();
    if l.frame.len() == frame.len() {
        std::mem::swap(&mut l.frame, frame);
        l.at = Some(Instant::now());
        l.owner = 1;
    }
}

/// A source is sending frames now.
pub fn is_fed(latest: &SharedLatest) -> bool {
    latest.lock().unwrap().at.is_some_and(|at| at.elapsed() < FRESH)
}

/// Take frames from windows on `listener` until `stop()` (default 720p).
pub fn serve_pictures(
    listener: UnixListener,
    latest: SharedLatest,
    stop: impl Fn() -> bool + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    serve_pictures_for(listener, latest, VideoSpec::P720_30, stop)
}

/// Take frames from windows on `listener` until `stop()`: one thread per
/// connection; the window drawing keeps the picture.
pub fn serve_pictures_for(
    listener: UnixListener,
    latest: SharedLatest,
    spec: VideoSpec,
    stop: impl Fn() -> bool + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    listener.set_nonblocking(true)?;
    std::thread::Builder::new()
        .name("patch-bc-pictures".into())
        .spawn(move || {
            let mut next = 0u64;
            while !stop() {
                match listener.accept() {
                    Ok((conn, _)) => {
                        next += 1;
                        let (id, latest) = (next, latest.clone());
                        let _ = std::thread::Builder::new()
                            .name("patch-bc-frames".into())
                            .spawn(move || take_frames(conn, id, &latest, spec));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(50))
                    }
                    Err(_) => break,
                }
            }
        })
}

fn take_frames(mut conn: UnixStream, id: u64, latest: &SharedLatest, spec: VideoSpec) {
    let _ = conn.set_nonblocking(false);
    let mut head = [0u8; 16];
    if conn.read_exact(&mut head).is_err()
        || &head[..8] != MAGIC
        || u32::from_le_bytes(head[8..12].try_into().unwrap()) != spec.width
        || u32::from_le_bytes(head[12..16].try_into().unwrap()) != spec.height
    {
        return;
    }
    let mut frame = vec![0u8; spec.frame_bytes()];
    while conn.read_exact(&mut frame).is_ok() {
        let mut l = latest.lock().unwrap();
        let free = l.at.is_none_or(|at| at.elapsed() >= TAKE_OVER);
        if l.owner == id || free {
            l.owner = id;
            std::mem::swap(&mut l.frame, &mut frame);
            l.at = Some(Instant::now());
        }
    }
}

/// Feed ffmpeg's video input until `stop()` (default 720p30).
pub fn pace(
    listener: UnixListener,
    latest: SharedLatest,
    audio_frames: Arc<AtomicU64>,
    rate: u32,
    sent: Arc<AtomicU64>,
    stop: impl Fn() -> bool + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    pace_for(listener, latest, VideoSpec::P720_30, audio_frames, rate, sent, stop)
}

/// Feed ffmpeg's video input until `stop()`: each encoder connects to
/// `listener` once; from then on it gets one frame per 1/fps s of the audio
/// it has been given (`audio_frames`, counted from its start, at `rate`),
/// one frame ahead — the newest picture, or black when there is none.
pub fn pace_for(
    listener: UnixListener,
    latest: SharedLatest,
    spec: VideoSpec,
    audio_frames: Arc<AtomicU64>,
    rate: u32,
    sent: Arc<AtomicU64>,
    stop: impl Fn() -> bool + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    listener.set_nonblocking(true)?;
    std::thread::Builder::new()
        .name("patch-bc-video".into())
        .spawn(move || {
            let black = vec![0u8; spec.frame_bytes()];
            let mut conn: Option<UnixStream> = None;
            let mut written = 0u64;
            let poll_sleep = if spec.fps >= 50 {
                Duration::from_millis(3)
            } else {
                Duration::from_millis(5)
            };
            while !stop() {
                if let Ok((c, _)) = listener.accept() {
                    // A new encoder (a reconnect): its own count from 0.
                    let _ = c.set_nonblocking(false);
                    conn = Some(c);
                    written = 0;
                }
                let Some(c) = conn.as_mut() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let due = frames_due_at(audio_frames.load(Ordering::Relaxed), rate, spec.fps);
                if written >= due {
                    std::thread::sleep(poll_sleep);
                    continue;
                }
                let ok = {
                    let l = latest.lock().unwrap();
                    let fresh = l.at.is_some_and(|at| at.elapsed() < FRESH);
                    c.write_all(if fresh { &l.frame } else { &black }).is_ok()
                };
                if ok {
                    written += 1;
                    sent.fetch_add(1, Ordering::Relaxed);
                } else {
                    conn = None;
                }
            }
        })
}

/// Video frames owed for `audio` frames of sound at `rate` and `fps`:
/// exact `fps` per second, one ahead (the muxer never waits for a picture).
pub fn frames_due_at(audio: u64, rate: u32, fps: u32) -> u64 {
    audio * fps.max(1) as u64 / rate.max(1) as u64 + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_due_stays_exact_at_30_and_60_fps() {
        assert_eq!(frames_due_at(0, 48_000, 30), 1);
        assert_eq!(frames_due_at(48_000, 48_000, 30), 31);
        assert_eq!(frames_due_at(44_100 * 60, 44_100, 30), 30 * 60 + 1);
        assert_eq!(frames_due_at(48_000 * 3600, 48_000, 30), 30 * 3600 + 1);
        assert_eq!(frames_due_at(48_000, 48_000, 60), 61);
        assert_eq!(frames_due_at(48_000 * 3600, 48_000, 60), 60 * 3600 + 1);
    }

    #[test]
    fn picture_and_presets_round_trip() {
        for p in [
            Picture::Performer,
            Picture::Visualiser,
            Picture::Output("STREAM".into()),
            Picture::Output("DP-1".into()),
        ] {
            assert_eq!(Picture::parse(&p.encode()), Some(p));
        }
        assert_eq!(Picture::parse("output:"), None);
        assert_eq!(Picture::parse("output:../bad"), None);
        assert_eq!(VideoSpec::parse_preset("1080p60"), Some(VideoSpec::P1080_60));
        assert_eq!(VideoSpec::parse_preset("720p30"), Some(VideoSpec::P720_30));
        assert_eq!(VideoSpec::P1080_60.gop(), 120);
        assert_eq!(VideoSpec::P720_30.gop(), 60);
    }

    #[test]
    fn the_drawing_window_keeps_the_picture() {
        let dir = std::env::temp_dir().join(format!("patch-bc-video-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("p.sock");
        let _ = std::fs::remove_file(&path);
        let latest = latest();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s = stop.clone();
        let server = serve_pictures(UnixListener::bind(&path).unwrap(), latest.clone(), move || {
            s.load(Ordering::Relaxed)
        })
        .unwrap();
        let send = |value: u8| {
            let mut c = UnixStream::connect(&path).unwrap();
            let mut head = MAGIC.to_vec();
            head.extend(WIDTH.to_le_bytes());
            head.extend(HEIGHT.to_le_bytes());
            c.write_all(&head).unwrap();
            c.write_all(&vec![value; FRAME_BYTES]).unwrap();
            c
        };
        let wait = |value: u8| {
            for _ in 0..200 {
                if latest.lock().unwrap().frame[0] == value {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("frame {value} never arrived");
        };
        let mut first = send(7);
        wait(7);
        assert!(is_fed(&latest));
        // A second window while the first draws: the first keeps it.
        let mut second = send(9);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(latest.lock().unwrap().frame[0], 7);
        first.write_all(&vec![8; FRAME_BYTES]).unwrap();
        wait(8);
        // The first stops drawing: the second takes over.
        std::thread::sleep(TAKE_OVER);
        second.write_all(&vec![9; FRAME_BYTES]).unwrap();
        wait(9);
        stop.store(true, Ordering::Relaxed);
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wrong_size_is_refused() {
        let (mut a, b) = UnixStream::pair().unwrap();
        let latest = latest();
        let mut head = MAGIC.to_vec();
        head.extend(640u32.to_le_bytes());
        head.extend(360u32.to_le_bytes());
        a.write_all(&head).unwrap();
        take_frames(b, 1, &latest, VideoSpec::P720_30);
        assert!(!is_fed(&latest));
    }
}

//! Native Wayland monitor capture using `zwlr_screencopy_manager_v1`.
//!
//! Captures any Hyprland / wlroots Wayland output — including the headless
//! `STREAM` virtual monitor or physical displays like `DP-1` — directly into
//! `video::SharedLatest` as `rgb0` frames at the requested `VideoSpec`
//! resolution and frame rate, with zero external capture binaries.

use crate::video::{self, SharedLatest, VideoSpec};
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1,
};

/// Spawn a capture thread for Wayland output `output_name` (e.g. `"STREAM"` or
/// `"DP-1"`), pushing converted `rgb0` frames into `latest` until `stop()`.
pub fn capture_output(
    output_name: String,
    spec: VideoSpec,
    latest: SharedLatest,
    stop: impl Fn() -> bool + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("patch-bc-wayland".into())
        .spawn(move || {
            let interval = Duration::from_nanos(1_000_000_000 / spec.fps.max(1) as u64);
            let mut work_buf = vec![0u8; spec.frame_bytes()];
            while !stop() {
                if let Err(_e) = run_session(&output_name, spec, interval, &latest, &mut work_buf, &stop) {
                    // Compositor not ready or output offline: wait briefly and retry
                    // while the pacer emits black frames and `picture_live` stays false.
                    for _ in 0..10 {
                        if stop() {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        })
}

struct ShmBuffer {
    _fd: OwnedFd,
    ptr: *mut u8,
    size: usize,
    width: u32,
    height: u32,
    stride: u32,
    format: wl_shm::Format,
    pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
}

impl ShmBuffer {
    fn create(
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<State>,
        width: u32,
        height: u32,
        stride: u32,
        format: wl_shm::Format,
    ) -> Result<Self, String> {
        let size = (stride as usize)
            .checked_mul(height as usize)
            .filter(|&s| s > 0)
            .ok_or_else(|| "invalid screencopy buffer size".to_string())?;
        let raw_fd = unsafe {
            let name = c"patch-bc-shm";
            libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC)
        };
        if raw_fd < 0 {
            return Err(format!("memfd_create failed: {}", std::io::Error::last_os_error()));
        }
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        if unsafe { libc::ftruncate(raw_fd, size as libc::off_t) } != 0 {
            return Err(format!("ftruncate failed: {}", std::io::Error::last_os_error()));
        }
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                raw_fd,
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(format!("mmap failed: {}", std::io::Error::last_os_error()));
        }
        let pool = shm.create_pool(fd.as_fd(), size as i32, qh, ());
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride as i32,
            format,
            qh,
            (),
        );
        Ok(Self {
            _fd: fd,
            ptr: ptr as *mut u8,
            size,
            width,
            height,
            stride,
            format,
            pool,
            buffer,
        })
    }

    fn matches(&self, width: u32, height: u32, stride: u32, format: wl_shm::Format) -> bool {
        self.width == width
            && self.height == height
            && self.stride == stride
            && self.format == format
    }

    fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.size) }
    }
}

impl Drop for ShmBuffer {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
        unsafe {
            libc::munmap(self.ptr as *mut libc::c_void, self.size);
        }
    }
}

struct OutputEntry {
    global_name: u32,
    proxy: wl_output::WlOutput,
    name: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameState {
    Pending,
    Ready,
    Failed,
}

struct State {
    shm: Option<wl_shm::WlShm>,
    screencopy: Option<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1>,
    outputs: Vec<OutputEntry>,
    // Current frame capture state:
    buf_info: Option<(wl_shm::Format, u32, u32, u32)>,
    y_invert: bool,
    frame_state: FrameState,
    buffer_done: bool,
}

impl State {
    fn new() -> Self {
        Self {
            shm: None,
            screencopy: None,
            outputs: Vec::new(),
            buf_info: None,
            y_invert: false,
            frame_state: FrameState::Pending,
            buffer_done: false,
        }
    }

    fn find_output(&self, target: &str) -> Option<wl_output::WlOutput> {
        self.outputs
            .iter()
            .find(|o| o.name.as_deref() == Some(target))
            .map(|o| o.proxy.clone())
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global { name, interface, version } => match interface.as_str() {
                "wl_shm" => {
                    state.shm = Some(registry.bind::<wl_shm::WlShm, _, _>(name, version.min(1), qh, ()));
                }
                "zwlr_screencopy_manager_v1" => {
                    state.screencopy = Some(
                        registry.bind::<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1, _, _>(
                            name,
                            version.min(3),
                            qh,
                            (),
                        ),
                    );
                }
                "wl_output" => {
                    let proxy = registry.bind::<wl_output::WlOutput, _, _>(name, version.min(4), qh, name);
                    state.outputs.push(OutputEntry {
                        global_name: name,
                        proxy,
                        name: None,
                    });
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                state.outputs.retain(|o| o.global_name != name);
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_shm::WlShm, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        _: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        global_name: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event
            && let Some(entry) = state.outputs.iter_mut().find(|o| o.global_name == *global_name)
        {
            entry.name = Some(name);
        }
    }
}

impl Dispatch<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
        _: zwlr_screencopy_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format: WEnum::Value(fmt),
                width,
                height,
                stride,
            } => {
                // Prefer standard 32-bit RGB/BGR formats.
                if is_supported_format(fmt) || state.buf_info.is_none() {
                    state.buf_info = Some((fmt, width, height, stride));
                }
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                state.buffer_done = true;
            }
            zwlr_screencopy_frame_v1::Event::Flags { flags: WEnum::Value(f) } => {
                state.y_invert = f.contains(zwlr_screencopy_frame_v1::Flags::YInvert);
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => {
                state.frame_state = FrameState::Ready;
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                state.frame_state = FrameState::Failed;
            }
            _ => {}
        }
    }
}

fn is_supported_format(fmt: wl_shm::Format) -> bool {
    matches!(
        fmt,
        wl_shm::Format::Xrgb8888
            | wl_shm::Format::Argb8888
            | wl_shm::Format::Xbgr8888
            | wl_shm::Format::Abgr8888
    )
}

fn run_session(
    output_name: &str,
    spec: VideoSpec,
    interval: Duration,
    latest: &SharedLatest,
    work_buf: &mut Vec<u8>,
    stop: &impl Fn() -> bool,
) -> Result<(), String> {
    let conn = Connection::connect_to_env().map_err(|e| format!("Wayland connect: {e}"))?;
    let mut queue = conn.new_event_queue::<State>();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());
    let mut state = State::new();

    // Two roundtrips: first discovers globals, second receives wl_output::Name.
    queue.roundtrip(&mut state).map_err(|e| e.to_string())?;
    queue.roundtrip(&mut state).map_err(|e| e.to_string())?;

    let shm = state
        .shm
        .clone()
        .ok_or_else(|| "Wayland compositor has no wl_shm".to_string())?;
    let screencopy = state
        .screencopy
        .clone()
        .ok_or_else(|| "Wayland compositor has no zwlr_screencopy_manager_v1".to_string())?;
    let output = state
        .find_output(output_name)
        .ok_or_else(|| format!("Wayland output {output_name} not found"))?;

    let mut shm_buf: Option<ShmBuffer> = None;
    // STREAM's clean screen: only the part below the bar goes out. Looked at
    // ten times a second, so turning it on or off applies at once while live.
    let mut crop = None;
    let mut crop_read: Option<Instant> = None;

    while !stop() {
        let frame_start = Instant::now();
        if output_name == crate::stream_screen::STREAM_OUTPUT
            && crop_read.is_none_or(|t| t.elapsed() >= Duration::from_millis(100))
        {
            crop = crate::stream_screen::clean_crop();
            crop_read = Some(frame_start);
        }

        state.buf_info = None;
        state.y_invert = false;
        state.frame_state = FrameState::Pending;
        state.buffer_done = false;

        let frame = match crop {
            Some(c) => screencopy.capture_output_region(1, &output, c.x, c.y, c.w, c.h, &qh, ()),
            None => screencopy.capture_output(1, &output, &qh, ()),
        };
        queue.roundtrip(&mut state).map_err(|e| e.to_string())?;

        let Some((fmt, w, h, stride)) = state.buf_info else {
            frame.destroy();
            return Err("screencopy returned no buffer format".into());
        };
        if !is_supported_format(fmt) {
            frame.destroy();
            return Err(format!("unsupported screencopy pixel format: {fmt:?}"));
        }

        let need_new = shm_buf
            .as_ref()
            .is_none_or(|b| !b.matches(w, h, stride, fmt));
        if need_new {
            shm_buf = Some(ShmBuffer::create(&shm, &qh, w, h, stride, fmt)?);
        }

        let buf = shm_buf.as_ref().unwrap();
        frame.copy(&buf.buffer);

        while state.frame_state == FrameState::Pending && !stop() {
            queue.blocking_dispatch(&mut state).map_err(|e| e.to_string())?;
        }
        frame.destroy();

        if stop() {
            break;
        }
        if state.frame_state != FrameState::Ready {
            // A crop the display can't hold (its size was reset under it):
            // send the whole display for a moment rather than drop out.
            if crop.take().is_some() {
                crop_read = Some(Instant::now() + Duration::from_secs(2));
                continue;
            }
            return Err("screencopy frame failed".into());
        }

        work_buf.resize(spec.frame_bytes(), 0);
        convert_to_rgb0(
            buf.as_slice(),
            w,
            h,
            stride,
            fmt,
            state.y_invert,
            work_buf,
            spec.width,
            spec.height,
        );
        video::push_frame(latest, work_buf);

        // Pace capture to target FPS so we don't spin the compositor faster than needed.
        if let Some(remaining) = interval.checked_sub(frame_start.elapsed()) {
            let mut left = remaining;
            while !left.is_zero() && !stop() {
                let step = left.min(Duration::from_millis(10));
                std::thread::sleep(step);
                left = left.saturating_sub(step);
            }
        }
    }
    Ok(())
}

/// Convert a Wayland SHM frame (`Xrgb8888`, `Argb8888`, `Xbgr8888`, or
/// `Abgr8888`, optionally Y-inverted) to `dst_w x dst_h` `rgb0` (R, G, B, 0).
/// Uses a fast 1:1 row copy when dimensions match, or nearest-neighbor scale
/// (preserving full frame) when the monitor resolution differs from `VideoSpec`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn convert_to_rgb0(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    src_stride: u32,
    fmt: wl_shm::Format,
    y_invert: bool,
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
) {
    let bgr = matches!(fmt, wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888);
    let stride = src_stride as usize;
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || dst.len() < dw * dh * 4 {
        return;
    }

    if sw == dw && sh == dh {
        for dy in 0..dh {
            let sy = if y_invert { sh - 1 - dy } else { dy };
            let src_row_off = sy * stride;
            let dst_row_off = dy * dw * 4;
            if src_row_off + sw * 4 > src.len() {
                break;
            }
            let srow = &src[src_row_off..src_row_off + sw * 4];
            let drow = &mut dst[dst_row_off..dst_row_off + dw * 4];
            if bgr {
                for (sp, dp) in srow.chunks_exact(4).zip(drow.chunks_exact_mut(4)) {
                    dp[0] = sp[2];
                    dp[1] = sp[1];
                    dp[2] = sp[0];
                    dp[3] = 0;
                }
            } else {
                for (sp, dp) in srow.chunks_exact(4).zip(drow.chunks_exact_mut(4)) {
                    dp[0] = sp[0];
                    dp[1] = sp[1];
                    dp[2] = sp[2];
                    dp[3] = 0;
                }
            }
        }
        return;
    }

    // Scale with precomputed X lookup table for speed (e.g. 3840x2160 -> 1920x1080).
    let x_map: Vec<usize> = (0..dw).map(|dx| (dx * sw / dw) * 4).collect();
    for dy in 0..dh {
        let mut sy = dy * sh / dh;
        if y_invert {
            sy = sh - 1 - sy;
        }
        let src_row_off = sy * stride;
        let dst_row_off = dy * dw * 4;
        if src_row_off + sw * 4 > src.len() {
            break;
        }
        let srow = &src[src_row_off..src_row_off + sw * 4];
        let drow = &mut dst[dst_row_off..dst_row_off + dw * 4];
        if bgr {
            for (dx, &sx_off) in x_map.iter().enumerate() {
                let dp = &mut drow[dx * 4..dx * 4 + 4];
                dp[0] = srow[sx_off + 2];
                dp[1] = srow[sx_off + 1];
                dp[2] = srow[sx_off];
                dp[3] = 0;
            }
        } else {
            for (dx, &sx_off) in x_map.iter().enumerate() {
                let dp = &mut drow[dx * 4..dx * 4 + 4];
                dp[0] = srow[sx_off];
                dp[1] = srow[sx_off + 1];
                dp[2] = srow[sx_off + 2];
                dp[3] = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_xrgb_and_xbgr_1to1_and_y_inverted() {
        // 2x2 XRGB8888 (in memory little-endian: B, G, R, X).
        let src = vec![
            10, 20, 30, 255, 40, 50, 60, 255, // row 0
            70, 80, 90, 255, 100, 110, 120, 255, // row 1
        ];
        let mut dst = vec![0u8; 2 * 2 * 4];
        convert_to_rgb0(&src, 2, 2, 8, wl_shm::Format::Xrgb8888, false, &mut dst, 2, 2);
        assert_eq!(&dst[0..4], &[30, 20, 10, 0]);
        assert_eq!(&dst[4..8], &[60, 50, 40, 0]);
        assert_eq!(&dst[8..12], &[90, 80, 70, 0]);

        convert_to_rgb0(&src, 2, 2, 8, wl_shm::Format::Xrgb8888, true, &mut dst, 2, 2);
        assert_eq!(&dst[0..4], &[90, 80, 70, 0]);
        assert_eq!(&dst[8..12], &[30, 20, 10, 0]);

        convert_to_rgb0(&src, 2, 2, 8, wl_shm::Format::Xbgr8888, false, &mut dst, 2, 2);
        assert_eq!(&dst[0..4], &[10, 20, 30, 0]);
    }

    #[test]
    fn downscales_4x4_to_2x2() {
        // 4x4 XBGR8888 where each quadrant has a distinct color.
        let mut src = vec![0u8; 4 * 4 * 4];
        for y in 0..4 {
            for x in 0..4 {
                let off = (y * 4 + x) * 4;
                src[off] = if x < 2 { 10 } else { 200 };
                src[off + 1] = if y < 2 { 20 } else { 180 };
                src[off + 2] = 50;
                src[off + 3] = 255;
            }
        }
        let mut dst = vec![0u8; 2 * 2 * 4];
        convert_to_rgb0(&src, 4, 4, 16, wl_shm::Format::Xbgr8888, false, &mut dst, 2, 2);
        assert_eq!(&dst[0..4], &[10, 20, 50, 0]);
        assert_eq!(&dst[4..8], &[200, 20, 50, 0]);
        assert_eq!(&dst[8..12], &[10, 180, 50, 0]);
        assert_eq!(&dst[12..16], &[200, 180, 50, 0]);
    }
}

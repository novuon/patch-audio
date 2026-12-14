//! The last hop to a server, made from this process.
//!
//! ffmpeg's command line is readable by every local account
//! (`/proc/<pid>/cmdline`), so a stream key, SRT passphrase or Icecast
//! password must never be on it. ffmpeg codes the stream into a pipe and
//! this relay sends the bytes on through libavformat's own protocols (the
//! same RTMP/RTMPS, SRT and Icecast code ffmpeg would use), opened with the
//! address held only in this process's memory.
//!
//! libavformat is loaded at run time, so one binary works with whichever
//! FFmpeg the system has (4 to 9); without it `available()` is false and the
//! encoder writes to the destination itself.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

const AVIO_FLAG_WRITE: c_int = 2;
const AV_LOG_WARNING: c_int = 24;

#[repr(C)]
struct InterruptCb {
    callback: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
    opaque: *mut c_void,
}

/// The start of `AVIOContext`, unchanged from FFmpeg 1 to 9: only `error`
/// is read (`avio_write` reports nothing itself).
#[repr(C)]
struct AvioHead {
    av_class: *const c_void,
    buffer: *mut u8,
    buffer_size: c_int,
    buf_ptr: *mut u8,
    buf_end: *mut u8,
    opaque: *mut c_void,
    read_packet: *const c_void,
    write_packet: *const c_void,
    seek: *const c_void,
    pos: i64,
    eof_reached: c_int,
    error: c_int,
}

type LogCallback = unsafe extern "C" fn(*mut c_void, c_int, *const c_char, *mut c_void);

struct Lib {
    open2: unsafe extern "C" fn(
        *mut *mut AvioHead,
        *const c_char,
        c_int,
        *const InterruptCb,
        *mut *mut c_void,
    ) -> c_int,
    write: unsafe extern "C" fn(*mut AvioHead, *const u8, c_int),
    flush: unsafe extern "C" fn(*mut AvioHead),
    closep: unsafe extern "C" fn(*mut *mut AvioHead) -> c_int,
    dict_set: unsafe extern "C" fn(*mut *mut c_void, *const c_char, *const c_char, c_int) -> c_int,
    dict_free: unsafe extern "C" fn(*mut *mut c_void),
    strerror: unsafe extern "C" fn(c_int, *mut c_char, usize) -> c_int,
    // `va_list` travels as a pointer on x86_64 and aarch64 alike.
    format_line2: unsafe extern "C" fn(
        *mut c_void,
        c_int,
        *const c_char,
        *mut c_void,
        *mut c_char,
        c_int,
        *mut c_int,
    ) -> c_int,
}

static LIB: OnceLock<Option<Lib>> = OnceLock::new();

/// Where libavformat's warnings and errors go while a relay runs: the
/// encoder's diagnostics, which the UI shows (redacted) and which decide
/// whether a server refused the stream.
static SINK: Mutex<Option<Arc<Mutex<String>>>> = Mutex::new(None);

fn lib() -> Option<&'static Lib> {
    LIB.get_or_init(|| unsafe { load() }).as_ref()
}

/// # Safety
/// `T` must be the C function pointer type of the symbol `name`.
unsafe fn sym<T: Copy>(handle: *mut c_void, name: &CStr) -> Option<T> {
    unsafe {
        let p = libc::dlsym(handle, name.as_ptr());
        if p.is_null() {
            None
        } else {
            Some(std::mem::transmute_copy::<*mut c_void, T>(&p))
        }
    }
}

unsafe fn load() -> Option<Lib> {
    unsafe {
        let names: [&CStr; 7] = [
            c"libavformat.so.63",
            c"libavformat.so.62",
            c"libavformat.so.61",
            c"libavformat.so.60",
            c"libavformat.so.59",
            c"libavformat.so.58",
            c"libavformat.so",
        ];
        let handle = names
            .iter()
            .map(|n| libc::dlopen(n.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL))
            .find(|h| !h.is_null())?;
        // libavutil's functions resolve through libavformat's dependencies.
        let lib = Lib {
            open2: sym(handle, c"avio_open2")?,
            write: sym(handle, c"avio_write")?,
            flush: sym(handle, c"avio_flush")?,
            closep: sym(handle, c"avio_closep")?,
            dict_set: sym(handle, c"av_dict_set")?,
            dict_free: sym(handle, c"av_dict_free")?,
            strerror: sym(handle, c"av_strerror")?,
            format_line2: sym(handle, c"av_log_format_line2")?,
        };
        let network_init: unsafe extern "C" fn() -> c_int = sym(handle, c"avformat_network_init")?;
        let set_callback: unsafe extern "C" fn(LogCallback) = sym(handle, c"av_log_set_callback")?;
        network_init();
        set_callback(on_log);
        Some(lib)
    }
}

unsafe extern "C" fn on_log(avcl: *mut c_void, level: c_int, fmt: *const c_char, vl: *mut c_void) {
    unsafe {
        if level > AV_LOG_WARNING || fmt.is_null() {
            return;
        }
        let Some(lib) = LIB.get().and_then(Option::as_ref) else { return };
        let mut line = [0 as c_char; 1024];
        let mut prefix: c_int = 1;
        (lib.format_line2)(avcl, level, fmt, vl, line.as_mut_ptr(), line.len() as c_int, &mut prefix);
        let text = CStr::from_ptr(line.as_ptr()).to_string_lossy();
        let Ok(sink) = SINK.lock() else { return };
        if let Some(tail) = sink.as_ref()
            && let Ok(mut t) = tail.lock()
        {
            t.push_str(&text);
            if !text.ends_with('\n') {
                t.push('\n');
            }
            crate::daemon::keep_tail(&mut t, 4096);
        }
    }
}

unsafe extern "C" fn interrupted(opaque: *mut c_void) -> c_int {
    // `opaque` is the relay's stop flag, alive while libavformat runs.
    unsafe { (*(opaque as *const AtomicBool)).load(Ordering::Relaxed) as c_int }
}

/// Whether libavformat could be loaded (the relay can run).
pub fn available() -> bool {
    lib().is_some()
}

fn describe(lib: &Lib, err: c_int) -> String {
    let mut buf = [0 as c_char; 256];
    unsafe {
        if (lib.strerror)(err, buf.as_mut_ptr(), buf.len()) < 0 {
            return format!("error {err}");
        }
        CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
    }
}

/// How the relay reaches its destination: the full address (credentials
/// included) and protocol options, both kept off every command line.
pub struct Target {
    pub url: String,
    pub options: Vec<(String, String)>,
    /// Send each read on at once (RTMP, Icecast). SRT keeps whole
    /// 1316-byte messages: libavformat sends them as its buffer fills.
    pub flush_each: bool,
}

/// What a relay reports back while it runs.
pub struct Progress {
    /// Called with the bytes handed to the server so far.
    pub sent: Box<dyn FnMut(u64) + Send>,
    /// Diagnostics, shared with the encoder's own stderr.
    pub tail: Arc<Mutex<String>>,
    /// Set to stop a connect or a write that is waiting on the network.
    pub stop: Arc<AtomicBool>,
    /// Set by the relay when it failed, before it lets go of the encoder:
    /// what the encoder says after that (a broken pipe) is only the
    /// consequence, and must not hide the reason (a 401).
    pub failed: Arc<AtomicBool>,
}

/// Open `target`, then copy `input` (the encoder's stdout) to it until the
/// encoder ends. On a failure this returns, dropping `input`, so the
/// encoder stops on a broken pipe and the daemon's retry logic takes over;
/// the reason is in the tail (as `display` plus libavformat's words).
pub fn run(target: Target, display: &str, mut input: impl Read, mut progress: Progress) {
    let Some(lib) = lib() else { return };
    *SINK.lock().unwrap_or_else(|e| e.into_inner()) = Some(progress.tail.clone());
    let fail = |why: String| {
        if let Ok(mut t) = progress.tail.lock() {
            t.push_str(&format!("{display}: {why}\n"));
        }
        progress.failed.store(true, Ordering::Relaxed);
    };
    let Ok(url) = CString::new(target.url) else {
        fail("the address has a NUL character".into());
        return;
    };
    let mut dict: *mut c_void = std::ptr::null_mut();
    for (k, v) in &target.options {
        let (Ok(k), Ok(v)) = (CString::new(k.as_str()), CString::new(v.as_str())) else { continue };
        unsafe { (lib.dict_set)(&mut dict, k.as_ptr(), v.as_ptr(), 0) };
    }
    let cb = InterruptCb {
        callback: Some(interrupted),
        opaque: Arc::as_ptr(&progress.stop) as *mut c_void,
    };
    let mut pb: *mut AvioHead = std::ptr::null_mut();
    let opened = unsafe { (lib.open2)(&mut pb, url.as_ptr(), AVIO_FLAG_WRITE, &cb, &mut dict) };
    unsafe { (lib.dict_free)(&mut dict) };
    drop(url);
    if opened < 0 || pb.is_null() {
        if !progress.stop.load(Ordering::Relaxed) {
            fail(describe(lib, opened));
        }
        return;
    }
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = match input.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        unsafe {
            (lib.write)(pb, buf.as_ptr(), n as c_int);
            if target.flush_each {
                (lib.flush)(pb);
            }
        }
        let err = unsafe { (*pb).error };
        if err < 0 {
            if !progress.stop.load(Ordering::Relaxed) {
                fail(describe(lib, err));
            }
            unsafe { (lib.closep)(&mut pb) };
            return;
        }
        total += n as u64;
        (progress.sent)(total);
        if progress.stop.load(Ordering::Relaxed) {
            break;
        }
    }
    unsafe {
        (lib.flush)(pb);
        (lib.closep)(&mut pb);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_the_systems_libavformat() {
        // Every machine that builds Patch has FFmpeg, and with it libavformat.
        assert!(available());
    }

    #[test]
    fn a_refused_connection_is_reported_without_the_address() {
        // Nothing listens on port 9 of localhost.
        let tail = Arc::new(Mutex::new(String::new()));
        let sent = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let s = sent.clone();
        run(
            Target {
                url: "icecast://source:hunter22@127.0.0.1:9/live".into(),
                options: vec![("content_type".into(), "audio/mpeg".into())],
                flush_each: true,
            },
            "source@127.0.0.1:9/live",
            std::io::empty(),
            Progress {
                sent: Box::new(move |n| s.store(n, Ordering::Relaxed)),
                tail: tail.clone(),
                stop: Arc::new(AtomicBool::new(false)),
                failed: Arc::new(AtomicBool::new(false)),
            },
        );
        let t = tail.lock().unwrap().clone();
        assert!(t.contains("source@127.0.0.1:9/live:"), "{t}");
        assert_eq!(sent.load(Ordering::Relaxed), 0);
    }
}

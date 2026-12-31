//! The macOS file event stream (FSEvents), folder level. The stream names the folders whose entries changed, so a
//! repeat pass reads those and stats no other folder (`docs/rust.md`, "the file event stream").

use std::ffi::{c_void, CString};
use std::os::raw::c_char;
use std::sync::{Arc, Mutex};

/// Event flag: the kernel dropped events, so the subtree named must be walked in full.
pub const MUST_SCAN_SUB_DIRS: u32 = 0x01;
/// Start from now, with no replay.
pub const SINCE_NOW: u64 = u64::MAX;

const UTF8: u32 = 0x0800_0100;
const NO_DEFER: u32 = 0x02;
/// `kFSEventStreamCreateFlagFileEvents`: name each file that changed, not only its folder.
const FILE_EVENTS: u32 = 0x10;
/// `kFSEventStreamCreateFlagWatchRoot`: say when a watched path, or a folder above it, is moved or removed.
const WATCH_ROOT: u32 = 0x04;

/// One folder the stream named.
pub struct Event<'a> {
    pub path: &'a str,
    pub flags: u32,
    pub id: u64,
}

type Handler = Box<dyn FnMut(&[Event]) + Send>;
type Shared = Mutex<Handler>;
type Callback =
    extern "C" fn(*const c_void, *mut c_void, usize, *mut c_void, *const u32, *const u64);

#[repr(C)]
struct StreamContext {
    version: isize,
    info: *mut c_void,
    retain: extern "C" fn(*const c_void) -> *const c_void,
    release: extern "C" fn(*const c_void),
    copy_description: *const c_void,
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFTypeArrayCallBacks: u8;
    fn CFStringCreateWithCString(alloc: *const c_void, s: *const c_char, enc: u32)
        -> *const c_void;
    fn CFArrayCreate(
        alloc: *const c_void,
        vals: *const *const c_void,
        n: isize,
        cb: *const u8,
    ) -> *const c_void;
    fn CFRelease(cf: *const c_void);
    fn CFUUIDGetUUIDBytes(uuid: *const c_void) -> UuidBytes;
}

/// `CFUUIDBytes`: 16 bytes, returned by value.
#[repr(C)]
struct UuidBytes([u8; 16]);

#[link(name = "CoreServices", kind = "framework")]
extern "C" {
    fn FSEventStreamCreate(
        alloc: *const c_void,
        cb: Callback,
        ctx: *mut StreamContext,
        paths: *const c_void,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> *mut c_void;
    fn FSEventStreamSetDispatchQueue(stream: *mut c_void, queue: *mut c_void);
    fn FSEventStreamStart(stream: *mut c_void) -> u8;
    fn FSEventStreamStop(stream: *mut c_void);
    fn FSEventStreamInvalidate(stream: *mut c_void);
    fn FSEventStreamRelease(stream: *mut c_void);
    fn FSEventStreamGetLatestEventId(stream: *mut c_void) -> u64;
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
    fn dispatch_release(obj: *mut c_void);
    fn FSEventsGetCurrentEventId() -> u64;
    fn FSEventsCopyUUIDForDevice(dev: i32) -> *const c_void;
}

/// The newest event id of the whole system.
pub fn current_event_id() -> u64 {
    // SAFETY: takes no argument and reads no memory of ours.
    unsafe { FSEventsGetCurrentEventId() }
}

/// The UUID of the event history kept on the device `dev` (`st_dev`). `None` when the device keeps none, and then no
/// stored event id may be replayed on it (FSEvents.h, `FSEventsCopyUUIDForDevice`).
pub fn database_uuid(dev: i32) -> Option<[u8; 16]> {
    // SAFETY: the call takes a number; a non-null result is ours to release (Copy rule), after its bytes are copied.
    unsafe {
        let uuid = FSEventsCopyUUIDForDevice(dev);
        if uuid.is_null() {
            return None;
        }
        let bytes = CFUUIDGetUUIDBytes(uuid);
        CFRelease(uuid);
        Some(bytes.0)
    }
}

/// The stream holds one reference to the handler; these two keep it alive until the stream is released, so a
/// callback that is running while the stream is dropped never reads freed memory.
extern "C" fn retain(info: *const c_void) -> *const c_void {
    // SAFETY: `info` is the pointer `Arc::into_raw` gave in `Stream::start`, and a reference is still held.
    unsafe { Arc::increment_strong_count(info as *const Shared) };
    info
}

extern "C" fn release(info: *const c_void) {
    // SAFETY: as above; this gives back one reference taken by `retain` or by `start`.
    unsafe { Arc::decrement_strong_count(info as *const Shared) };
}

extern "C" fn on_events(
    _stream: *const c_void,
    info: *mut c_void,
    n: usize,
    paths: *mut c_void,
    flags: *const u32,
    ids: *const u64,
) {
    // SAFETY: without the CFTypes flag the stream hands over `n` NUL-ended path strings, `n` flags and `n` ids, all
    // live for this call; `info` is the handler pointer of `start`, kept alive by `retain`.
    let (paths, flags, ids, handler) = unsafe {
        (
            std::slice::from_raw_parts(paths as *const *const c_char, n),
            std::slice::from_raw_parts(flags, n),
            std::slice::from_raw_parts(ids, n),
            &*(info as *const Shared),
        )
    };
    let events = decode(paths, flags, ids);
    if let Ok(mut h) = handler.lock() {
        h(&events);
    }
}

fn decode<'a>(paths: &[*const c_char], flags: &[u32], ids: &[u64]) -> Vec<Event<'a>> {
    let mut out = Vec::with_capacity(paths.len());
    for i in 0..paths.len() {
        // SAFETY: each pointer is a NUL-ended string that lives as long as the callback.
        let bytes = unsafe { std::ffi::CStr::from_ptr(paths[i]) }.to_bytes();
        if let Ok(path) = std::str::from_utf8(bytes) {
            out.push(Event {
                path,
                flags: flags[i],
                id: ids[i],
            });
        }
    }
    out
}

/// A running stream. Dropping it stops the stream.
pub struct Stream {
    stream: *mut c_void,
    queue: *mut c_void,
}

// SAFETY: the pointers are used only by `latest_id` and `drop`, which FSEvents allows from any thread.
unsafe impl Send for Stream {}

impl Stream {
    /// Listens to `root` and everything under it. `since` is `SINCE_NOW` or an event id kept from an earlier run
    /// (the stream replays what happened meanwhile). `latency` is the seconds the stream waits to batch events.
    /// `handler` runs on a private queue, one batch at a time. `None` when the stream cannot start.
    /// With `files`, the stream also names each file that changed (flags with the file bit), at the cost of more events.
    pub fn start(
        root: &str,
        since: u64,
        latency: f64,
        files: bool,
        handler: Handler,
    ) -> Option<Stream> {
        let flags = NO_DEFER | if files { FILE_EVENTS } else { 0 };
        Stream::open(&[root], since, latency, flags, handler)
    }

    /// One folder level stream over all of `roots` that replays the history since the event id `since`: the handler gets
    /// the folders that changed, then one event with the flag `HistoryDone`. It also says when a root was moved.
    pub fn replay(roots: &[&str], since: u64, latency: f64, handler: Handler) -> Option<Stream> {
        Stream::open(roots, since, latency, NO_DEFER | WATCH_ROOT, handler)
    }

    fn open(
        roots: &[&str],
        since: u64,
        latency: f64,
        flags: u32,
        handler: Handler,
    ) -> Option<Stream> {
        let c: Vec<CString> = roots
            .iter()
            .map(|r| CString::new(*r))
            .collect::<Result<_, _>>()
            .ok()?;
        let info = Arc::into_raw(Arc::new(Mutex::new(handler))) as *mut c_void;
        let mut ctx = StreamContext {
            version: 0,
            info,
            retain,
            release,
            copy_description: std::ptr::null(),
        };
        // SAFETY: plain CoreFoundation and FSEvents calls. The path strings and array are released after the stream
        // copies them; the stream owns the reference to `info` that `into_raw` made, and gives it back through
        // `release` when it is released; the queue is released in `drop`.
        unsafe {
            let s: Vec<*const c_void> = c
                .iter()
                .map(|c| CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8))
                .collect();
            let n = s.len() as isize;
            let arr = CFArrayCreate(std::ptr::null(), s.as_ptr(), n, &kCFTypeArrayCallBacks);
            let stream = FSEventStreamCreate(
                std::ptr::null(),
                on_events,
                &mut ctx,
                arr,
                since,
                latency,
                flags,
            );
            CFRelease(arr);
            for s in s {
                CFRelease(s);
            }
            if stream.is_null() {
                release(info);
                return None;
            }
            // The stream took its own reference in `retain`; give back the one `into_raw` made.
            release(info);
            let queue = dispatch_queue_create(c"swarmjanitor.fsevents".as_ptr(), std::ptr::null());
            FSEventStreamSetDispatchQueue(stream, queue);
            if FSEventStreamStart(stream) == 0 {
                FSEventStreamInvalidate(stream);
                FSEventStreamRelease(stream);
                dispatch_release(queue);
                return None;
            }
            Some(Stream { stream, queue })
        }
    }

    /// The newest event id the stream has seen: keep it, and pass it as `since` after a restart.
    pub fn latest_id(&self) -> u64 {
        // SAFETY: `stream` is live until `drop`.
        unsafe { FSEventStreamGetLatestEventId(self.stream) }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: stop, invalidate and release in the order the API asks; each is called once on a live stream.
        unsafe {
            FSEventStreamStop(self.stream);
            FSEventStreamInvalidate(self.stream);
            FSEventStreamRelease(self.stream);
            dispatch_release(self.queue);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn decodes_a_captured_batch() {
        let a = CString::new("/t/a").unwrap();
        let b = CString::new("/t/b").unwrap();
        let paths = [a.as_ptr(), b.as_ptr()];
        let ev = decode(&paths, &[0, MUST_SCAN_SUB_DIRS], &[7, 9]);
        assert_eq!(ev.len(), 2);
        assert_eq!((ev[0].path, ev[0].id), ("/t/a", 7));
        assert_eq!((ev[1].flags, ev[1].id), (MUST_SCAN_SUB_DIRS, 9));
    }
}

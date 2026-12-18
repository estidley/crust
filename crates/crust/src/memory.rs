//! Responds when Windows reports low physical memory by trimming Crust's
//! working set, working alongside Chromium's Memory Saver and urgent tab
//! discarding policies.

use std::ffi::c_void;
use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};

type Handle = *mut c_void;

const LOW_MEMORY_RESOURCE_NOTIFICATION: i32 = 0;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 0x0000_0102;
const POLL_INTERVAL_MS: u32 = 5_000;
/// Trim working set when system memory load reaches or exceeds this percent.
const HIGH_MEMORY_LOAD_PERCENT: u32 = 88;
const CURRENT_PROCESS: Handle = (-1isize) as Handle;
const TRIM_ALL: usize = usize::MAX;

#[repr(C)]
struct MemoryStatusEx {
    length: u32,
    memory_load: u32,
    total_phys: u64,
    avail_phys: u64,
    total_page_file: u64,
    avail_page_file: u64,
    total_virtual: u64,
    avail_virtual: u64,
    avail_extended_virtual: u64,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMemoryResourceNotification(notification_type: i32) -> Handle;
    fn CreateEventW(
        attributes: *const c_void,
        manual_reset: i32,
        initial_state: i32,
        name: *const u16,
    ) -> Handle;
    fn SetEvent(handle: Handle) -> i32;
    fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
    fn WaitForMultipleObjects(
        count: u32,
        handles: *const Handle,
        wait_all: i32,
        milliseconds: u32,
    ) -> u32;
    fn CloseHandle(handle: Handle) -> i32;
    fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
    fn SetProcessWorkingSetSizeEx(
        process: Handle,
        min_working_set: usize,
        max_working_set: usize,
        flags: u32,
    ) -> i32;
}

static RUNNING: AtomicBool = AtomicBool::new(false);
static STOP_EVENT: AtomicUsize = AtomicUsize::new(0);
static MONITOR: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

/// Starts the background Windows low-memory monitor for the browser process.
pub fn start_monitor() {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let stop = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
    if stop.is_null() {
        RUNNING.store(false, Ordering::SeqCst);
        return;
    }
    STOP_EVENT.store(stop as usize, Ordering::SeqCst);

    if let Ok(handle) = thread::Builder::new()
        .name("crust-memory".into())
        .spawn(monitor_loop)
        && let Ok(mut slot) = MONITOR.lock()
    {
        *slot = Some(handle);
    } else {
        RUNNING.store(false, Ordering::SeqCst);
        let raw = STOP_EVENT.swap(0, Ordering::SeqCst) as Handle;
        if !raw.is_null() {
            unsafe {
                CloseHandle(raw);
            }
        }
    }
}

/// Stops the low-memory monitor immediately before Chromium shuts down.
pub fn stop_monitor() {
    RUNNING.store(false, Ordering::SeqCst);
    let stop = STOP_EVENT.load(Ordering::SeqCst) as Handle;
    if !stop.is_null() {
        unsafe {
            SetEvent(stop);
        }
    }
    if let Ok(mut slot) = MONITOR.lock()
        && let Some(handle) = slot.take()
    {
        let _ = handle.join();
    }
    let raw = STOP_EVENT.swap(0, Ordering::SeqCst) as Handle;
    if !raw.is_null() {
        unsafe {
            CloseHandle(raw);
        }
    }
}

/// Asks Windows to trim unused pages from this process's working set.
pub fn trim_working_set() {
    unsafe {
        let _ = SetProcessWorkingSetSizeEx(CURRENT_PROCESS, TRIM_ALL, TRIM_ALL, 0);
    }
}

fn system_memory_load() -> Option<u32> {
    let mut status = MemoryStatusEx {
        length: u32::try_from(size_of::<MemoryStatusEx>()).ok()?,
        memory_load: 0,
        total_phys: 0,
        avail_phys: 0,
        total_page_file: 0,
        avail_page_file: 0,
        total_virtual: 0,
        avail_virtual: 0,
        avail_extended_virtual: 0,
    };
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0).then_some(status.memory_load)
}

fn monitor_loop() {
    let stop = STOP_EVENT.load(Ordering::SeqCst) as Handle;
    let notif = unsafe { CreateMemoryResourceNotification(LOW_MEMORY_RESOURCE_NOTIFICATION) };

    while RUNNING.load(Ordering::Relaxed) {
        let low = if !notif.is_null() {
            let handles = [stop, notif];
            match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, POLL_INTERVAL_MS) } {
                WAIT_OBJECT_0 => break,
                r if r == WAIT_OBJECT_0 + 1 => true,
                WAIT_TIMEOUT => system_memory_load().is_some_and(|p| p >= HIGH_MEMORY_LOAD_PERCENT),
                _ => break,
            }
        } else {
            match unsafe { WaitForSingleObject(stop, POLL_INTERVAL_MS) } {
                WAIT_OBJECT_0 => break,
                WAIT_TIMEOUT => system_memory_load().is_some_and(|p| p >= HIGH_MEMORY_LOAD_PERCENT),
                _ => break,
            }
        };

        if !RUNNING.load(Ordering::Relaxed) {
            break;
        }
        if low {
            trim_working_set();
            // Back off briefly while Windows reclaims memory (wakes immediately on stop).
            if unsafe { WaitForSingleObject(stop, 3_000) } == WAIT_OBJECT_0 {
                break;
            }
        }
    }

    if !notif.is_null() {
        unsafe {
            CloseHandle(notif);
        }
    }
}

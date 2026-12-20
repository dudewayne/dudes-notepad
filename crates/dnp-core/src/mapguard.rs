//! Keeps a file truncated by another program from crashing dnp.
//!
//! Reading a memory-mapped page that lies past a file's new end raises
//! SIGBUS. The handler installed here checks whether the faulting address
//! belongs to one of our mappings; if so it maps a zero-filled page over
//! it, marks the mapping as damaged and lets the read continue. The lost
//! text then reads as NUL bytes instead of killing the process. Faults
//! anywhere else go to the previously installed handler (Rust's own, for
//! stack overflows), exactly as before.
//!
//! Replacing a page under live references is the same kind of change as
//! another process rewriting the mapped file, which a shared mapping
//! already has to live with.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Once, OnceLock};

const SLOTS: usize = 4096;
/// Marks a slot that is being filled in.
const RESERVED: usize = usize::MAX;

struct Slot {
    start: AtomicUsize,
    /// 0 = free.
    len: AtomicUsize,
    hit: AtomicBool,
}

static TABLE: [Slot; SLOTS] = [const {
    Slot {
        start: AtomicUsize::new(0),
        len: AtomicUsize::new(0),
        hit: AtomicBool::new(false),
    }
}; SLOTS];
static PAGE: AtomicUsize = AtomicUsize::new(4096);
/// Handler that was installed before ours.
static PREVIOUS: OnceLock<libc::sigaction> = OnceLock::new();

fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let page = libc::sysconf(libc::_SC_PAGESIZE);
        if page > 0 {
            PAGE.store(page as usize, Ordering::Relaxed);
        }
        let mut new: libc::sigaction = std::mem::zeroed();
        new.sa_sigaction = handler as *const () as usize;
        new.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
        libc::sigemptyset(&mut new.sa_mask);
        let mut old: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(libc::SIGBUS, &new, &mut old) == 0 {
            let _ = PREVIOUS.set(old);
        }
    });
}

extern "C" fn handler(sig: libc::c_int, info: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
    // Only async-signal-safe work here: atomics, mmap, sigaction.
    let addr = unsafe { (*info).si_addr() } as usize;
    for slot in &TABLE {
        let len = slot.len.load(Ordering::Acquire);
        if len == 0 || len == RESERVED {
            continue;
        }
        let start = slot.start.load(Ordering::Acquire);
        if addr >= start && addr < start + len {
            let page = PAGE.load(Ordering::Relaxed);
            let at = addr & !(page - 1);
            let r = unsafe {
                libc::mmap(
                    at as *mut libc::c_void,
                    page,
                    libc::PROT_READ,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED,
                    -1,
                    0,
                )
            };
            if r != libc::MAP_FAILED {
                slot.hit.store(true, Ordering::Release);
                return; // the read is retried and now sees zeros
            }
        }
    }
    unsafe { chain(sig, info, ctx) }
}

/// Passes a fault that is not ours to the previous handler, or restores
/// the default action (the retried access then terminates the process).
unsafe fn chain(sig: libc::c_int, info: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
    unsafe {
        if let Some(prev) = PREVIOUS.get() {
            let h = prev.sa_sigaction;
            if h != libc::SIG_DFL && h != libc::SIG_IGN {
                if prev.sa_flags & libc::SA_SIGINFO != 0 {
                    let f: extern "C" fn(libc::c_int, *mut libc::siginfo_t, *mut libc::c_void) =
                        std::mem::transmute(h);
                    return f(sig, info, ctx);
                }
                let f: extern "C" fn(libc::c_int) = std::mem::transmute(h);
                return f(sig);
            }
        }
        let mut dfl: libc::sigaction = std::mem::zeroed();
        dfl.sa_sigaction = libc::SIG_DFL;
        libc::sigaction(libc::SIGBUS, &dfl, std::ptr::null_mut());
    }
}

/// A registered mapping; unregisters on drop (drop it before unmapping).
pub struct Guard(usize);

impl Guard {
    /// Protects `len` bytes at `ptr`. `None` if all slots are taken.
    pub fn new(ptr: *const u8, len: usize) -> Option<Self> {
        if len == 0 {
            return None;
        }
        install();
        for (i, slot) in TABLE.iter().enumerate() {
            if slot
                .len
                .compare_exchange(0, RESERVED, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                slot.hit.store(false, Ordering::Relaxed);
                slot.start.store(ptr as usize, Ordering::Release);
                slot.len.store(len, Ordering::Release);
                return Some(Guard(i));
            }
        }
        None
    }

    /// Whether a page was lost because the file got shorter.
    pub fn was_hit(&self) -> bool {
        TABLE[self.0].hit.load(Ordering::Acquire)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let slot = &TABLE[self.0];
        slot.len.store(RESERVED, Ordering::Release);
        slot.start.store(0, Ordering::Release);
        slot.len.store(0, Ordering::Release);
    }
}

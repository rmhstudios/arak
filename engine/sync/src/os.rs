//! Sleeping on a number in shared memory until someone changes it.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slept {
    /// Woken, or the number was already different, or interrupted.
    Woken,
    TimedOut,
}

pub use system::{sleep, wake};

#[cfg(not(test))]
unsafe extern "C" {
    pub fn abort() -> !;
}

/// What macOS has for this. Not documented by Apple, but its own C++ library
/// is built on it, and msync already was.
#[cfg(target_vendor = "apple")]
mod system {
    use super::Slept;
    use core::ffi::c_void;
    use core::sync::atomic::AtomicU32;

    /// UL_COMPARE_AND_WAIT_SHARED | ULF_NO_ERRNO
    const SHARED: u32 = 3 | 0x0100_0000;
    const WAKE_ALL: u32 = 0x100;
    const ETIMEDOUT: i32 = 60;

    unsafe extern "C" {
        fn __ulock_wait2(operation: u32, at: *mut c_void, value: u64, ns: u64, value2: u64) -> i32;
        fn __ulock_wake(operation: u32, at: *mut c_void, value: u64) -> i32;
    }

    pub fn sleep(at: &AtomicU32, value: u32, timeout: Option<u64>) -> Slept {
        let ns = timeout.unwrap_or(0);
        // SAFETY: the kernel only reads the number.
        let r = unsafe { __ulock_wait2(SHARED, at.as_ptr().cast(), value.into(), ns, 0) };
        if r == -ETIMEDOUT {
            Slept::TimedOut
        } else {
            Slept::Woken
        }
    }

    /// Whether anyone was asleep there.
    pub fn wake(at: &AtomicU32, all: bool) -> bool {
        let all = if all { WAKE_ALL } else { 0 };
        // SAFETY: only the address matters.
        unsafe { __ulock_wake(SHARED | all, at.as_ptr().cast(), 0) >= 0 }
    }
}

/// Linux's, for the tests.
#[cfg(target_os = "linux")]
mod system {
    use super::Slept;
    use core::ffi::{c_int, c_long};
    use core::ptr::null;
    use core::sync::atomic::AtomicU32;

    #[cfg(target_arch = "x86_64")]
    const FUTEX: c_long = 202;
    #[cfg(target_arch = "aarch64")]
    const FUTEX: c_long = 98;
    const WAIT: c_int = 0;
    const WAKE: c_int = 1;
    const ETIMEDOUT: c_int = 110;

    unsafe extern "C" {
        fn syscall(number: c_long, ...) -> c_long;
        fn __errno_location() -> *mut c_int;
    }

    pub fn sleep(at: &AtomicU32, value: u32, timeout: Option<u64>) -> Slept {
        let time = timeout.map(|ns| [ns / 1_000_000_000, ns % 1_000_000_000]);
        let time = time.as_ref().map_or(null(), |t| t.as_ptr());
        // SAFETY: a futex wait as the manual has it.
        let r = unsafe { syscall(FUTEX, at.as_ptr(), WAIT, value, time) };
        // SAFETY: errno of this thread.
        if r == -1 && unsafe { *__errno_location() } == ETIMEDOUT {
            Slept::TimedOut
        } else {
            Slept::Woken
        }
    }

    /// Whether anyone was asleep there.
    pub fn wake(at: &AtomicU32, all: bool) -> bool {
        // SAFETY: as above.
        unsafe { syscall(FUTEX, at.as_ptr(), WAKE, if all { c_int::MAX } else { 1 }) > 0 }
    }
}

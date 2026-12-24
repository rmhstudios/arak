//! A Windows program that times what games' threads do to each other: signal,
//! wait and take turns. Prints nanoseconds per operation, the best of several
//! rounds, since everything else on the machine only ever makes it slower.
//!
//!     arak-bench              everything, as "name nanoseconds" lines
//!     arak-bench child A B    the other half of the two-process test

#[cfg(windows)]
mod windows {
    use std::ffi::{CString, c_void};
    use std::time::{Duration, Instant};

    type Handle = *mut c_void;
    const FOREVER: u32 = u32::MAX;
    const ROUND: Duration = Duration::from_millis(100);

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateEventA(security: *const c_void, manual: i32, set: i32, name: *const i8) -> Handle;
        fn CreateSemaphoreA(security: *const c_void, n: i32, max: i32, name: *const i8) -> Handle;
        fn CreateMutexA(security: *const c_void, owned: i32, name: *const i8) -> Handle;
        fn SetEvent(event: Handle) -> i32;
        fn ResetEvent(event: Handle) -> i32;
        fn ReleaseSemaphore(semaphore: Handle, n: i32, before: *mut i32) -> i32;
        fn ReleaseMutex(mutex: Handle) -> i32;
        fn WaitForSingleObject(handle: Handle, ms: u32) -> u32;
        fn WaitForSingleObjectEx(handle: Handle, ms: u32, alertable: i32) -> u32;
        fn WaitForMultipleObjects(n: u32, handles: *const Handle, all: i32, ms: u32) -> u32;
    }

    #[derive(Clone, Copy)]
    struct H(Handle);
    // SAFETY: a handle is a number.
    unsafe impl Send for H {}
    // SAFETY: as above.
    unsafe impl Sync for H {}

    fn event() -> H {
        // SAFETY: no pointers to anything.
        H(unsafe { CreateEventA(std::ptr::null(), 0, 0, std::ptr::null()) })
    }
    fn named(name: &str) -> H {
        let name = CString::new(name).unwrap();
        // SAFETY: the name lives through the call.
        H(unsafe { CreateEventA(std::ptr::null(), 0, 0, name.as_ptr()) })
    }
    fn semaphore() -> H {
        // SAFETY: no pointers to anything.
        H(unsafe { CreateSemaphoreA(std::ptr::null(), 0, i32::MAX, std::ptr::null()) })
    }
    fn set(h: H) {
        // SAFETY: a live handle, here and below.
        assert_ne!(unsafe { SetEvent(h.0) }, 0);
    }
    fn release(h: H, n: i32) {
        assert_ne!(unsafe { ReleaseSemaphore(h.0, n, std::ptr::null_mut()) }, 0);
    }
    fn wait(h: H) {
        assert_eq!(unsafe { WaitForSingleObject(h.0, FOREVER) }, 0);
    }
    fn wait_alertable(h: H) {
        assert_eq!(unsafe { WaitForSingleObjectEx(h.0, FOREVER, 1) }, 0);
    }
    fn wait_any(hs: &[H]) -> u32 {
        let r = unsafe { WaitForMultipleObjects(hs.len() as u32, hs.as_ptr().cast(), 0, FOREVER) };
        assert!(r < hs.len() as u32, "wait failed: {r:#x}");
        r
    }

    /// Runs `body(n)` in rounds of a tenth of a second and prints the time of
    /// one operation.
    fn report(name: &str, mut body: impl FnMut(u32)) {
        let mut time = |n| {
            let start = Instant::now();
            body(n);
            start.elapsed()
        };
        let mut n = 8;
        let mut took = time(n);
        while took < ROUND / 4 {
            n *= 4;
            took = time(n);
        }
        n = (f64::from(n) * ROUND.as_secs_f64() / took.as_secs_f64()) as u32 + 1;
        let best = (0..7).map(|_| time(n)).min().unwrap();
        println!("{name:28} {:9.0}", best.as_nanos() as f64 / f64::from(n));
    }

    /// Two threads take turns; `wait` is how both wait for their event.
    fn turns(name: &str, wait: impl Fn(H) + Send + Sync) {
        let (a, b) = (event(), event());
        report(name, |n| {
            std::thread::scope(|s| {
                s.spawn(|| {
                    for _ in 0..n {
                        wait(a);
                        set(b);
                    }
                });
                for _ in 0..n {
                    set(a);
                    wait(b);
                }
            });
        });
    }

    /// One thread hands out jobs to a pool that also listens for "stop".
    fn pool(name: &str, workers: usize, jobs: u32) {
        let (work, done) = (semaphore(), semaphore());
        // SAFETY: no pointers to anything.
        let stop = H(unsafe { CreateEventA(std::ptr::null(), 1, 0, std::ptr::null()) });
        std::thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(move || {
                    while wait_any(&[work, stop]) == 0 {
                        release(done, 1);
                    }
                });
            }
            report(name, |n| {
                for _ in 0..n {
                    release(work, jobs as i32);
                    for _ in 0..jobs {
                        wait(done);
                    }
                }
            });
            set(stop);
        });
    }

    pub fn main() {
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        if let [_, a, b] = &arguments[..] {
            let (a, b) = (named(a), named(b));
            loop {
                wait(a);
                set(b);
            }
        }

        let e = event();
        report("set and reset, nobody waits", |n| {
            for _ in 0..n {
                set(e);
                unsafe { ResetEvent(e.0) };
            }
        });
        report("set and take", |n| {
            for _ in 0..n {
                set(e);
                wait(e);
            }
        });
        // SAFETY: no pointers to anything.
        let mutex = H(unsafe { CreateMutexA(std::ptr::null(), 0, std::ptr::null()) });
        report("lock and unlock", |n| {
            for _ in 0..n {
                wait(mutex);
                unsafe { ReleaseMutex(mutex.0) };
            }
        });

        turns("turns", wait);
        turns("turns, alertable", wait_alertable);
        let idle = [event(), event(), event()];
        turns("turns, 1 of 4", move |h| {
            assert_eq!(wait_any(&[idle[0], idle[1], idle[2], h]), 3);
        });

        let names = ["a", "b"].map(|n| format!("arak-bench-{}-{n}", std::process::id()));
        let (a, b) = (named(&names[0]), named(&names[1]));
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("child")
            .args(&names)
            .spawn()
            .unwrap();
        report("turns, two processes", |n| {
            for _ in 0..n {
                set(a);
                wait(b);
            }
        });
        child.kill().unwrap();
        child.wait().unwrap();

        pool("pool of 4, 1 job", 4, 1);
        pool("pool of 4, 4 jobs", 4, 4);
        pool("pool of 12, 12 jobs", 12, 12);
    }
}

#[cfg(windows)]
fn main() {
    windows::main();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This is a Windows program: build it for x86_64-pc-windows-gnu.");
}

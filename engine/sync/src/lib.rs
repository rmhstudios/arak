//! How the engine's threads wait for each other.
//!
//! Wine's msync keeps the state of every event, semaphore and mutex in memory
//! that all processes share, so taking one that is free needs no system call.
//! Waiting for *several* at once did not get that treatment: the thread told
//! the wineserver what it waits for, whoever signalled one of the objects told
//! the wineserver too, and the wineserver woke the thread. That is three
//! messages and two more thread switches for each wake-up, and since Windows
//! counts "one object, and let callbacks interrupt me" as several, games do it
//! all the time.
//!
//! Here the waiting threads are listed in shared memory next to the objects, so
//! whoever signals wakes them directly. The wineserver is only needed for an
//! object with more waiting threads than its list holds.
//!
//! # Why no wake-up is lost
//!
//! A thread that waits writes its name in the list, then looks at the object. A
//! thread that signals changes the object, then reads the list. All four are
//! sequentially consistent, so at least one of the two sees the other.
//!
//! An event, a mutex or one count of a semaphore is of use to one thread, so
//! only one is woken for it: waking a whole pool for one job costs more than the
//! job. That thread may not take it, because it got something else or ran out of
//! time in the same moment. So every thread that was in a list looks at the
//! objects again after leaving it, and passes the wake-up on for each it does
//! not take (`pass_on`). A thread that is awake already is never counted as the
//! one woken, and neither is one that was killed.
//!
//! # Why a killed process does no harm
//!
//! There are no locks to leave behind. A name nobody removed costs one spare
//! wake-up per signal until the object is gone, and every waiter copes with a
//! wake-up that was not for it.

#![cfg_attr(not(test), no_std)]

mod os;

use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

/// Wine's shared state of one object. msync.c has the same.
#[repr(C, align(16))]
pub struct Object {
    /// Event: signalled. Semaphore: count. Mutex: owner, or `ABANDONED`.
    state: AtomicU32,
    _second: AtomicU32,
    kind: u16,
    _references: u16,
    _server_waiters: AtomicU32,
}
const _: () = assert!(size_of::<Object>() == 16);

const SEMAPHORE: u16 = 1;
const AUTO_EVENT: u16 = 2;
const MUTEX: u16 = 4;
const AUTO_SERVER: u16 = 5;
const ABANDONED: u32 = !0;

impl Object {
    fn free_for(&self, thread: u32) -> bool {
        let state = self.state.load(SeqCst);
        if self.kind == MUTEX {
            state == 0 || state == ABANDONED || state == thread
        } else {
            state != 0
        }
    }

    /// How many threads can do something with it as it is now. `None` is all.
    fn serves(&self) -> Option<u32> {
        match self.kind {
            SEMAPHORE => Some(self.state.load(SeqCst)),
            AUTO_EVENT | AUTO_SERVER | MUTEX => Some(self.free_for(0).into()),
            _ => None,
        }
    }
}

const PLACES: usize = 29;

/// Who waits for one object. As large as a cache line of Apple's processors.
#[repr(C, align(128))]
struct Waiters {
    /// Threads in `threads`, so that signalling an object nobody waits for
    /// reads one number. It can be too high but never too low.
    several: AtomicU32,
    /// Threads asleep on the object itself, waiting for nothing else.
    single: AtomicU32,
    /// Where to look for the next thread to wake, so that each gets its turn.
    next: AtomicU32,
    threads: [AtomicU32; PLACES],
}
const _: () = assert!(size_of::<Waiters>() == 128);

/// The shared memory: a word per thread that it sleeps on, then the lists.
/// XNU can only share an allocation of up to 128 MB in one piece.
#[derive(Clone, Copy)]
pub struct Shared(*const u8);
// SAFETY: the memory lasts as long as the process, and all of it is atomic.
unsafe impl Send for Shared {}
// SAFETY: as above.
unsafe impl Sync for Shared {}

const THREADS: usize = 1 << 24;
const WORDS: usize = THREADS * size_of::<AtomicU32>();
const LISTS: usize = (SIZE - WORDS) / size_of::<Waiters>();
/// Bytes the wineserver has to set aside, zeroed.
pub const SIZE: usize = 128 << 20;

const AWAKE: u32 = 0;
const ASLEEP: u32 = 1;

/// How a wait ended.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// Something may be free now: try to take it again.
    Again = 0,
    TimedOut = 1,
    /// A list is full. Wait through the wineserver instead.
    Full = 2,
}

impl Shared {
    fn word(&self, thread: u32) -> &AtomicU32 {
        let thread = thread as usize % THREADS;
        // SAFETY: inside the memory `new` was promised.
        unsafe { &*self.0.cast::<AtomicU32>().add(thread) }
    }

    fn waiters(&self, object: u32) -> Option<&Waiters> {
        let object = object as usize;
        // SAFETY: as above, and WORDS is a multiple of the alignment.
        (object < LISTS).then(|| unsafe { &*self.0.add(WORDS).cast::<Waiters>().add(object) })
    }

    fn enlist(&self, object: u32, thread: u32) -> bool {
        let Some(waiters) = self.waiters(object) else {
            return false;
        };
        waiters.several.fetch_add(1, SeqCst);
        // Threads start at different places so they seldom want the same one.
        let first = (thread / 4) as usize;
        for i in 0..PLACES {
            let place = &waiters.threads[(first + i) % PLACES];
            if place.load(SeqCst) == 0 && place.compare_exchange(0, thread, SeqCst, SeqCst).is_ok()
            {
                return true;
            }
        }
        waiters.several.fetch_sub(1, SeqCst);
        false
    }

    fn leave(&self, object: u32, thread: u32) {
        let Some(waiters) = self.waiters(object) else {
            return;
        };
        let first = (thread / 4) as usize;
        for i in 0..PLACES {
            let place = &waiters.threads[(first + i) % PLACES];
            if place.load(SeqCst) == thread
                && place.compare_exchange(thread, 0, SeqCst, SeqCst).is_ok()
            {
                waiters.several.fetch_sub(1, SeqCst);
                return;
            }
        }
    }

    /// Sleeps until one of `objects` may be free. `timeout` is in nanoseconds.
    fn wait_several<'a>(
        &self,
        thread: u32,
        objects: impl Iterator<Item = (u32, &'a Object)> + Clone,
        timeout: Option<u64>,
    ) -> Wait {
        let word = self.word(thread);
        word.store(ASLEEP, SeqCst);
        let mut listed = 0;
        let mut result = Wait::Again;
        let mut free = false;
        for (index, object) in objects.clone() {
            if !self.enlist(index, thread) {
                result = Wait::Full;
                break;
            }
            listed += 1;
            race();
            if object.free_for(thread) {
                free = true;
                break;
            }
        }
        if !free && result == Wait::Again {
            result = match os::sleep(word, ASLEEP, timeout) {
                // Woken in the same moment: the wake-up counts.
                os::Slept::TimedOut if word.load(SeqCst) == ASLEEP => Wait::TimedOut,
                _ => Wait::Again,
            };
        }
        race();
        for (index, _) in objects.take(listed) {
            self.leave(index, thread);
        }
        result
    }

    /// Sleeps until `object` may be free.
    fn wait_single(&self, thread: u32, index: u32, object: &Object, timeout: Option<u64>) -> Wait {
        let waiters = self.waiters(index);
        if let Some(w) = waiters {
            w.single.fetch_add(1, SeqCst);
        }
        let state = object.state.load(SeqCst);
        let result = if object.free_for(thread) {
            Wait::Again
        } else {
            match os::sleep(&object.state, state, timeout) {
                os::Slept::TimedOut => Wait::TimedOut,
                _ => Wait::Again,
            }
        };
        if let Some(w) = waiters {
            w.single.fetch_sub(1, SeqCst);
        }
        result
    }

    /// Wakes as many threads as an object that was just signalled is good for.
    /// Whether that was anyone.
    fn signal(&self, index: u32, object: &Object) -> bool {
        let Some(waiters) = self.waiters(index) else {
            return os::wake(&object.state, true);
        };
        let mut woken = waiters.single.load(SeqCst) != 0 && os::wake(&object.state, true);
        if waiters.several.load(SeqCst) == 0 {
            return woken;
        }
        let mut left = object.serves();
        let first = waiters.next.load(SeqCst) as usize;
        for i in 0..PLACES {
            if left == Some(0) {
                break;
            }
            let at = (first + i) % PLACES;
            let place = &waiters.threads[at];
            let thread = place.load(SeqCst);
            race();
            if thread != 0
                && self.word(thread).swap(AWAKE, SeqCst) == ASLEEP
                && os::wake(self.word(thread), false)
            {
                woken = true;
                if let Some(left) = &mut left {
                    *left -= 1;
                    waiters.next.store(at as u32 + 1, SeqCst);
                }
            }
        }
        woken
    }

    /// After a wait for several: whatever else is free may have been this
    /// thread's to take, so someone else gets to know.
    fn pass_on<'a>(&self, objects: impl Iterator<Item = (u32, &'a Object)>) {
        for (index, object) in objects {
            if object.serves().is_some_and(|n| n != 0) {
                self.signal(index, object);
            }
        }
    }

    /// Forgets the threads listed for an object index that is about to be used
    /// for a new object. They were killed, or wait for something long gone.
    ///
    /// Each name takes its own count along, so that a thread that is leaving
    /// right now does not make the count too low.
    fn clear(&self, index: u32) {
        let Some(waiters) = self.waiters(index) else {
            return;
        };
        for place in &waiters.threads {
            if place.swap(0, SeqCst) != 0 {
                waiters.several.fetch_sub(1, SeqCst);
            }
        }
    }
}

/// Where threads can get in each other's way. The tests make them.
#[cfg(not(test))]
#[inline(always)]
fn race() {}
#[cfg(test)]
use tests::race;

fn timeout(ns: u64) -> Option<u64> {
    (ns != 0).then_some(ns)
}

/// `count` objects of the thread's, and one more if `alert` is not 0. A
/// `timeout_ns` of 0 is forever.
///
/// # Safety
/// `shared` is `SIZE` bytes of the wineserver's, and the rest point at what
/// their names say.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arak_wait_several(
    shared: *const u8,
    thread: u32,
    indices: *const u32,
    objects: *const *const Object,
    count: u32,
    alert: u32,
    alert_object: *const Object,
    timeout_ns: u64,
) -> Wait {
    let list = (0..count as usize)
        // SAFETY: promised by the caller.
        .map(|i| unsafe { (*indices.add(i), &**objects.add(i)) })
        // SAFETY: as above.
        .chain((alert != 0).then(|| (alert, unsafe { &*alert_object })));
    Shared(shared).wait_several(thread, list, timeout(timeout_ns))
}

/// # Safety
/// As for `arak_wait_several`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arak_wait_single(
    shared: *const u8,
    thread: u32,
    index: u32,
    object: *const Object,
    timeout_ns: u64,
) -> Wait {
    // SAFETY: promised by the caller.
    let object = unsafe { &*object };
    Shared(shared).wait_single(thread, index, object, timeout(timeout_ns))
}

/// # Safety
/// As for `arak_wait_several`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arak_signal(shared: *const u8, index: u32, object: *const Object) -> bool {
    // SAFETY: promised by the caller.
    Shared(shared).signal(index, unsafe { &*object })
}

/// What a thread has to call after `arak_wait_several`, once it knows which of
/// the objects it `took`: a place in the list, or anything else for none.
///
/// # Safety
/// As for `arak_wait_several`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arak_pass_on(
    shared: *const u8,
    indices: *const u32,
    objects: *const *const Object,
    count: u32,
    took: u32,
) {
    Shared(shared).pass_on(
        (0..count)
            .filter(|&i| i != took)
            // SAFETY: promised by the caller.
            .map(|i| unsafe { (*indices.add(i as usize), &**objects.add(i as usize)) }),
    );
}

/// # Safety
/// `shared` is as above, and no object of this index is in use.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arak_new_object(shared: *const u8, index: u32) {
    Shared(shared).clear(index);
}

#[cfg(not(test))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // SAFETY: abort takes nothing and does not return.
    unsafe { os::abort() }
}

#[cfg(test)]
mod tests;

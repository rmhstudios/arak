use super::*;
use std::alloc::{Layout, alloc_zeroed};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

const SEMAPHORE: u16 = 1;
const AUTO_EVENT: u16 = 2;
const MANUAL_EVENT: u16 = 3;

#[derive(Clone, Copy)]
struct World {
    shared: Shared,
    objects: &'static [Object],
}

/// Objects get the indices 1, 2, 3 and so on. Never freed.
fn world(objects: &[(u16, u32)]) -> World {
    let layout = Layout::from_size_align(SIZE, 128).unwrap();
    // SAFETY: the size is not zero.
    let memory = unsafe { alloc_zeroed(layout) };
    let objects: Vec<Object> = objects
        .iter()
        .map(|&(kind, state)| Object {
            state: AtomicU32::new(state),
            _second: AtomicU32::new(0),
            kind,
            _references: 1,
            _server_waiters: AtomicU32::new(0),
        })
        .collect();
    World {
        shared: Shared(memory),
        objects: objects.leak(),
    }
}

impl World {
    fn object(&self, index: u32) -> &'static Object {
        &self.objects[index as usize - 1]
    }

    /// What msync.c does to take an object.
    fn take(&self, index: u32, thread: u32) -> bool {
        let object = self.object(index);
        let swap = |from, to| {
            object
                .state
                .compare_exchange(from, to, SeqCst, SeqCst)
                .is_ok()
        };
        match object.kind {
            MANUAL_EVENT => object.state.load(SeqCst) != 0,
            MUTEX => swap(0, thread),
            _ => loop {
                let n = object.state.load(SeqCst);
                if n == 0 {
                    return false;
                }
                if swap(n, n - 1) {
                    return true;
                }
            },
        }
    }

    fn wait(&self, thread: u32, indices: &[u32], ms: Option<u64>) -> Option<u32> {
        let end = ms.map(|ms| Instant::now() + Duration::from_millis(ms));
        loop {
            if let Some(&i) = indices.iter().find(|&&i| self.take(i, thread)) {
                return Some(i);
            }
            let left = end.map(|end| end.saturating_duration_since(Instant::now()).as_nanos());
            if left == Some(0) {
                return None;
            }
            let left = left.map(|ns| ns as u64);
            let how = if let [i] = *indices {
                self.shared.wait_single(thread, i, self.object(i), left)
            } else {
                let list = indices.iter().map(|&i| (i, self.object(i)));
                self.shared.wait_several(thread, list, left)
            };
            match how {
                Wait::Again => {}
                Wait::TimedOut => return None,
                Wait::Full => std::thread::yield_now(),
            }
        }
    }

    fn set(&self, index: u32) {
        let object = self.object(index);
        if object.state.swap(1, SeqCst) == 0 {
            self.shared.signal(index, object);
        }
    }

    fn release(&self, index: u32, n: u32) {
        let object = self.object(index);
        object.state.fetch_add(n, SeqCst);
        self.shared.signal(index, object);
    }

    fn nobody_listed(&self) -> bool {
        (1..=self.objects.len() as u32).all(|i| {
            let w = self.shared.waiters(i).unwrap();
            w.several.load(SeqCst) == 0
                && w.single.load(SeqCst) == 0
                && w.threads.iter().all(|t| t.load(SeqCst) == 0)
        })
    }
}

/// Fails instead of hanging when a wake-up is lost.
fn within(seconds: u64, body: impl FnOnce() + Send + 'static) {
    let done = Arc::new(AtomicBool::new(false));
    let flag = done.clone();
    let thread = std::thread::spawn(move || {
        body();
        flag.store(true, SeqCst);
    });
    let end = Instant::now() + Duration::from_secs(seconds);
    while !thread.is_finished() {
        assert!(Instant::now() < end, "stuck: a wake-up was lost");
        std::thread::sleep(Duration::from_millis(2));
    }
    thread.join().unwrap();
    assert!(done.load(SeqCst));
}

#[test]
fn times_out() {
    let w = world(&[(AUTO_EVENT, 0), (AUTO_EVENT, 0)]);
    for indices in [&[1][..], &[1, 2]] {
        let start = Instant::now();
        assert_eq!(w.wait(4, indices, Some(30)), None);
        assert!(start.elapsed() >= Duration::from_millis(29));
    }
    assert!(w.nobody_listed());
}

#[test]
fn takes_turns_through_every_kind_of_wait() {
    for (mine, theirs) in [
        (vec![1], vec![2]),
        (vec![1, 3], vec![2, 3]),
        (vec![3, 4, 5, 1], vec![2]),
    ] {
        within(60, move || {
            let w = world(&[(AUTO_EVENT, 0); 5]);
            std::thread::scope(|s| {
                s.spawn(|| {
                    for _ in 0..20_000 {
                        assert_eq!(w.wait(8, &theirs, None), Some(2));
                        w.set(1);
                    }
                });
                for _ in 0..20_000 {
                    w.set(2);
                    assert_eq!(w.wait(4, &mine, None), Some(1));
                }
            });
            assert!(w.nobody_listed());
        });
    }
}

#[test]
fn a_pool_does_all_its_work_and_then_stops() {
    within(60, || {
        let w = world(&[(SEMAPHORE, 0), (MANUAL_EVENT, 0), (SEMAPHORE, 0)]);
        let did = AtomicU32::new(0);
        std::thread::scope(|s| {
            for t in 1..=6 {
                let did = &did;
                s.spawn(move || {
                    loop {
                        match w.wait(4 * t, &[1, 2], None) {
                            Some(1) => did.fetch_add(1, SeqCst),
                            _ => return,
                        };
                        w.release(3, 1);
                    }
                });
            }
            for round in 0..5_000 {
                let n = round % 7 + 1;
                w.release(1, n);
                for _ in 0..n {
                    w.wait(400, &[3], None);
                }
            }
            w.set(2);
        });
        assert_eq!(did.load(SeqCst), (0..5_000).map(|r| r % 7 + 1).sum::<u32>());
        assert!(w.nobody_listed());
    });
}

#[test]
fn a_mutex_has_one_owner() {
    within(60, || {
        let w = world(&[(MUTEX, 0), (AUTO_EVENT, 0)]);
        let inside = AtomicU32::new(0);
        std::thread::scope(|s| {
            for t in 1..=4u32 {
                let inside = &inside;
                s.spawn(move || {
                    let with_alert = [1, 2];
                    let indices = if t % 2 == 0 {
                        &with_alert[..1]
                    } else {
                        &with_alert
                    };
                    for _ in 0..5_000 {
                        assert_eq!(w.wait(4 * t, indices, None), Some(1));
                        assert_eq!(inside.fetch_add(1, SeqCst), 0);
                        inside.fetch_sub(1, SeqCst);
                        w.object(1).state.store(0, SeqCst);
                        w.shared.signal(1, w.object(1));
                    }
                });
            }
        });
        assert!(w.nobody_listed());
    });
}

#[test]
fn a_full_list_says_so_and_a_new_object_starts_empty() {
    let w = world(&[(AUTO_EVENT, 0), (AUTO_EVENT, 0)]);
    for t in 1..=PLACES as u32 {
        assert!(w.shared.enlist(2, 4 * t));
    }
    let both = [(1, w.object(1)), (2, w.object(2))];
    let how = w.shared.wait_several(900, both.into_iter(), None);
    assert_eq!(how, Wait::Full);
    // The names of threads that were killed.
    w.shared.clear(2);
    assert!(w.nobody_listed());
    // Leaving a list that was cleared does not make its count wrong.
    w.shared.leave(2, 4);
    assert!(w.nobody_listed());
}

#[test]
fn objects_past_the_lists_still_wake_their_waiter() {
    within(60, || {
        let w = world(&[(AUTO_EVENT, 0)]);
        let far = LISTS as u32;
        let object = w.object(1);
        std::thread::scope(|s| {
            s.spawn(|| {
                while object.state.swap(0, SeqCst) == 0 {
                    w.shared.wait_single(4, far, object, None);
                }
            });
            std::thread::sleep(Duration::from_millis(20));
            object.state.store(1, SeqCst);
            w.shared.signal(far, object);
        });
        let list = [(far, object)];
        assert_eq!(w.shared.wait_several(4, list.into_iter(), None), Wait::Full);
    });
}

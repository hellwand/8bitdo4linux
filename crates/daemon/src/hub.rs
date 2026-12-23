//! Shared current state plus a change counter that watchers wait on.

use crate::state::{PROTOCOL, State};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

pub struct Hub {
    inner: Mutex<(u64, State)>,
    cv: Condvar,
    /// Clients subscribed with `watch`; the worker polls the active slot only while there are any.
    watchers: AtomicUsize,
}

impl Hub {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new((0, State { protocol: PROTOCOL, devices: Vec::new() })),
            cv: Condvar::new(),
            watchers: AtomicUsize::new(0),
        }
    }

    pub fn get(&self) -> (u64, State) {
        self.inner.lock().expect("hub lock").clone()
    }

    /// Stores `state`; wakes watchers only if it differs. Returns whether it changed.
    pub fn set(&self, state: State) -> bool {
        let mut g = self.inner.lock().expect("hub lock");
        if g.1 == state {
            return false;
        }
        *g = (g.0 + 1, state);
        self.cv.notify_all();
        true
    }

    /// Waits until the sequence differs from `seen`, `closed` is set (see [`Hub::poke`]) or
    /// `timeout` passed; returns the current pair.
    pub fn wait_changed(&self, seen: u64, closed: &AtomicBool, timeout: Duration) -> (u64, State) {
        let g = self.inner.lock().expect("hub lock");
        let (g, _) = self
            .cv
            .wait_timeout_while(g, timeout, |g| g.0 == seen && !closed.load(Ordering::Relaxed))
            .expect("hub lock");
        g.clone()
    }

    pub fn add_watcher(&self) {
        self.watchers.fetch_add(1, Ordering::Relaxed);
    }

    pub fn remove_watcher(&self) {
        self.watchers.fetch_sub(1, Ordering::Relaxed);
    }

    /// Does at least one client watch the state?
    pub fn watched(&self) -> bool {
        self.watchers.load(Ordering::Relaxed) > 0
    }

    /// Makes waiting watchers look at their `closed` flag (a client hung up).
    pub fn poke(&self) {
        // With the lock, or a watcher between its check and its wait would miss this.
        let _g = self.inner.lock().expect("hub lock");
        self.cv.notify_all();
    }
}

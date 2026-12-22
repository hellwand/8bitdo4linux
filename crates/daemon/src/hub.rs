//! Shared current state plus a change counter that watchers wait on.

use crate::state::{PROTOCOL, State};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

pub struct Hub {
    inner: Mutex<(u64, State)>,
    cv: Condvar,
}

impl Hub {
    pub fn new() -> Self {
        Self { inner: Mutex::new((0, State { protocol: PROTOCOL, devices: Vec::new() })), cv: Condvar::new() }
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

    /// Waits until the sequence differs from `seen` or `timeout` passed; returns the current pair.
    pub fn wait_changed(&self, seen: u64, timeout: Duration) -> (u64, State) {
        let g = self.inner.lock().expect("hub lock");
        let (g, _) = self.cv.wait_timeout_while(g, timeout, |g| g.0 == seen).expect("hub lock");
        g.clone()
    }

    /// Wakes all waiting watchers without a state change (e.g. a client hung up).
    pub fn poke(&self) {
        self.cv.notify_all();
    }
}

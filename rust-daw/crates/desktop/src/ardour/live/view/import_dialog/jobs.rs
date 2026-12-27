// SPDX-License-Identifier: GPL-3.0-or-later
//! Each kind of inspection gets one running job across dialog lifetimes.
//! Keep only a weak request while queued. The dialog owns the current
//! selection and drops the task on close.
use super::*;
use std::sync::{
    Weak,
    atomic::{AtomicBool, Ordering},
};

pub(super) static VIDEO: Gate = Gate::new();
pub(super) static HEADERS: Gate = Gate::new();
pub(super) static MIDI: Gate = Gate::new();

pub(super) struct Gate(AtomicBool);
pub(super) struct Permit(&'static AtomicBool);

impl Gate {
    const fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    pub(super) fn claim(&'static self) -> Option<Permit> {
        self.0
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|_| Permit(&self.0))
    }

    pub(super) fn run<R: Send + Sync + 'static, T: Send + 'static>(
        &'static self,
        cx: &Context<Live>,
        pending: Weak<R>,
        work: impl FnOnce(&R) -> T + Send + 'static,
    ) -> Task<Option<(Arc<R>, T)>> {
        let executor = cx.background_executor().clone();
        cx.background_spawn(async move {
            let _slot = loop {
                if pending.strong_count() == 0 {
                    return None;
                }
                if let Some(slot) = self.claim() {
                    break slot;
                }
                executor.timer(Duration::from_millis(32)).await;
            };
            let request = pending.upgrade()?;
            let result = work(&request);
            Some((request, result))
        })
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

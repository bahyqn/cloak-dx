//! Fallible Dioxus signal helpers for tasks that may outlive their component.
//!
//! `spawn_forever` runs in the root scope and is not cancelled when a page
//! unmounts. Component-scoped signals (`use_signal`) drop their value with the
//! component, so a plain `set`/`with_mut` after an `.await` panics with
//! `ValueDroppedError` and takes the desktop process down. These helpers treat
//! a dropped value as "the page that wanted this UI update is gone" and skip
//! the write instead.

use dioxus::prelude::*;

pub(crate) trait SignalWriteExt<T: 'static> {
    /// Writes a value without panicking if the owning scope has been dropped.
    fn set_if_alive(&mut self, value: T);
    /// Mutates a value without panicking if the owning scope has been dropped.
    fn with_mut_if_alive<O>(&mut self, f: impl FnOnce(&mut T) -> O) -> Option<O>;
}

impl<T: 'static> SignalWriteExt<T> for Signal<T> {
    fn set_if_alive(&mut self, value: T) {
        if let Ok(mut guard) = self.try_write() {
            *guard = value;
        }
    }

    fn with_mut_if_alive<O>(&mut self, f: impl FnOnce(&mut T) -> O) -> Option<O> {
        let mut guard = self.try_write().ok()?;
        Some(f(&mut guard))
    }
}

pub(crate) trait SignalReadExt<T: Clone + 'static> {
    /// Clones the value, or returns `None` if the owning scope was dropped.
    fn get_if_alive(&self) -> Option<T>;
}

impl<T: Clone + 'static> SignalReadExt<T> for Signal<T> {
    fn get_if_alive(&self) -> Option<T> {
        self.try_read().ok().map(|guard| guard.clone())
    }
}

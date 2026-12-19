//! Async coordination locks.
//!
//! [`Mutex`] and [`RwLock`] wrap tokio's first-come, first-served async locks for the places where a
//! critical section must span awaits and no cancel-aware gate fits: a single writer commit, a shared
//! read hold a shutdown waits on, or a turn queue. State read and written between awaits still lives
//! in a `std::sync::Mutex`; these only order the awaited steps. The workspace `clippy.toml` bans the
//! tokio types directly, so this module is their one home and the rest of the core names them
//! through here.

use std::sync::Arc;

pub use tokio::sync::MutexGuard;
pub use tokio::sync::OwnedMutexGuard;
pub use tokio::sync::OwnedRwLockReadGuard;
pub use tokio::sync::OwnedRwLockWriteGuard;
pub use tokio::sync::RwLockReadGuard;
pub use tokio::sync::RwLockWriteGuard;
pub use tokio::sync::TryLockError;

/// A first-come, first-served async mutex.
pub struct Mutex<T> {
    inner: Arc<tokio::sync::Mutex<T>>,
}

impl<T> Mutex<T> {
    pub fn new(value: T) -> Self {
        Self { inner: Arc::new(tokio::sync::Mutex::new(value)) }
    }

    pub async fn lock(&self) -> MutexGuard<'_, T> {
        self.inner.lock().await
    }

    pub fn try_lock(&self) -> Result<MutexGuard<'_, T>, TryLockError> {
        self.inner.try_lock()
    }

    pub async fn lock_owned(self: Arc<Self>) -> OwnedMutexGuard<T> {
        self.inner.clone().lock_owned().await
    }

    pub fn try_lock_owned(self: Arc<Self>) -> Result<OwnedMutexGuard<T>, TryLockError> {
        self.inner.clone().try_lock_owned()
    }
}

impl<T: Default> Default for Mutex<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

/// A first-come, first-served async reader-writer lock: many readers or one writer.
pub struct RwLock<T> {
    inner: Arc<tokio::sync::RwLock<T>>,
}

impl<T> RwLock<T> {
    pub fn new(value: T) -> Self {
        Self { inner: Arc::new(tokio::sync::RwLock::new(value)) }
    }

    pub async fn read(&self) -> RwLockReadGuard<'_, T> {
        self.inner.read().await
    }

    pub async fn write(&self) -> RwLockWriteGuard<'_, T> {
        self.inner.write().await
    }

    pub fn try_read(&self) -> Result<RwLockReadGuard<'_, T>, TryLockError> {
        self.inner.try_read()
    }

    pub fn try_write(&self) -> Result<RwLockWriteGuard<'_, T>, TryLockError> {
        self.inner.try_write()
    }

    pub async fn read_owned(self: Arc<Self>) -> OwnedRwLockReadGuard<T> {
        self.inner.clone().read_owned().await
    }

    pub async fn write_owned(self: Arc<Self>) -> OwnedRwLockWriteGuard<T> {
        self.inner.clone().write_owned().await
    }

    pub fn try_read_owned(self: Arc<Self>) -> Result<OwnedRwLockReadGuard<T>, TryLockError> {
        self.inner.clone().try_read_owned()
    }

    pub fn try_write_owned(self: Arc<Self>) -> Result<OwnedRwLockWriteGuard<T>, TryLockError> {
        self.inner.clone().try_write_owned()
    }
}

impl<T: Default> Default for RwLock<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn owned_reads_share_and_the_writer_waits_for_them() {
        let lock = Arc::new(RwLock::new(7));
        let first = lock.clone().try_read_owned().expect("first reader");
        let second = lock.clone().read_owned().await;
        assert!(lock.clone().try_write_owned().is_err());
        assert_eq!(*first, 7);
        drop((first, second));
        let mut write = lock.clone().try_write_owned().expect("writer after readers");
        *write = 9;
        assert_eq!(*write, 9);
    }

    #[tokio::test]
    async fn a_mutex_hands_its_turn_across_awaits() {
        let turn = Mutex::new(());
        let first = turn.lock().await;
        assert!(turn.try_lock().is_err());
        drop(first);
        let _second = turn.try_lock().expect("turn returned");
    }
}

//! Install reads that must not hold up a frame while the launcher is on screen.
use bevy::tasks::{AsyncComputeTaskPool, Task, TaskPool, futures::check_ready};

/// One read in flight for `key`. Dropping it discards the result.
pub(crate) struct Job<K, T> {
    key: K,
    task: Task<T>,
}

impl<K: PartialEq, T: Send + 'static> Job<K, T> {
    pub(crate) fn start(key: K, read: impl FnOnce() -> T + Send + 'static) -> Self {
        let task =
            AsyncComputeTaskPool::get_or_init(TaskPool::default).spawn(async move { read() });
        Self { key, task }
    }

    pub(crate) fn is_for(&self, key: &K) -> bool {
        self.key == *key
    }

    /// The result, once. A caller drops the job after receiving it.
    pub(crate) fn finished(&mut self) -> Option<T> {
        check_ready(&mut self.task)
    }
}

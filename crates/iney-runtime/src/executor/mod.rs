//! Local UI-thread async executor (`LocalExecutor` + `spawn_local`), runtime-agnostic
//! background [`Executor`] trait (`spawn` / `spawn_blocking`), built-in lazy worker pools,
//! and cancellable [`TaskHandle`] / [`CancelHandle`].

use std::fmt;
use std::future::Future;
use std::num::NonZeroU64;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

mod local;
mod pool;
#[cfg(test)]
mod tests;

pub use local::{
    LocalExecutor, LocalExecutorGuard, active_local_task_count, attach_local_reactor_waker,
    has_ready_local_tasks, next_local_timeout, reset_local_executor, spawn_local, tick_local,
};
pub(crate) use local::{current_local_executor_id, register_local_timer};
pub use pool::{
    Executor, FnExecutor, ThreadPoolExecutor, background_executor, clear_background_executor,
    set_background_executor, spawn, spawn_blocking, spawn_on,
};

// =========================================================================
// Task Cancellation & Join Handles
// =========================================================================

/// Error returned when awaiting a [`TaskHandle`] whose task was cancelled before finishing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskCancelled;

impl fmt::Display for TaskCancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("task was cancelled")
    }
}

impl std::error::Error for TaskCancelled {}

pub(super) struct JoinChannel<T> {
    result: Mutex<Option<Result<T, TaskCancelled>>>,
    pub(super) waker: Arc<Mutex<Option<Waker>>>,
}

impl<T> JoinChannel<T> {
    pub(super) fn new() -> Self {
        Self {
            result: Mutex::new(None),
            waker: Arc::new(Mutex::new(None)),
        }
    }

    pub(super) fn complete(&self, value: Result<T, TaskCancelled>) {
        if let Ok(mut slot) = self.result.lock()
            && slot.is_none()
        {
            *slot = Some(value);
        }
        let w = self.waker.lock().ok().and_then(|mut g| g.take());
        if let Some(waker) = w {
            waker.wake();
        }
    }
}

pub(super) type CancelCallbackSlot = Arc<Mutex<Option<Box<dyn FnOnce(bool) + Send>>>>;

/// Thread-safe, `Clone` cancellation controller for any local or background task.
///
/// Dropping a `CancelHandle` does **not** cancel the task; call [`Self::cancel`] explicitly or
/// wrap it with [`Self::cancel_on_drop`] (or register it via `iney_reactive::on_cleanup`).
#[derive(Clone)]
pub struct CancelHandle {
    pub(super) cancelled: Arc<AtomicBool>,
    pub(super) finished: Arc<AtomicBool>,
    /// Optional `(executor_id, task_id, generation)` for synchronous cancellation when called on
    /// the exact owning UI-thread executor (`NonZeroU64` niche keeps `Option<...>` at `24 B` vs `32 B`).
    pub(super) local_slot: Option<(NonZeroU64, usize, u64)>,
    /// Callback invoked on cancellation (marks `JoinState` cancelled & wakes the task for immediate drop).
    pub(super) on_cancel: CancelCallbackSlot,
}

const _: () = {
    assert!(size_of::<Option<(NonZeroU64, usize, u64)>>() == 24);
    assert!(size_of::<CancelHandle>() == 48);
};

impl fmt::Debug for CancelHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancelHandle")
            .field("cancelled", &self.is_cancelled())
            .field("finished", &self.is_finished())
            .finish()
    }
}

impl CancelHandle {
    /// Cancels the associated task immediately. Idempotent and safe to call from any thread.
    pub fn cancel(&self) {
        if self.cancelled.swap(true, Ordering::AcqRel) {
            return;
        }
        let dropped_locally = self
            .local_slot
            .is_some_and(|(executor_id, task_id, generation)| {
                local::cancel_current_local_slot(executor_id, task_id, generation, &self.cancelled)
            });
        if let Ok(mut slot) = self.on_cancel.lock()
            && let Some(cb) = slot.take()
        {
            cb(dropped_locally);
        }
    }

    /// Returns `true` if [`Self::cancel`] has been called.
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Returns `true` if the task has already finished (or been cancelled).
    #[inline]
    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire) || self.is_cancelled()
    }

    /// Converts into an RAII guard that cancels the task automatically when dropped.
    pub fn cancel_on_drop(self) -> CancelOnDrop {
        CancelOnDrop { handle: Some(self) }
    }
}

/// RAII guard that cancels a task when dropped unless [`Self::detach`] is called.
#[derive(Debug)]
pub struct CancelOnDrop {
    handle: Option<CancelHandle>,
}

impl CancelOnDrop {
    /// Disarms automatic cancellation on drop, letting the task finish in the background.
    pub fn detach(mut self) {
        self.handle = None;
    }

    /// Cancels the task immediately.
    pub fn cancel(mut self) {
        if let Some(h) = self.handle.take() {
            h.cancel();
        }
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            h.cancel();
        }
    }
}

/// Handle to a spawned local (`spawn_local`), background (`spawn`), or blocking (`spawn_blocking`) task.
///
/// - Dropping `TaskHandle` **detaches** the task (it continues running to completion).
/// - Awaiting `TaskHandle<T>` resolves to `Ok(T)` on completion or `Err(TaskCancelled)` if cancelled.
/// - Call [`Self::cancel`] or [`Self::cancel_handle`] to abort the task early.
pub struct TaskHandle<T = ()> {
    pub(super) join: Arc<JoinChannel<T>>,
    pub(super) cancel: CancelHandle,
}

impl<T> fmt::Debug for TaskHandle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskHandle")
            .field("cancelled", &self.is_cancelled())
            .field("finished", &self.is_finished())
            .finish()
    }
}

impl<T> TaskHandle<T> {
    /// Cancels the task immediately.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Returns a cloneable `Send + Sync` [`CancelHandle`] (ideal for `on_cleanup` or UI buttons).
    pub fn cancel_handle(&self) -> CancelHandle {
        self.cancel.clone()
    }

    /// Returns `true` if [`Self::cancel`] was called.
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Returns `true` if the task has completed or been cancelled.
    #[inline]
    pub fn is_finished(&self) -> bool {
        self.cancel.is_finished()
    }

    /// Converts into an RAII guard that cancels the task when dropped.
    pub fn cancel_on_drop(self) -> CancelOnDrop {
        self.cancel.cancel_on_drop()
    }

    /// Non-blocking check for the completed output if the task has already finished.
    pub fn try_take(&self) -> Option<Result<T, TaskCancelled>> {
        if let Some(res) = self.join.result.lock().ok().and_then(|mut g| g.take()) {
            return Some(res);
        }
        if self.cancel.is_cancelled() {
            return Some(Err(TaskCancelled));
        }
        None
    }
}

impl<T> Future for TaskHandle<T> {
    type Output = Result<T, TaskCancelled>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if let Some(res) = self.join.result.lock().ok().and_then(|mut g| g.take()) {
            return Poll::Ready(res);
        }
        if self.cancel.is_cancelled() {
            return Poll::Ready(Err(TaskCancelled));
        }
        if let Ok(mut slot) = self.join.waker.lock()
            && !slot.as_ref().is_some_and(|w| w.will_wake(cx.waker()))
        {
            *slot = Some(cx.waker().clone());
        }
        // Re-check after registering waker to close any race with completion/cancellation.
        if let Some(res) = self.join.result.lock().ok().and_then(|mut g| g.take()) {
            return Poll::Ready(res);
        }
        if self.cancel.is_cancelled() {
            return Poll::Ready(Err(TaskCancelled));
        }
        Poll::Pending
    }
}

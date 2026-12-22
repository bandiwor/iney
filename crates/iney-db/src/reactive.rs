//! Fine-grained reactive SQLite queries (`table_version`, `LiveQuery<T>`) integrated with
//! `iney-reactive` signals and automatic scope-bound cleanup.

#[cfg(feature = "async")]
use std::cell::{Cell, RefCell};
#[cfg(feature = "async")]
use std::rc::Rc;
#[cfg(feature = "async")]
use std::sync::Arc;

use iney_reactive::{
    ReadSignal, Signal, create_effect, create_signal, drain_cross_thread_updates, on_cleanup,
};
#[cfg(feature = "async")]
use iney_runtime::{CancelHandle, spawn_blocking, spawn_local};

use crate::error::DbResult;
use crate::pool::{Database, DbConn};

/// Reactive handle to a live SQLite query whose `data` automatically re-runs whenever any
/// subscribed table mutates (or when [`Self::refresh`] is called manually).
#[derive(Clone)]
pub struct LiveQuery<T: 'static> {
    pub data: ReadSignal<Option<T>>,
    pub loading: ReadSignal<bool>,
    pub error: ReadSignal<Option<String>>,
    manual_rev: Signal<u64>,
}

impl<T: 'static> std::fmt::Debug for LiveQuery<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveQuery")
            .field("loading", &self.loading.get_untracked())
            .field("has_error", &self.error.with_untracked(Option::is_some))
            .finish_non_exhaustive()
    }
}

impl<T: 'static> LiveQuery<T> {
    /// Forces an immediate re-execution of this live query.
    pub fn refresh(&self) {
        self.manual_rev.update(|r| *r = r.wrapping_add(1));
    }
}

impl Database {
    /// Creates a reactive `ReadSignal<u64>` tied to the current reactive scope that increments
    /// whenever any table in `tables` emits a write notification (from the UI thread OR any
    /// background worker thread). Unsubscribes automatically when the scope disposes.
    pub fn table_version(&self, tables: &[&str]) -> ReadSignal<u64> {
        let ver = create_signal(0_u64);
        let sender = ver.sender();
        let ui_tid = std::thread::current().id();
        let guard = self.subscribe_tables(tables, move || {
            sender.update(|v| *v = v.wrapping_add(1));
            if std::thread::current().id() == ui_tid {
                drain_cross_thread_updates();
            }
        });
        on_cleanup(move || drop(guard));
        ver.read_only()
    }

    /// Creates a synchronous reactive [`LiveQuery<T>`] that evaluates `query_fn` immediately and
    /// re-evaluates automatically whenever any table in `tables` mutates.
    pub fn live_query_sync<T, F>(&self, tables: &[&str], query_fn: F) -> LiveQuery<T>
    where
        T: 'static,
        F: Fn(&DbConn<'_>) -> DbResult<T> + 'static,
    {
        let table_ver = self.table_version(tables);
        let manual_rev = create_signal(0_u64);
        let data = create_signal(None);
        let loading = create_signal(false);
        let error = create_signal(None);
        let db = self.clone();

        create_effect(move || {
            let _ = table_ver.get();
            let _ = manual_rev.get();
            match db.read_with(&query_fn) {
                Ok(val) => {
                    error.set(None);
                    data.set(Some(val));
                }
                Err(err) => {
                    error.set(Some(err.to_string()));
                }
            }
        });

        LiveQuery {
            data: data.read_only(),
            loading: loading.read_only(),
            error: error.read_only(),
            manual_rev,
        }
    }

    /// Creates a non-blocking asynchronous reactive [`LiveQuery<T>`] that runs `query_fn` on
    /// `iney-runtime`'s background blocking pool whenever any table in `tables` mutates,
    /// cancelling superseded in-flight queries and cleaning up automatically on scope disposal.
    #[cfg(feature = "async")]
    pub fn live_query<T, F>(&self, tables: &[&str], query_fn: F) -> LiveQuery<T>
    where
        T: Send + 'static,
        F: Fn(&DbConn<'_>) -> DbResult<T> + Send + Sync + 'static,
    {
        let table_ver = self.table_version(tables);
        let manual_rev = create_signal(0_u64);
        let data = create_signal(None);
        let loading = create_signal(true);
        let error = create_signal(None);

        let db = self.clone();
        let query_fn = Arc::new(query_fn);
        let gen_counter = Rc::new(Cell::new(0_u64));
        let active_job: Rc<RefCell<Option<CancelHandle>>> = Rc::new(RefCell::new(None));
        let alive = Rc::new(Cell::new(true));

        {
            let job_drop = Rc::clone(&active_job);
            let alive_drop = Rc::clone(&alive);
            on_cleanup(move || {
                alive_drop.set(false);
                if let Some(prev) = job_drop.borrow_mut().take() {
                    prev.cancel();
                }
            });
        }

        create_effect(move || {
            let _ = table_ver.get();
            let _ = manual_rev.get();
            if !alive.get() {
                return;
            }
            let rev = gen_counter.get().wrapping_add(1);
            gen_counter.set(rev);
            if let Some(prev) = active_job.borrow_mut().take() {
                prev.cancel();
            }
            loading.set(true);

            let db_bg = db.clone();
            let q_bg = Arc::clone(&query_fn);
            let gen_check = Rc::clone(&gen_counter);
            let alive_check = Rc::clone(&alive);
            let job_clear = Rc::clone(&active_job);

            let handle = spawn_local(async move {
                let bg = spawn_blocking(move || db_bg.read_with(|conn| q_bg(conn)));
                let cancel_guard = bg.cancel_handle().cancel_on_drop();
                let res = bg.await;
                cancel_guard.detach();
                if !alive_check.get() || gen_check.get() != rev {
                    return;
                }
                match res {
                    Ok(Ok(val)) => {
                        error.set(None);
                        data.set(Some(val));
                    }
                    Ok(Err(err)) => {
                        error.set(Some(err.to_string()));
                    }
                    Err(_) => {}
                }
                loading.set(false);
                if gen_check.get() == rev {
                    *job_clear.borrow_mut() = None;
                }
            });
            *active_job.borrow_mut() = Some(handle.cancel_handle());
        });

        LiveQuery {
            data: data.read_only(),
            loading: loading.read_only(),
            error: error.read_only(),
            manual_rev,
        }
    }
}

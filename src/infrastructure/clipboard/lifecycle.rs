use super::*;

/// The repository owns native workers. Workers receive signals, never a strong
/// reference back to this owner; constructor failure also tears them down.
pub(super) struct ClipboardWorkers {
    pub(super) stopping: tokio::sync::watch::Sender<bool>,
    ocr: mpsc::Sender<Option<OcrJob>>,
    pub(super) watcher: Mutex<Option<clipboard_rs::WatcherShutdown>>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
}
impl ClipboardWorkers {
    pub(super) fn new(ocr: mpsc::Sender<Option<OcrJob>>) -> Self {
        Self {
            stopping: tokio::sync::watch::channel(false).0,
            ocr,
            watcher: Mutex::new(None),
            threads: Mutex::new(Vec::new()),
        }
    }
    pub(super) fn track(&self, thread: std::thread::JoinHandle<()>) {
        self.threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(thread);
    }
    fn stop(&self) {
        self.stopping.send_replace(true);
        let _ = self.ocr.send(None);
        if let Some(watcher) = self
            .watcher
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            watcher.stop();
        }
    }
    pub(super) async fn shutdown(&self) {
        self.stop();
        let threads = std::mem::take(
            &mut *self
                .threads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        let _ = tokio::task::spawn_blocking(move || {
            for thread in threads {
                let _ = thread.join();
            }
        })
        .await;
    }
}
impl Drop for ClipboardWorkers {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capture_gate_obeys_startup_and_committed_history_policy_without_tokio() {
        assert!(tokio::runtime::Handle::try_current().is_err());
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("clipboard.sqlite3");
        let open = |history_enabled| {
            let (tx, _) = mpsc::channel();
            let workers = ClipboardWorkers::new(tx.clone());
            let db = start_database_worker(
                Some(path.clone()),
                history_enabled,
                tokio::sync::broadcast::channel(1).0,
                tokio::sync::broadcast::channel(1).0,
                tx,
                &workers,
            )
            .unwrap();
            (workers, db)
        };
        let stop = |workers: ClipboardWorkers| {
            workers.stop();
            for thread in workers.threads.lock().unwrap().drain(..) {
                thread.join().unwrap();
            }
        };

        let (workers, db) = open(Some(false));
        assert!(!db.capture_enabled.load(Ordering::Acquire));
        let mut policy = blocking_database_request(&db, DbCommand::Policy).unwrap();
        assert!(!policy.history_enabled);
        let revision = blocking_database_request(&db, DbCommand::Revision).unwrap();
        stop(workers);

        // A restart with no host override honors the persisted setting.
        let (workers, db) = open(None);
        assert!(!db.capture_enabled.load(Ordering::Acquire));
        let (changed, events) = mpsc::sync_channel(1);
        let mut handler = HostClipboardHandler {
            changed,
            capture_enabled: db.capture_enabled.clone(),
        };
        handler.on_clipboard_change();
        assert!(events.try_recv().is_err());
        assert_eq!(
            blocking_database_request(&db, DbCommand::Revision).unwrap(),
            revision
        );
        policy.history_enabled = true;
        blocking_database_request(&db, |response| {
            DbCommand::UpdatePolicy(policy, db.capture_enabled.clone(), response)
        })
        .unwrap();
        handler.on_clipboard_change();
        assert!(events.try_recv().is_ok());
        stop(workers);

        // A host preference overrides a stale 'enabled' database on startup.
        let (workers, db) = open(Some(false));
        assert!(!db.capture_enabled.load(Ordering::Acquire));
        assert!(
            !blocking_database_request(&db, DbCommand::Policy)
                .unwrap()
                .history_enabled
        );
        stop(workers);
    }

    #[test]
    fn worker_owner_stops_without_a_tokio_context() {
        assert!(tokio::runtime::Handle::try_current().is_err());
        let (tx, rx) = mpsc::channel();
        let workers = ClipboardWorkers::new(tx.clone());
        let stopped = workers.stopping.subscribe();
        start_database_worker(
            None,
            None,
            tokio::sync::broadcast::channel(1).0,
            tokio::sync::broadcast::channel(1).0,
            tx,
            &workers,
        )
        .unwrap();
        workers.stop();
        for thread in workers.threads.lock().unwrap().drain(..) {
            thread.join().unwrap();
        }
        assert!(*stopped.borrow());
        assert!(rx.recv().unwrap().is_none());
    }
}

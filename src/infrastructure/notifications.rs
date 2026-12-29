//! Create platform notification observers only for subscribed domains.
//! Clipboard-only hosts still query the focused application on demand.
use std::sync::OnceLock;
use tokio::sync::broadcast::{self, Receiver, Sender};

#[derive(Default)]
pub(super) struct Notifications(OnceLock<Option<Sender<()>>>);

impl Notifications {
    pub(super) fn subscribe(&self, start: impl FnOnce(Sender<()>) -> bool) -> Option<Receiver<()>> {
        self.0
            .get_or_init(|| {
                let (tx, _) = broadcast::channel(64);
                start(tx.clone()).then_some(tx)
            })
            .as_ref()
            .map(Sender::subscribe)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inactive_domains_install_no_observers_without_a_runtime() {
        assert!(tokio::runtime::Handle::try_current().is_err());
        let notifications = Notifications::default();
        assert!(notifications.0.get().is_none());
        let mut tx = None;
        let mut first = notifications
            .subscribe(|sender| {
                tx = Some(sender);
                true
            })
            .unwrap();
        let mut second = notifications
            .subscribe(|_| panic!("duplicate observer"))
            .unwrap();
        assert_eq!(tx.unwrap().send(()).unwrap(), 2);
        first.try_recv().unwrap();
        second.try_recv().unwrap();
        let unavailable = Notifications::default();
        assert!(unavailable.subscribe(|_| false).is_none());
        assert!(unavailable
            .subscribe(|_| panic!("unexpected retry"))
            .is_none());
    }
}

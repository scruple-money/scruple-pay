use tokio::sync::broadcast;

use crate::core::dto::CheckoutResponse;

#[derive(Debug, Clone)]
pub struct CheckoutEvent {
    pub invoice_id: String,
    pub snapshot: CheckoutResponse,
}

/// In-memory broadcast bus pushing real-time invoice snapshots to open SSE checkout streams.
#[derive(Clone)]
pub struct CheckoutEventBus {
    tx: broadcast::Sender<CheckoutEvent>,
}

impl CheckoutEventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity.max(64));
        Self { tx }
    }

    pub fn publish(&self, snapshot: CheckoutResponse) {
        let event = CheckoutEvent {
            invoice_id: snapshot.id.clone(),
            snapshot,
        };
        let _ = self.tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CheckoutEvent> {
        self.tx.subscribe()
    }
}

impl Default for CheckoutEventBus {
    fn default() -> Self {
        Self::new(1024)
    }
}

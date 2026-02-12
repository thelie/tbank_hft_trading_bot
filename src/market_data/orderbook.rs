use crate::types::OrderBookSnapshot;

/// Tracks latest order book state for an instrument.
#[derive(Debug)]
pub struct OrderBookTracker {
    latest: Option<OrderBookSnapshot>,
    update_count: u64,
}

impl OrderBookTracker {
    pub fn new() -> Self {
        Self {
            latest: None,
            update_count: 0,
        }
    }

    pub fn update(&mut self, snapshot: OrderBookSnapshot) {
        self.latest = Some(snapshot);
        self.update_count += 1;
    }

    pub fn latest(&self) -> Option<&OrderBookSnapshot> {
        self.latest.as_ref()
    }

    pub fn update_count(&self) -> u64 {
        self.update_count
    }
}

impl Default for OrderBookTracker {
    fn default() -> Self {
        Self::new()
    }
}

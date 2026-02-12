use std::collections::HashMap;

use crate::types::{OrderRequest, OrderStatus};

/// Tracks order state machine transitions.
#[derive(Debug)]
pub struct OrderTracker {
    orders: HashMap<String, TrackedOrder>,
    exchange_to_client: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct TrackedOrder {
    pub request: OrderRequest,
    pub exchange_order_id: String,
    pub status: OrderStatus,
    pub filled_quantity: i64,
}

impl OrderTracker {
    pub fn new() -> Self {
        Self {
            orders: HashMap::new(),
            exchange_to_client: HashMap::new(),
        }
    }

    pub fn track_order(&mut self, request: OrderRequest, exchange_order_id: String) {
        let client_order_id = request.order_id.clone();
        self.exchange_to_client
            .insert(exchange_order_id.clone(), client_order_id.clone());
        self.orders.insert(
            client_order_id,
            TrackedOrder {
                request,
                exchange_order_id,
                status: OrderStatus::New,
                filled_quantity: 0,
            },
        );
    }

    pub fn resolve_client_id(&self, exchange_order_id: &str) -> Option<&str> {
        self.exchange_to_client
            .get(exchange_order_id)
            .map(|s| s.as_str())
    }

    pub fn update_status(&mut self, order_id: &str, status: OrderStatus) {
        if let Some(order) = self.orders.get_mut(order_id) {
            order.status = status;
        }
    }

    pub fn add_fill_by_exchange_id(
        &mut self,
        exchange_order_id: &str,
        quantity: i64,
    ) -> Option<String> {
        let client_id = self.exchange_to_client.get(exchange_order_id)?.clone();
        self.add_fill(&client_id, quantity);
        Some(client_id)
    }

    pub fn add_fill(&mut self, client_order_id: &str, quantity: i64) {
        if let Some(order) = self.orders.get_mut(client_order_id) {
            order.filled_quantity += quantity;
            if order.filled_quantity >= order.request.lots {
                order.status = OrderStatus::Filled;
            } else {
                order.status = OrderStatus::PartiallyFilled;
            }
        }
    }

    pub fn mark_cancelled(&mut self, order_id: &str) {
        if let Some(order) = self.orders.get_mut(order_id) {
            order.status = OrderStatus::Cancelled;
        }
    }

    pub fn get(&self, order_id: &str) -> Option<&TrackedOrder> {
        self.orders.get(order_id)
    }

    pub fn open_exchange_order_ids(&self) -> impl Iterator<Item = String> + '_ {
        self.orders.values().filter_map(|order| {
            if matches!(order.status, OrderStatus::New | OrderStatus::PartiallyFilled) {
                Some(order.exchange_order_id.clone())
            } else {
                None
            }
        })
    }

    pub fn is_open_by_exchange_id(&self, exchange_order_id: &str) -> bool {
        if let Some(client_id) = self.exchange_to_client.get(exchange_order_id) {
            if let Some(order) = self.orders.get(client_id) {
                return matches!(order.status, OrderStatus::New | OrderStatus::PartiallyFilled);
            }
        }
        false
    }

    pub fn open_count(&self) -> usize {
        self.orders
            .values()
            .filter(|o| matches!(o.status, OrderStatus::New | OrderStatus::PartiallyFilled))
            .count()
    }

    pub fn prune_closed(&mut self) {
        let closed_client_ids: Vec<String> = self
            .orders
            .iter()
            .filter(|(_, o)| !matches!(o.status, OrderStatus::New | OrderStatus::PartiallyFilled))
            .map(|(id, _)| id.clone())
            .collect();

        for client_id in &closed_client_ids {
            if let Some(order) = self.orders.remove(client_id) {
                self.exchange_to_client.remove(&order.exchange_order_id);
            }
        }
    }
}

impl Default for OrderTracker {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{OrderType, Side, TimeInForce};
    use rust_decimal::Decimal;

    fn make_request(order_id: &str, side: Side, lots: i64) -> OrderRequest {
        OrderRequest {
            instrument_id: "test-instr".to_string(),
            side,
            order_type: OrderType::Limit,
            time_in_force: TimeInForce::Gtc,
            lots,
            price: Some(Decimal::from(100)),
            order_id: order_id.to_string(),
        }
    }

    #[test]
    fn test_track_and_resolve() {
        let mut tracker = OrderTracker::new();
        let request = make_request("client-1", Side::Buy, 5);
        tracker.track_order(request, "exchange-1".to_string());

        assert_eq!(tracker.resolve_client_id("exchange-1"), Some("client-1"));
        assert_eq!(tracker.open_count(), 1);
    }

    #[test]
    fn test_fill_partial() {
        let mut tracker = OrderTracker::new();
        let request = make_request("client-1", Side::Buy, 10);
        tracker.track_order(request, "exchange-1".to_string());

        tracker.add_fill("client-1", 5);
        let order = tracker.get("client-1").unwrap();
        assert_eq!(order.status, OrderStatus::PartiallyFilled);
        assert_eq!(order.filled_quantity, 5);
        assert_eq!(tracker.open_count(), 1);
    }

    #[test]
    fn test_fill_complete() {
        let mut tracker = OrderTracker::new();
        let request = make_request("client-1", Side::Buy, 10);
        tracker.track_order(request, "exchange-1".to_string());

        tracker.add_fill("client-1", 10);
        let order = tracker.get("client-1").unwrap();
        assert_eq!(order.status, OrderStatus::Filled);
        assert_eq!(tracker.open_count(), 0);
    }

    #[test]
    fn test_fill_by_exchange_id() {
        let mut tracker = OrderTracker::new();
        let request = make_request("client-1", Side::Sell, 5);
        tracker.track_order(request, "exchange-1".to_string());

        let result = tracker.add_fill_by_exchange_id("exchange-1", 5);
        assert_eq!(result, Some("client-1".to_string()));
        assert_eq!(tracker.open_count(), 0);
    }

    #[test]
    fn test_fill_by_unknown_exchange_id() {
        let mut tracker = OrderTracker::new();
        let result = tracker.add_fill_by_exchange_id("nonexistent", 5);
        assert_eq!(result, None);
    }

    #[test]
    fn test_cancel() {
        let mut tracker = OrderTracker::new();
        let request = make_request("client-1", Side::Buy, 5);
        tracker.track_order(request, "exchange-1".to_string());

        tracker.mark_cancelled("client-1");
        let order = tracker.get("client-1").unwrap();
        assert_eq!(order.status, OrderStatus::Cancelled);
        assert_eq!(tracker.open_count(), 0);
    }

    #[test]
    fn test_open_exchange_order_ids() {
        let mut tracker = OrderTracker::new();
        tracker.track_order(make_request("c1", Side::Buy, 5), "e1".to_string());
        tracker.track_order(make_request("c2", Side::Sell, 5), "e2".to_string());
        tracker.track_order(make_request("c3", Side::Buy, 5), "e3".to_string());

        tracker.mark_cancelled("c2");

        let open: Vec<String> = tracker.open_exchange_order_ids().collect();
        assert_eq!(open.len(), 2);
        assert!(open.contains(&"e1".to_string()));
        assert!(open.contains(&"e3".to_string()));
    }

    #[test]
    fn test_is_open_by_exchange_id() {
        let mut tracker = OrderTracker::new();
        tracker.track_order(make_request("c1", Side::Buy, 5), "e1".to_string());

        assert!(tracker.is_open_by_exchange_id("e1"));
        tracker.mark_cancelled("c1");
        assert!(!tracker.is_open_by_exchange_id("e1"));
    }

    #[test]
    fn test_prune_closed() {
        let mut tracker = OrderTracker::new();
        tracker.track_order(make_request("c1", Side::Buy, 5), "e1".to_string());
        tracker.track_order(make_request("c2", Side::Sell, 5), "e2".to_string());

        tracker.add_fill("c1", 5); // Filled
        tracker.mark_cancelled("c2"); // Cancelled

        assert_eq!(tracker.open_count(), 0);
        tracker.prune_closed();
        assert!(tracker.get("c1").is_none());
        assert!(tracker.get("c2").is_none());
        assert!(tracker.resolve_client_id("e1").is_none());
        assert!(tracker.resolve_client_id("e2").is_none());
    }

    #[test]
    fn test_prune_keeps_open() {
        let mut tracker = OrderTracker::new();
        tracker.track_order(make_request("c1", Side::Buy, 5), "e1".to_string());
        tracker.track_order(make_request("c2", Side::Buy, 10), "e2".to_string());

        tracker.add_fill("c1", 5); // Filled
        tracker.prune_closed();

        assert!(tracker.get("c1").is_none()); // Pruned
        assert!(tracker.get("c2").is_some()); // Still open
        assert_eq!(tracker.open_count(), 1);
    }

    #[test]
    fn test_multiple_partial_fills() {
        let mut tracker = OrderTracker::new();
        tracker.track_order(make_request("c1", Side::Buy, 10), "e1".to_string());

        tracker.add_fill("c1", 3);
        assert_eq!(tracker.get("c1").unwrap().status, OrderStatus::PartiallyFilled);
        assert_eq!(tracker.get("c1").unwrap().filled_quantity, 3);

        tracker.add_fill("c1", 4);
        assert_eq!(tracker.get("c1").unwrap().status, OrderStatus::PartiallyFilled);
        assert_eq!(tracker.get("c1").unwrap().filled_quantity, 7);

        tracker.add_fill("c1", 3);
        assert_eq!(tracker.get("c1").unwrap().status, OrderStatus::Filled);
        assert_eq!(tracker.get("c1").unwrap().filled_quantity, 10);
    }
}

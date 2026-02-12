use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Atomic kill switch that can be triggered from any thread/task.
/// Once triggered, the bot should cancel all quotes and stop quoting.
#[derive(Debug, Clone)]
pub struct KillSwitch {
    triggered: Arc<AtomicBool>,
}

impl KillSwitch {
    pub fn new() -> Self {
        Self {
            triggered: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Trigger the kill switch.
    pub fn trigger(&self) {
        self.triggered.store(true, Ordering::SeqCst);
    }

    /// Check if kill switch has been triggered.
    pub fn is_triggered(&self) -> bool {
        self.triggered.load(Ordering::SeqCst)
    }

    /// Reset the kill switch (for testing or manual recovery).
    pub fn reset(&self) {
        self.triggered.store(false, Ordering::SeqCst);
    }
}

impl Default for KillSwitch {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_initially_not_triggered() {
        let ks = KillSwitch::new();
        assert!(!ks.is_triggered());
    }

    #[test]
    fn test_trigger() {
        let ks = KillSwitch::new();
        ks.trigger();
        assert!(ks.is_triggered());
    }

    #[test]
    fn test_reset() {
        let ks = KillSwitch::new();
        ks.trigger();
        assert!(ks.is_triggered());
        ks.reset();
        assert!(!ks.is_triggered());
    }

    #[test]
    fn test_clone_shares_state() {
        let ks1 = KillSwitch::new();
        let ks2 = ks1.clone();
        ks1.trigger();
        assert!(ks2.is_triggered(), "Cloned kill switch should share state");
    }

    #[test]
    fn test_double_trigger_is_idempotent() {
        let ks = KillSwitch::new();
        ks.trigger();
        ks.trigger();
        assert!(ks.is_triggered());
    }
}

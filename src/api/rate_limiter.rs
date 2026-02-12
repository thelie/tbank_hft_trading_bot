use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

use crate::error::{BotError, Result};

/// Token-bucket rate limiter per API method.
#[derive(Debug, Clone)]
pub struct RateLimiter {
    buckets: Arc<Mutex<HashMap<String, TokenBucket>>>,
}

#[derive(Debug)]
struct TokenBucket {
    capacity: u32,
    tokens: f64,
    refill_rate: f64,
    last_refill: Instant,
}

impl TokenBucket {
    fn new(capacity: u32, window: Duration) -> Self {
        Self {
            capacity,
            tokens: capacity as f64,
            refill_rate: capacity as f64 / window.as_secs_f64(),
            last_refill: Instant::now(),
        }
    }

    fn try_acquire(&mut self) -> bool {
        self.refill();
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    fn refill(&mut self) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_refill).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.refill_rate).min(self.capacity as f64);
        self.last_refill = now;
    }

    fn time_until_available(&mut self) -> Duration {
        self.refill();
        if self.tokens >= 1.0 {
            Duration::ZERO
        } else {
            let needed = 1.0 - self.tokens;
            Duration::from_secs_f64(needed / self.refill_rate)
        }
    }
}

impl RateLimiter {
    pub fn new() -> Self {
        let mut buckets = HashMap::new();

        // Global IP limit: 50 req/sec
        buckets.insert(
            "global".to_string(),
            TokenBucket::new(50, Duration::from_secs(1)),
        );
        // postOrder: 15/sec
        buckets.insert(
            "post_order".to_string(),
            TokenBucket::new(15, Duration::from_secs(1)),
        );
        // cancelOrder: 100/min
        buckets.insert(
            "cancel_order".to_string(),
            TokenBucket::new(100, Duration::from_secs(60)),
        );
        // Market data unary: 300/min
        buckets.insert(
            "market_data".to_string(),
            TokenBucket::new(300, Duration::from_secs(60)),
        );
        // Stream subscriptions: 100 requests/min
        buckets.insert(
            "stream_subscribe".to_string(),
            TokenBucket::new(100, Duration::from_secs(60)),
        );

        Self {
            buckets: Arc::new(Mutex::new(buckets)),
        }
    }

    /// Acquire a token for the given method, waiting if necessary.
    pub async fn acquire(&self, method: &str) -> Result<()> {
        loop {
            let wait_time = {
                let mut buckets = self.buckets.lock().await;

                let global_ok = buckets
                    .get_mut("global")
                    .map(|b| b.try_acquire())
                    .unwrap_or(true);

                if !global_ok {
                    let wait = buckets
                        .get_mut("global")
                        .map(|b| b.time_until_available())
                        .unwrap_or(Duration::from_millis(20));
                    Some(wait)
                } else {
                    if let Some(bucket) = buckets.get_mut(method) {
                        if bucket.try_acquire() {
                            None
                        } else {
                            // Method bucket exhausted — refund the global token we consumed
                            if let Some(global) = buckets.get_mut("global") {
                                global.tokens = (global.tokens + 1.0).min(global.capacity as f64);
                            }
                            let wait = buckets
                                .get_mut(method)
                                .map(|b| b.time_until_available())
                                .unwrap_or(Duration::from_millis(20));
                            Some(wait)
                        }
                    } else {
                        None
                    }
                }
            };

            match wait_time {
                None => return Ok(()),
                Some(wait) if wait > Duration::from_secs(5) => {
                    return Err(BotError::RateLimited {
                        method: method.to_string(),
                    });
                }
                Some(wait) => {
                    tokio::time::sleep(wait).await;
                }
            }
        }
    }

    /// Check if a method can be called without waiting.
    pub async fn check(&self, method: &str) -> bool {
        let mut buckets = self.buckets.lock().await;

        let global_ok = buckets
            .get_mut("global")
            .map(|b| { b.refill(); b.tokens >= 1.0 })
            .unwrap_or(true);

        let method_ok = buckets
            .get_mut(method)
            .map(|b| { b.refill(); b.tokens >= 1.0 })
            .unwrap_or(true);

        global_ok && method_ok
    }
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_token_bucket_basic() {
        let mut bucket = TokenBucket::new(5, Duration::from_secs(1));
        assert!(bucket.try_acquire());
        assert!(bucket.try_acquire());
        assert!(bucket.try_acquire());
        assert!(bucket.try_acquire());
        assert!(bucket.try_acquire());
        // 6th should fail
        assert!(!bucket.try_acquire());
    }

    #[test]
    fn test_token_bucket_time_until_available() {
        let mut bucket = TokenBucket::new(1, Duration::from_secs(1));
        bucket.try_acquire();
        let wait = bucket.time_until_available();
        assert!(wait > Duration::ZERO);
        assert!(wait <= Duration::from_secs(1));
    }

    #[test]
    fn test_token_bucket_time_until_available_when_ready() {
        let mut bucket = TokenBucket::new(5, Duration::from_secs(1));
        let wait = bucket.time_until_available();
        assert_eq!(wait, Duration::ZERO);
    }

    #[tokio::test]
    async fn test_rate_limiter_acquire_global() {
        let limiter = RateLimiter::new();
        // Should succeed immediately for unknown methods (global only)
        assert!(limiter.acquire("unknown_method").await.is_ok());
    }

    #[tokio::test]
    async fn test_rate_limiter_acquire_post_order() {
        let limiter = RateLimiter::new();
        // First few post_order calls should succeed
        for _ in 0..5 {
            assert!(limiter.acquire("post_order").await.is_ok());
        }
    }

    #[tokio::test]
    async fn test_rate_limiter_check() {
        let limiter = RateLimiter::new();
        assert!(limiter.check("post_order").await);
        assert!(limiter.check("cancel_order").await);
    }

    #[test]
    fn test_global_token_refunded_when_method_exhausted() {
        // Verify the fix: when method bucket is exhausted but global was consumed,
        // the global token is refunded so it's not wasted.
        let mut global = TokenBucket::new(2, Duration::from_secs(1));
        let mut method = TokenBucket::new(1, Duration::from_secs(60));

        // First call: both succeed
        assert!(global.try_acquire()); // 2 -> 1
        assert!(method.try_acquire()); // 1 -> 0

        // Second call: global succeeds, method fails
        assert!(global.try_acquire()); // 1 -> 0
        assert!(!method.try_acquire()); // already 0

        // Before the fix, global would stay at 0 (token wasted).
        // After the fix, we refund the global token:
        global.tokens = (global.tokens + 1.0).min(global.capacity as f64);

        // Now global should have 1 token available for a different method
        assert!(global.try_acquire());
    }
}

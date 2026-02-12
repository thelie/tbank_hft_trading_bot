use std::collections::VecDeque;

/// Rolling mid-price volatility estimator for the Avellaneda-Stoikov model.
///
/// Computes volatility as the standard deviation of log-returns over
/// a configurable window of mid-price observations.
#[derive(Debug)]
pub struct VolatilityEstimator {
    window: usize,
    mid_prices: VecDeque<f64>,
    log_returns: VecDeque<f64>,
    /// Cached last valid sigma so we don't lose it during quiet periods.
    last_sigma: Option<f64>,
}

impl VolatilityEstimator {
    pub fn new(window: usize) -> Self {
        Self {
            window: window.max(2),
            mid_prices: VecDeque::with_capacity(window + 1),
            log_returns: VecDeque::with_capacity(window),
            last_sigma: None,
        }
    }

    /// Update with a new mid-price observation.
    pub fn update(&mut self, mid_price: f64) {
        if mid_price <= 0.0 {
            return;
        }

        if let Some(&prev) = self.mid_prices.back() {
            if prev > 0.0 {
                let log_return = (mid_price / prev).ln();
                self.log_returns.push_back(log_return);
                if self.log_returns.len() > self.window {
                    self.log_returns.pop_front();
                }
            }
        }

        self.mid_prices.push_back(mid_price);
        if self.mid_prices.len() > self.window + 1 {
            self.mid_prices.pop_front();
        }
    }

    /// Returns the current volatility estimate (std dev of log-returns), or None if insufficient data.
    /// During quiet periods (constant price → zero variance), returns the last valid sigma.
    pub fn volatility(&mut self) -> Option<f64> {
        if self.log_returns.len() < 2 {
            return self.last_sigma;
        }

        let n = self.log_returns.len() as f64;
        let mean = self.log_returns.iter().sum::<f64>() / n;
        let variance = self.log_returns.iter().map(|r| (r - mean).powi(2)).sum::<f64>() / (n - 1.0);
        let sigma = variance.sqrt();

        if sigma.is_finite() && sigma > 0.0 {
            self.last_sigma = Some(sigma);
            Some(sigma)
        } else {
            // Quiet period — return last known sigma
            self.last_sigma
        }
    }

    /// Returns true if the estimator has enough data to produce a volatility estimate.
    pub fn is_ready(&self) -> bool {
        self.log_returns.len() >= 2
    }

    /// Number of observations collected so far.
    pub fn observation_count(&self) -> usize {
        self.mid_prices.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_volatility_insufficient_data() {
        let mut est = VolatilityEstimator::new(10);
        est.update(100.0);
        assert!(est.volatility().is_none());
        assert!(!est.is_ready());
    }

    #[test]
    fn test_volatility_constant_price() {
        let mut est = VolatilityEstimator::new(10);
        for _ in 0..20 {
            est.update(100.0);
        }
        // Constant price => zero log returns => returns None (no prior sigma cached)
        assert!(est.volatility().is_none());
    }

    #[test]
    fn test_volatility_retains_last_sigma_during_quiet_period() {
        let mut est = VolatilityEstimator::new(5);
        // Feed volatile data to establish a sigma
        for p in &[100.0, 101.0, 99.5, 100.5, 102.0, 98.0] {
            est.update(*p);
        }
        let sigma = est.volatility().unwrap();
        assert!(sigma > 0.0);

        // Now feed constant price (quiet period)
        for _ in 0..20 {
            est.update(100.0);
        }
        // Should retain last valid sigma, not return None
        let retained = est.volatility().unwrap();
        assert!(retained > 0.0, "Should retain last sigma during quiet period");
    }

    #[test]
    fn test_volatility_positive() {
        let mut est = VolatilityEstimator::new(10);
        let prices = [100.0, 101.0, 99.5, 100.5, 102.0, 98.0, 100.0, 101.5, 99.0, 100.5, 103.0];
        for p in &prices {
            est.update(*p);
        }
        let vol = est.volatility().unwrap();
        assert!(vol > 0.0, "Volatility should be positive: {vol}");
        assert!(vol < 1.0, "Volatility should be reasonable: {vol}");
    }

    #[test]
    fn test_volatility_window_rolling() {
        let mut est = VolatilityEstimator::new(5);
        // Fill initial window
        for p in &[100.0, 101.0, 102.0, 103.0, 104.0, 105.0] {
            est.update(*p);
        }
        let vol1 = est.volatility().unwrap();

        // Add more volatile data
        for p in &[110.0, 95.0, 115.0, 85.0, 120.0] {
            est.update(*p);
        }
        let vol2 = est.volatility().unwrap();

        assert!(vol2 > vol1, "Volatility should increase with more volatile data");
    }
}

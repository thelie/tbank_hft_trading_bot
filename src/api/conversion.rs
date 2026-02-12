use rust_decimal::Decimal;

use crate::proto;

/// Combine integer units + nano (billionths) into a Decimal.
fn units_nano_to_decimal(units: i64, nano: i32) -> Decimal {
    Decimal::from(units) + Decimal::new(nano as i64, 9)
}

/// Convert a T-Bank Quotation (units + nano) to a Decimal.
pub fn quotation_to_decimal(q: &proto::Quotation) -> Decimal {
    units_nano_to_decimal(q.units, q.nano)
}

/// Convert a Decimal to a T-Bank Quotation.
/// Clamps to i64::MAX/i32::MAX on overflow instead of panicking.
pub fn decimal_to_quotation(d: Decimal) -> proto::Quotation {
    use rust_decimal::prelude::ToPrimitive;

    let units = d.trunc();
    let nano = d - units;
    let nano_scaled = (nano * Decimal::new(1_000_000_000, 0)).trunc();

    proto::Quotation {
        units: units.to_i64().unwrap_or_else(|| {
            tracing::error!(value = %d, "Price units overflow in decimal_to_quotation, clamping");
            if d.is_sign_positive() { i64::MAX } else { i64::MIN }
        }),
        nano: nano_scaled.to_i32().unwrap_or_else(|| {
            tracing::error!(value = %d, "Price nano overflow in decimal_to_quotation, clamping");
            if nano_scaled.is_sign_positive() { 999_999_999 } else { -999_999_999 }
        }),
    }
}

/// Convert a T-Bank MoneyValue to a Decimal (ignoring currency).
pub fn money_value_to_decimal(mv: &proto::MoneyValue) -> Decimal {
    units_nano_to_decimal(mv.units, mv.nano)
}

/// Convert a prost Timestamp to chrono DateTime<Utc>.
pub fn timestamp_to_datetime(ts: &prost_types::Timestamp) -> chrono::DateTime<chrono::Utc> {
    let nanos: u32 = ts.nanos.try_into().unwrap_or(0);
    chrono::DateTime::from_timestamp(ts.seconds, nanos)
        .unwrap_or_default()
}

/// Convert chrono DateTime<Utc> to prost Timestamp.
pub fn datetime_to_timestamp(dt: chrono::DateTime<chrono::Utc>) -> prost_types::Timestamp {
    prost_types::Timestamp {
        seconds: dt.timestamp(),
        nanos: dt.timestamp_subsec_nanos() as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_quotation_roundtrip() {
        let original = Decimal::new(12345, 2); // 123.45
        let q = decimal_to_quotation(original);
        let back = quotation_to_decimal(&q);
        assert_eq!(original, back);
    }

    #[test]
    fn test_negative_quotation() {
        let q = proto::Quotation {
            units: -1,
            nano: -500_000_000,
        };
        let d = quotation_to_decimal(&q);
        assert_eq!(d, Decimal::new(-15, 1)); // -1.5
    }

    #[test]
    fn test_zero_quotation() {
        let q = proto::Quotation { units: 0, nano: 0 };
        let d = quotation_to_decimal(&q);
        assert_eq!(d, Decimal::ZERO);
    }
}

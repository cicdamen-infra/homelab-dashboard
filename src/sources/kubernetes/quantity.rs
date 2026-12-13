//! Kubernetes quantities, such as `1783776n` CPU or `20548Ki` memory.

/// A quantity as a plain number: cores for CPU, bytes for memory. `None` if it isn't one.
///
/// Decimal suffixes (`n`, `u`, `m`, `k`, `M`, `G`, `T`, `P`, `E`), binary ones (`Ki` … `Ei`) and exponents (`1e3`)
/// are understood.
pub fn parse_quantity(quantity: &str) -> Option<f64> {
    let quantity = quantity.trim();
    let split = quantity
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '+' | '-')))
        .unwrap_or(quantity.len());
    let (number, suffix) = quantity.split_at(split);
    let number: f64 = number.parse().ok()?;
    let multiplier = match suffix {
        "" => 1.0,
        // Divided rather than multiplied by a fraction, so `500m` is exactly 0.5.
        "n" => return Some(number / 1e9),
        "u" => return Some(number / 1e6),
        "m" => return Some(number / 1e3),
        "k" => 1e3,
        "M" => 1e6,
        "G" => 1e9,
        "T" => 1e12,
        "P" => 1e15,
        "E" => 1e18,
        "Ki" => 1024f64,
        "Mi" => 1024f64.powi(2),
        "Gi" => 1024f64.powi(3),
        "Ti" => 1024f64.powi(4),
        "Pi" => 1024f64.powi(5),
        "Ei" => 1024f64.powi(6),
        exponent => {
            let digits = exponent.strip_prefix(['e', 'E'])?;
            10f64.powi(digits.parse().ok()?)
        }
    };
    Some(number * multiplier)
}

#[cfg(test)]
mod tests {
    use super::parse_quantity;

    #[test]
    fn parses_the_quantities_metrics_server_and_pod_specs_use() {
        assert_eq!(parse_quantity("1783776n"), Some(0.001_783_776));
        assert_eq!(parse_quantity("500m"), Some(0.5));
        assert_eq!(parse_quantity("2"), Some(2.0));
        assert_eq!(parse_quantity("20548Ki"), Some(20548.0 * 1024.0));
        assert_eq!(parse_quantity("5Gi"), Some(5.0 * 1024.0 * 1024.0 * 1024.0));
        assert_eq!(parse_quantity("128M"), Some(128e6));
        assert_eq!(parse_quantity("1e3"), Some(1000.0));
        assert_eq!(parse_quantity("lots"), None);
        assert_eq!(parse_quantity("1Xi"), None);
    }
}

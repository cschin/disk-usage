//! Disk Map core: measures a folder the way `du -x` counts it, marks cleanup
//! candidates by generic rules, lays out treemaps, renders the page and answers
//! its requests. No GUI, no network: the app and the web server are adapters.

pub mod actions;
pub mod b64;
pub mod handler;
pub mod layout;
pub mod model;
pub mod render;
pub mod rules;
pub mod snapshot;
pub mod walk;
pub mod web;

pub const GIB: u64 = 1 << 30;
pub const MIB: u64 = 1 << 20;

/// A size such as `1G`, `500M`, `10MiB`, `64K` or `4096` (binary units, as
/// `du` uses). Refuses zero, fractions, unknown units and overflow.
pub fn parse_size(s: &str) -> Result<u64, String> {
    let t = s.trim();
    let digits = t.bytes().take_while(|b| b.is_ascii_digit()).count();
    let (num, unit) = t.split_at(digits);
    if num.is_empty() {
        return Err(format!("{s:?} is not a size (try 1G, 500M or 64K)"));
    }
    let n: u64 = num.parse().map_err(|_| format!("{s:?} is too large"))?;
    let shift = match unit.to_ascii_uppercase().as_str() {
        "" | "B" => 0,
        "K" | "KB" | "KIB" => 10,
        "M" | "MB" | "MIB" => 20,
        "G" | "GB" | "GIB" => 30,
        "T" | "TB" | "TIB" => 40,
        _ => return Err(format!("{s:?}: unknown unit (use K, M, G or T)")),
    };
    let v = n.checked_mul(1u64 << shift).ok_or(format!("{s:?} is too large"))?;
    if v == 0 {
        return Err("a size must be more than zero".into());
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1G"), Ok(GIB));
        assert_eq!(parse_size("500m"), Ok(500 * MIB));
        assert_eq!(parse_size("10MiB"), Ok(10 * MIB));
        assert_eq!(parse_size("64K"), Ok(64 << 10));
        assert_eq!(parse_size("4096"), Ok(4096));
        for bad in ["", "G", "0", "0M", "1.5G", "-1G", "1X", "99999999999T"] {
            assert!(parse_size(bad).is_err(), "{bad}");
        }
    }
}

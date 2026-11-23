//! User-facing units only: the physical ledger keeps its exact integer mass.
const MASS_UNIT: u64 = 100_000;
const POWER_UNIT: u64 = 10;

fn group_digits(integer: &str) -> String {
    let mut grouped = String::with_capacity(integer.len() + integer.len() / 3);
    for (index, ch) in integer.chars().enumerate() {
        if index > 0 && (integer.len() - index) % 3 == 0 { grouped.push(' '); }
        grouped.push(ch);
    }
    grouped
}

fn format_scaled(raw: u64, unit: u64, decimals: u32) -> String {
    let factor = 10u128.pow(decimals);
    let scaled = (u128::from(raw) * factor + u128::from(unit) / 2) / u128::from(unit);
    let grouped = group_digits(&(scaled / factor).to_string());
    if decimals == 0 { return grouped; }
    let fraction = format!("{:0width$}", scaled % factor, width = decimals as usize);
    let fraction = fraction.trim_end_matches('0');
    if !fraction.is_empty() {
        let mut out = grouped;
        out.push(',');
        out.push_str(fraction);
        return out;
    }
    grouped
}

fn amount(raw: u64, unit: u64) -> String {
    if raw == 0 { return "0".into(); }
    if u128::from(raw) * 200 < u128::from(unit) { return "<0,01".into(); }
    let decimals = if raw < unit.saturating_mul(10) { 2 }
        else if raw < unit.saturating_mul(1000) { 1 } else { 0 };
    format_scaled(raw, unit, decimals)
}

pub fn mass(raw: u64) -> String { amount(raw, MASS_UNIT) }
pub fn energy(raw: u64) -> String { amount(raw, POWER_UNIT) }
/// Integrate power-ticks into power-seconds at the simulation tick rate.
pub fn energy_work(raw: u64) -> String { amount(raw, POWER_UNIT * sim_core::TICKS_PER_SECOND as u64) }

#[allow(dead_code)]
pub fn mass_cost(raw: u64) -> String {
    if raw == 0 { return "0".into(); }
    if u128::from(raw) * 200 < u128::from(MASS_UNIT) { return "<0,01".into(); }
    let decimals = if raw < MASS_UNIT { 2 }
        else if raw < MASS_UNIT.saturating_mul(100) { 1 }
        else { 0 };
    format_scaled(raw, MASS_UNIT, decimals)
}

#[allow(dead_code)]
pub fn seconds_mmss(ticks: u64, tps: u64) -> String {
    let secs = ticks.div_ceil(tps.max(1));
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn consistent_units_keep_small_and_large_values_readable() {
        assert_eq!(mass(0), "0");
        assert_eq!(mass(785), "0,01");
        assert_eq!(mass(10_330_600), "103,3");
        assert_eq!(mass(320_933_120), "3 209");
        assert_eq!(mass(172_700), "1,73");
        assert_eq!(energy(600), "60");
        assert_eq!(energy(1000), "100");
    }

    #[test]
    fn mass_cost_and_mmss_format_recipe_quotes_cleanly() {
        assert_eq!(mass_cost(0), "0");
        assert_eq!(mass_cost(50_000), "0,5");
        assert_eq!(mass_cost(4_500_000), "45");
        assert_eq!(mass_cost(4_550_000), "45,5");
        assert_eq!(mass_cost(9_996_000), "100");
        assert_eq!(mass_cost(10_000_000), "100");
        assert_eq!(mass_cost(22_000_000), "220");
        assert_eq!(mass_cost(32_010_000), "320");
        assert_eq!(mass_cost(125_000_000), "1 250");
        assert_eq!(mass_cost(1_500_000_000), "15 000");

        assert_eq!(seconds_mmss(0, 30), "00:00");
        assert_eq!(seconds_mmss(1, 30), "00:01");
        assert_eq!(seconds_mmss(480, 30), "00:16");
        assert_eq!(seconds_mmss(1680, 30), "00:56");
        assert_eq!(seconds_mmss(2250, 30), "01:15");
        assert_eq!(seconds_mmss(15, 0), "00:15");
    }
}

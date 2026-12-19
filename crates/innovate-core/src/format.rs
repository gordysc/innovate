//! How numbers, sizes and times read in the UI.

use jiff::{SignedDuration, Timestamp};

/// `1.4 GB`, with decimal units as Docker prints them.
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if n < 1000 {
        return format!("{n} B");
    }
    let mut value = n as f64 / 1000.0;
    let mut unit = 0;
    // 999.95 would print as "1000 KB".
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    let digits = if value < 10.0 {
        2
    } else if value < 100.0 {
        1
    } else {
        0
    };
    format!("{value:.digits$} {}", UNITS[unit])
}

pub fn rate(bytes_per_second: f64) -> String {
    format!("{}/s", bytes(bytes_per_second.max(0.0).round() as u64))
}

/// `12.4%`, dropping the decimal once it stops mattering.
pub fn percent(p: f64) -> String {
    if p >= 100.0 { format!("{p:.0}%") } else { format!("{p:.1}%") }
}

/// [`percent`] with enough digits that small values next to each other on an axis differ.
pub fn percent_axis(p: f64) -> String {
    if p > 0.0 && p < 1.0 { format!("{p:.2}%") } else { percent(p) }
}

/// A span or request's duration: `850 µs`, `12.4 ms`, `1.25 s`, `2m 05s`.
pub fn duration(d: SignedDuration) -> String {
    let us = d.as_micros().max(0) as f64;
    if us < 1000.0 {
        format!("{us:.0} µs")
    } else if us < 999_950.0 {
        let ms = us / 1000.0;
        if ms < 100.0 { format!("{ms:.1} ms") } else { format!("{ms:.0} ms") }
    } else if us < 59_995_000.0 {
        format!("{:.2} s", us / 1e6)
    } else {
        uptime(d)
    }
}

/// The two largest units of a long duration: `45s`, `2m 05s`, `3h 12m`, `4d 6h`.
pub fn uptime(d: SignedDuration) -> String {
    let s = d.as_secs().max(0);
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m {:02}s", s / 60, s % 60),
        3600..86_400 => format!("{}h {:02}m", s / 3600, s % 3600 / 60),
        _ => format!("{}d {}h", s / 86_400, s % 86_400 / 3600),
    }
}

/// How long ago `then` was: `just now`, `4m ago`, `3h ago`, `12d ago`, `5mo ago`, `2y ago`.
pub fn ago(then: Timestamp, now: Timestamp) -> String {
    let s = now.duration_since(then).as_secs();
    match s {
        ..45 => "just now".to_owned(),
        45..3600 => format!("{}m ago", (s / 60).max(1)),
        3600..86_400 => format!("{}h ago", s / 3600),
        86_400..5_184_000 => format!("{}d ago", s / 86_400),
        5_184_000..63_072_000 => format!("{}mo ago", s / 2_592_000),
        _ => format!("{}y ago", s / 31_536_000),
    }
}

/// `1 container`, `3 containers`.
pub fn count(n: usize, singular: &str) -> String {
    if n == 1 { format!("1 {singular}") } else { format!("{} {singular}s", thousands(n)) }
}

pub fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_never_show_a_thousand_of_a_unit() {
        let cases = [(0, "0 B"), (999, "999 B"), (1000, "1.00 KB"), (12_345, "12.3 KB"), (999_999, "1.00 MB"), (1_400_000_000, "1.40 GB")];
        for (n, want) in cases {
            assert_eq!(bytes(n), want);
        }
    }

    #[test]
    fn durations_scale_their_unit() {
        let us = |n| duration(SignedDuration::from_micros(n));
        assert_eq!([us(850), us(12_400), us(850_000), us(1_250_000), us(125_000_000)], ["850 µs", "12.4 ms", "850 ms", "1.25 s", "2m 05s"]);
        assert_eq!(us(-5), "0 µs");
    }

    #[test]
    fn ago_handles_clock_skew() {
        let now = Timestamp::from_second(1_800_000_000).expect("in range");
        let back = |s: i64| ago(now - SignedDuration::from_secs(s), now);
        assert_eq!([back(-30), back(10), back(240), back(7200), back(86_400 * 3)], ["just now", "just now", "4m ago", "2h ago", "3d ago"]);
    }

    #[test]
    fn counts_pluralise_and_group() {
        assert_eq!([count(1, "image"), count(0, "image"), count(1234, "image")], ["1 image", "0 images", "1,234 images"]);
    }
}

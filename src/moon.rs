//! The phase of the moon, for the line under the title of a new daily note
//! (`🌔 Waxing gibbous, 78%`). Computed on the device, with the
//! low-precision formulas of Meeus, *Astronomical Algorithms*, ch. 48: good
//! to well under 1% of illumination, far more than an emoji needs.

use chrono::{DateTime, NaiveDate, TimeZone, Utc};

/// The phases, in order from the new moon, as (emoji, name).
const PHASES: [(&str, &str); 8] = [
    ("🌑", "New moon"),
    ("🌒", "Waxing crescent"),
    ("🌓", "First quarter"),
    ("🌔", "Waxing gibbous"),
    ("🌕", "Full moon"),
    ("🌖", "Waning gibbous"),
    ("🌗", "Last quarter"),
    ("🌘", "Waning crescent"),
];

/// How far either side of an exact new, quarter or full moon (in degrees of
/// elongation, about 12.2° a day) still counts as that phase: half a day, so
/// with the moon taken at noon, each one is the phase of a single day.
const PRINCIPAL: f64 = 6.1;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moon {
    /// The moon's elongation from the sun, 0..360°: 0 new, 90 first
    /// quarter, 180 full, 270 last quarter.
    pub elongation: f64,
    /// Fraction of the disc that's lit, 0..1.
    pub illumination: f64,
}

impl Moon {
    pub fn at(t: DateTime<Utc>) -> Moon {
        // Julian centuries since J2000.0.
        let jd = t.timestamp() as f64 / 86400.0 + 2440587.5;
        let c = (jd - 2451545.0) / 36525.0;
        let deg = |x: f64| x.rem_euclid(360.0);
        // Mean elongation of the moon, and mean anomalies of the sun and moon.
        let d = deg(297.8501921 + 445267.1114034 * c - 0.0018819 * c * c);
        let m = deg(357.5291092 + 35999.0502909 * c - 0.0001536 * c * c);
        let mm = deg(134.9633964 + 477198.8675055 * c + 0.0087414 * c * c);
        let s = |x: f64| x.to_radians().sin();
        // Phase angle (Meeus 48.4): 0 at full moon, 180 at new moon.
        let i = 180.0 - d - 6.289 * s(mm) + 2.100 * s(m) - 1.274 * s(2.0 * d - mm) - 0.658 * s(2.0 * d)
            - 0.214 * s(2.0 * mm)
            - 0.110 * s(d);
        let elongation = deg(180.0 - i);
        let illumination = (1.0 + i.to_radians().cos()) / 2.0;
        Moon { elongation, illumination }
    }

    /// Index into [`PHASES`].
    fn phase(&self) -> usize {
        let e = self.elongation;
        for (k, centre) in [0.0, 90.0, 180.0, 270.0, 360.0].into_iter().enumerate() {
            if (e - centre).abs() <= PRINCIPAL {
                return (k * 2) % 8;
            }
        }
        // Between two principal phases: the odd one in between.
        (e / 90.0).floor() as usize * 2 + 1
    }

    pub fn emoji(&self) -> &'static str {
        PHASES[self.phase()].0
    }

    pub fn name(&self) -> &'static str {
        PHASES[self.phase()].1
    }

    /// `🌔 Waxing gibbous, 78%`
    pub fn line(&self) -> String {
        format!("{} {}, {:.0}%", self.emoji(), self.name(), self.illumination * 100.0)
    }
}

/// The moon at noon of `day` in `tz`: the line for that day's note.
pub fn line_for<Z: TimeZone>(day: NaiveDate, tz: &Z) -> String {
    let noon = day.and_hms_opt(12, 0, 0).unwrap();
    let t = tz.from_local_datetime(&noon).earliest().map_or_else(|| noon.and_utc(), |t| t.with_timezone(&Utc));
    Moon::at(t).line()
}

/// A new or full moon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    New,
    Full,
}

/// The moment `day` starts in `tz` (its first valid local time).
fn start_of<Z: TimeZone>(day: NaiveDate, tz: &Z) -> DateTime<Utc> {
    let midnight = day.and_hms_opt(0, 0, 0).unwrap();
    (0..4)
        .find_map(|h| tz.from_local_datetime(&(midnight + chrono::Duration::hours(h))).earliest())
        .map_or_else(|| midnight.and_utc(), |t| t.with_timezone(&Utc))
}

/// The new or full moon that happens during `day` in `tz`, if one does:
/// the moon's elongation passes 0° (new) or 180° (full) between the start
/// of the day and the next. It moves 11–15° a day, so each one falls on
/// exactly one day.
pub fn event_on<Z: TimeZone>(day: NaiveDate, tz: &Z) -> Option<Event> {
    let a = Moon::at(start_of(day, tz)).elongation;
    let b = Moon::at(start_of(day.succ_opt()?, tz)).elongation;
    if b < a {
        Some(Event::New)
    } else if a < 180.0 && b >= 180.0 {
        Some(Event::Full)
    } else {
        None
    }
}

/// Is `line` a moon line as [`Moon::line`] writes it?
pub fn is_line(line: &str) -> bool {
    let line = line.trim();
    PHASES.iter().any(|(emoji, name)| {
        line.strip_prefix(emoji)
            .and_then(|r| r.strip_prefix(' '))
            .and_then(|r| r.strip_prefix(name))
            .and_then(|r| r.strip_prefix(", "))
            .and_then(|r| r.strip_suffix('%'))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> Moon {
        Moon::at(Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap())
    }

    #[test]
    fn known_phases() {
        // Times from timeanddate.com (UTC).
        let new = at(2024, 4, 8, 18, 21); // the total solar eclipse
        assert!(new.illumination < 0.005, "{new:?}");
        assert_eq!(new.name(), "New moon");
        let first = at(2024, 4, 15, 19, 13);
        assert!((first.illumination - 0.5).abs() < 0.01, "{first:?}");
        assert_eq!(first.name(), "First quarter");
        let full = at(2024, 4, 23, 23, 49);
        assert!(full.illumination > 0.995, "{full:?}");
        assert_eq!(full.emoji(), "🌕");
        let last = at(2024, 5, 1, 11, 27);
        assert!((last.illumination - 0.5).abs() < 0.01, "{last:?}");
        assert_eq!(last.name(), "Last quarter");
    }

    #[test]
    fn between_phases() {
        assert_eq!(at(2024, 4, 12, 0, 0).name(), "Waxing crescent");
        assert_eq!(at(2024, 4, 19, 0, 0).name(), "Waxing gibbous");
        assert_eq!(at(2024, 4, 27, 0, 0).name(), "Waning gibbous");
        assert_eq!(at(2024, 5, 4, 0, 0).name(), "Waning crescent");
        // Hours before the next new moon, it's new again.
        assert_eq!(at(2024, 5, 8, 0, 0).name(), "New moon");
    }

    #[test]
    fn new_and_full_moon_days() {
        let d = |y, m, dd| NaiveDate::from_ymd_opt(y, m, dd).unwrap();
        // New 8 April 2024 18:21 UTC, full 23 April 23:49 UTC.
        assert_eq!(event_on(d(2024, 4, 8), &Utc), Some(Event::New));
        assert_eq!(event_on(d(2024, 4, 23), &Utc), Some(Event::Full));
        // In Barcelona (UTC+2) that full moon is on the 24th.
        let bcn = chrono::FixedOffset::east_opt(2 * 3600).unwrap();
        assert_eq!(event_on(d(2024, 4, 23), &bcn), None);
        assert_eq!(event_on(d(2024, 4, 24), &bcn), Some(Event::Full));
        // Exactly one of each in a lunar month.
        let days: Vec<_> = (0..30).filter_map(|i| event_on(d(2024, 4, 1) + chrono::Duration::days(i), &Utc)).collect();
        assert_eq!(days, vec![Event::New, Event::Full]);
    }

    #[test]
    fn lines() {
        let line = line_for(NaiveDate::from_ymd_opt(2024, 4, 23).unwrap(), &Utc);
        assert_eq!(line, "🌕 Full moon, 100%");
        assert!(is_line(&line));
        assert!(is_line("🌔 Waxing gibbous, 78%\n"));
        assert!(!is_line("🌔 Waxing gibbous, 78% and a walk"));
        assert!(!is_line("Full moon, 100%"));
        assert!(!is_line("🌕 Full moon, %"));
    }
}

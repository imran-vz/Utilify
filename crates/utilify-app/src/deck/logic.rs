//! The deck's arithmetic: how steppers step and pickers wrap. No drawing.

use utilify_core::sensors::Sensor;

/// Constant fan speeds move in steps of this many rpm.
pub const RPM_STEP: f32 = 100.0;
/// Curve temperatures move in steps of this many °C, within this range.
pub const TEMP_STEP: f32 = 1.0;
pub const TEMP_MIN: f32 = 20.0;
pub const TEMP_MAX: f32 = 110.0;
/// Names longer than this are cut short in pickers.
pub const PICKER_CHARS: usize = 24;
/// The custom keep-awake length to start from, and the longest, in minutes.
pub const FOR_DEFAULT: u32 = 90;
pub const FOR_MAX: u32 = 24 * 60;
/// End times move in steps of this many minutes.
pub const UNTIL_STEP: u16 = 15;
/// Storage thresholds move in steps of this many percent.
pub const STORAGE_STEP: u8 = 5;

/// The next custom keep-awake length: 5-minute steps up to an hour, then
/// 15. `None` at either end.
pub fn for_step(mins: u32, up: bool) -> Option<u32> {
    let next = match (up, mins) {
        (true, m) if m < 60 => m + 5,
        (true, m) => m + 15,
        (false, m) if m <= 60 => m.checked_sub(5)?,
        (false, m) => m - 15,
    };
    (5..=FOR_MAX).contains(&next).then_some(next)
}

/// The next end time, in minutes after midnight: quarter-hour steps round
/// the clock, snapping to the grid first.
pub fn until_step(minute: u16, up: bool) -> u16 {
    let m = minute - minute % UNTIL_STEP;
    if up {
        (m + UNTIL_STEP) % 1440
    } else if m == minute {
        (m + 1440 - UNTIL_STEP) % 1440
    } else {
        m
    }
}

/// The end time offered first: the first whole hour at least 30 minutes
/// after `now_secs` (seconds since local midnight).
pub fn default_until(now_secs: u32) -> u16 {
    let now = now_secs / 60;
    ((now + 30).div_ceil(60) * 60 % 1440) as u16
}

/// The next constant speed on the 100 rpm grid, inside the fan's range.
pub fn rpm_step(rpm: f32, min: f32, max: f32, up: bool) -> Option<f32> {
    let next = if up {
        (rpm / RPM_STEP).floor() * RPM_STEP + RPM_STEP
    } else {
        (rpm / RPM_STEP).ceil() * RPM_STEP - RPM_STEP
    };
    let next = next.clamp(min, max);
    ((next - rpm).abs() >= 1.0).then_some(next)
}

/// `CPU Performance Cores (av…`.
pub fn short(name: &str) -> String {
    if name.chars().count() <= PICKER_CHARS {
        return name.to_string();
    }
    let mut s: String = name.chars().take(PICKER_CHARS - 1).collect();
    s.push('…');
    s
}

/// The sensor before or after `id` in the list, wrapping round.
pub fn cycle<'a>(list: &'a [Sensor], id: &str, up: bool) -> Option<&'a Sensor> {
    if list.is_empty() {
        return None;
    }
    let n = list.len();
    Some(match list.iter().position(|s| s.id == id) {
        Some(i) if up => &list[(i + 1) % n],
        Some(i) => &list[(i + n - 1) % n],
        None => &list[0],
    })
}

/// The index before or after `i` among `n` things, wrapping round.
pub fn wrap(i: usize, n: usize, up: bool) -> usize {
    if n == 0 {
        0
    } else if up {
        (i + 1) % n
    } else {
        (i + n - 1) % n
    }
}

/// The storage thresholds one step away, as (warning, critical) percent:
/// `which` picks the one that moves. `None` when the step would cross the
/// other threshold or leave 5..=95.
pub fn storage_step(warn: u8, critical: u8, critical_moves: bool, up: bool) -> Option<(u8, u8)> {
    let s = STORAGE_STEP;
    match (critical_moves, up) {
        (false, false) => (warn > s).then(|| (warn - s, critical)),
        (false, true) => (warn + s < critical).then(|| (warn + s, critical)),
        (true, false) => (critical > warn + s).then(|| (warn, critical - s)),
        (true, true) => (critical + s <= 95).then(|| (warn, critical + s)),
    }
}

/// A rate as number and unit: `("7.60", "MB/s")`.
pub fn rate_parts(bytes_per_sec: f64) -> (String, String) {
    let text = utilify_core::format::rate(bytes_per_sec);
    match text.split_once(' ') {
        Some((n, u)) => (n.to_string(), u.to_string()),
        None => (text, String::new()),
    }
}

/// How full a temperature gauge is: 30°C empty, 100°C full, as the strip.
pub fn temp_level(celsius: f32) -> f32 {
    utilify_core::strip::temp_level(celsius)
}

#[cfg(test)]
mod tests {
    use super::*;
    use utilify_core::sensors::SensorGroup;

    #[test]
    fn custom_length_steps() {
        assert_eq!(for_step(5, false), None);
        assert_eq!(for_step(5, true), Some(10));
        assert_eq!(for_step(55, true), Some(60));
        assert_eq!(for_step(60, true), Some(75));
        assert_eq!(for_step(60, false), Some(55));
        assert_eq!(for_step(75, false), Some(60));
        assert_eq!(for_step(24 * 60, true), None);
    }

    #[test]
    fn end_time_steps_wrap_round_the_clock() {
        assert_eq!(until_step(23 * 60 + 45, true), 0);
        assert_eq!(until_step(0, false), 23 * 60 + 45);
        // Off the grid: snap to it first.
        assert_eq!(until_step(9 * 60 + 7, true), 9 * 60 + 15);
        assert_eq!(until_step(9 * 60 + 7, false), 9 * 60);
    }

    #[test]
    fn the_first_end_time_is_a_whole_hour_at_least_half_an_hour_away() {
        assert_eq!(default_until(9 * 3600), 10 * 60);
        assert_eq!(default_until(9 * 3600 + 31 * 60), 11 * 60);
        assert_eq!(default_until(23 * 3600 + 45 * 60), 60);
    }

    #[test]
    fn rpm_steps_snap_to_the_grid_inside_the_range() {
        assert_eq!(rpm_step(3000., 1200., 5700., true), Some(3100.));
        assert_eq!(rpm_step(3000., 1200., 5700., false), Some(2900.));
        assert_eq!(rpm_step(3050., 1200., 5700., true), Some(3100.));
        assert_eq!(rpm_step(3050., 1200., 5700., false), Some(3000.));
        assert_eq!(rpm_step(5650., 1200., 5700., true), Some(5700.));
        assert_eq!(rpm_step(5700., 1200., 5700., true), None);
        assert_eq!(rpm_step(1250., 1200., 5700., false), Some(1200.));
        assert_eq!(rpm_step(1200., 1200., 5700., false), None);
    }

    #[test]
    fn sensor_picker_wraps_and_names_are_cut() {
        let s = |id: &str| Sensor {
            id: id.into(),
            name: id.into(),
            group: SensorGroup::Cpu,
            celsius: 40.,
        };
        let list = [s("a"), s("b"), s("c")];
        assert_eq!(cycle(&list, "c", true).unwrap().id, "a");
        assert_eq!(cycle(&list, "a", false).unwrap().id, "c");
        assert_eq!(cycle(&list, "gone", true).unwrap().id, "a");
        assert!(cycle(&[], "a", true).is_none());
        assert_eq!(short("CPU Core Average"), "CPU Core Average");
        assert_eq!(
            short("CPU Performance Cores (average)"),
            "CPU Performance Cores (…"
        );
        assert_eq!(wrap(2, 3, true), 0);
        assert_eq!(wrap(0, 3, false), 2);
        assert_eq!(wrap(0, 0, true), 0);
    }

    #[test]
    fn storage_thresholds_stay_in_order_and_in_range() {
        assert_eq!(storage_step(80, 90, false, true), Some((85, 90)));
        assert_eq!(storage_step(85, 90, false, true), None);
        assert_eq!(storage_step(5, 90, false, false), None);
        assert_eq!(storage_step(80, 90, true, false), Some((80, 85)));
        assert_eq!(storage_step(80, 85, true, false), None);
        assert_eq!(storage_step(80, 95, true, true), None);
        assert_eq!(storage_step(80, 90, true, true), Some((80, 95)));
    }

    #[test]
    fn rates_split_into_number_and_unit() {
        let (n, u) = rate_parts(7_600_000.0);
        assert_eq!(u, "MB/s");
        assert!(n.starts_with("7.6"));
    }
}

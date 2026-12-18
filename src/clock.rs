//! Simulation seconds relative to 2000-01-01 12:00 UTC. Each civil day
//! has 86400 seconds. No system clock, timezone, or network dependency.
use crate::planet::{Frame, Lighting};

pub const DAY: f64 = 86400.;
pub const MAX_RATE: f64 = 86400.;
const LIMIT: f64 = 73048.5 * DAY; // 2200-01-01 00:00
const FIRST: f64 = -73048.5 * DAY; // 1800-01-01 00:00

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clock {
    pub seconds: f64,
    pub rate: f64,
    pub paused: bool,
    pub frame: Frame,
    pub lighting: Lighting,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            seconds: 0.,
            rate: 1.,
            paused: true,
            frame: Frame::Body,
            lighting: Lighting::Manual,
        }
    }
}

impl Clock {
    pub fn valid(self) -> bool {
        (FIRST..LIMIT).contains(&self.seconds) && (1.0..=MAX_RATE).contains(&self.rate)
    }

    pub fn advance(&mut self, dt: f64, residual: &mut f64) {
        if self.paused || dt == 0. {
            return;
        }
        // Keep sub-frame fractions even at dates far from the epoch.
        let step = dt * self.rate - *residual;
        let next = self.seconds + step;
        *residual = (next - self.seconds) - step;
        self.seconds = next;
        if next >= LIMIT {
            self.seconds = LIMIT.next_down();
            self.paused = true;
            *residual = 0.;
        }
    }
}

fn months(year: i32) -> [i32; 12] {
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    [
        31,
        28 + i32::from(leap),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ]
}

fn jan1(year: i32) -> i32 {
    let y = year - 1;
    365 * y + y / 4 - y / 100 + y / 400
}

pub fn parse_utc(s: &str) -> Option<f64> {
    if s.len() != 20
        || !s.bytes().zip(b"0000-00-00T00:00:00Z").all(|(c, mask)| {
            if *mask == b'0' {
                c.is_ascii_digit()
            } else {
                c.to_ascii_uppercase() == *mask
            }
        })
    {
        return None;
    }
    let number = |range: std::ops::Range<usize>| s[range].parse::<i32>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)? as usize, number(8..10)?);
    let (h, m, sec) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let lengths = months(year);
    if !(1800..2200).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=lengths[month - 1]).contains(&day)
        || h >= 24
        || m >= 60
        || sec >= 60
    {
        return None;
    }
    let days = jan1(year) - jan1(2000) + lengths[..month - 1].iter().sum::<i32>() + day - 1;
    Some(f64::from(days) * DAY + f64::from((h - 12) * 3600 + m * 60 + sec))
}

pub fn utc(seconds: f64) -> String {
    let t = seconds.floor() as i64 + 43200;
    let date = t.div_euclid(86400) as i32 + jan1(2000);
    let mut year = (date as f64 / 365.2425) as i32 + 1;
    while date < jan1(year) {
        year -= 1;
    }
    while date >= jan1(year + 1) {
        year += 1;
    }
    let mut d = date - jan1(year);
    let mut month = 1;
    for length in months(year) {
        if d < length {
            break;
        }
        month += 1;
        d -= length;
    }
    let s = t.rem_euclid(86400);
    format!(
        "{year}-{month:02}-{:02}T{:02}:{:02}:{:02}Z",
        d + 1,
        s / 3600,
        s / 60 % 60,
        s % 60
    )
}

#[test]
fn calendar_and_bounds() {
    assert_eq!(parse_utc("2000-01-01T12:00:00Z"), Some(0.));
    assert_eq!(utc(FIRST), "1800-01-01T00:00:00Z");
    assert_eq!(utc(LIMIT - 1.), "2199-12-31T23:59:59Z");
    for t in [
        "1999-12-31T23:59:59Z",
        "2000-02-29T10:03:59Z",
        "2026-12-18T00:00:00Z",
    ] {
        assert_eq!(utc(parse_utc(t).unwrap()), t);
    }
    for t in [
        "1900-02-29T00:00:00Z",
        "2100-02-29T00:00:00Z",
        "2026-01-01T24:00:00Z",
        "2026-01-01T00:00:60Z",
        "2000-01-01",
    ] {
        assert_eq!(parse_utc(t), None);
    }
}

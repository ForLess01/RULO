//! Waiting for a usage limit to reset, and what may be done when it does.

use rulo_agents::usage_limit::{UsageLimit, WallTime};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Agents round the time they give, so a moment later is safer.
pub const RESET_MARGIN: Duration = Duration::from_secs(60);
/// A task nobody has looked at for longer than this is not picked up again.
pub const LONGEST_WAIT: Duration = Duration::from_secs(24 * 3600);
/// Reaching the limit again this soon after continuing means the reset did not happen.
pub const RETRY_GAP: Duration = Duration::from_secs(10 * 60);
/// The short limits last five hours; a time of day further away than this has already passed.
const SHORT_LIMIT: i64 = 5 * 3600 + 1800;
const JUST_PASSED: i64 = 15 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitWait {
    pub notice: String,
    pub seen_at: SystemTime,
    pub resets_at: SystemTime,
    /// The limit stopped a turn that RULO saw running.
    pub interrupted: bool,
    pub handled_by_agent: bool,
}

impl LimitWait {
    pub fn new(limit: UsageLimit, interrupted: bool, now: SystemTime) -> Option<Self> {
        Some(Self {
            resets_at: reset_time(&limit, now)?,
            notice: limit.notice,
            seen_at: now,
            interrupted,
            handled_by_agent: limit.handled_by_agent,
        })
    }

    /// Whether the interrupted task may go on by itself.
    pub fn may_continue(&self) -> bool {
        self.interrupted
            && !self.handled_by_agent
            && self
                .resets_at
                .duration_since(self.seen_at)
                .is_ok_and(|wait| wait <= LONGEST_WAIT)
    }

    pub fn is_over(&self, now: SystemTime) -> bool {
        now >= self.resets_at + RESET_MARGIN
    }
}

/// `15:30`, or `Dec 20, 22:00` when it is not today.
pub fn clock(at: SystemTime, now: SystemTime) -> String {
    let (at, now) = (civil(epoch(at)), civil(epoch(now)));
    let time = format!("{:02}:{:02}", at.hour, at.minute);
    if (at.year, at.month, at.day) == (now.year, now.month, now.day) {
        return time;
    }
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = MONTHS[(at.month as usize - 1).min(11)];
    format!("{month} {}, {time}", at.day)
}

fn epoch(at: SystemTime) -> i64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn reset_time(limit: &UsageLimit, now: SystemTime) -> Option<SystemTime> {
    let at = resolve(limit.resets?, &limit.notice, epoch(now), civil)?;
    Some(UNIX_EPOCH + Duration::from_secs(u64::try_from(at).ok()?))
}

fn resolve(wall: WallTime, notice: &str, now: i64, local: impl Fn(i64) -> Civil) -> Option<i64> {
    let today = local(now);
    let on = |year, month, day| {
        let civil = Civil {
            year,
            month,
            day,
            hour: wall.hour,
            minute: wall.minute,
            second: 0,
        };
        to_epoch(civil, now, &local)
    };
    if let Some((year, month, day)) = wall.date {
        if let Some(year) = year {
            return Some(on(year, month, day));
        }
        // Without a year it is the closest one: `Jan 2` read in December is next year's.
        return (today.year - 1..=today.year + 1)
            .map(|year| on(year, month, day))
            .min_by_key(|at| (at - now).abs());
    }
    let at = on(today.year, today.month, today.day);
    // A moment ago is not tomorrow: the notice was read just after its time.
    if at + JUST_PASSED > now {
        return Some(at);
    }
    let tomorrow = local(now + 86_400);
    let next = on(tomorrow.year, tomorrow.month, tomorrow.day);
    let far = next - now > SHORT_LIMIT && !notice.to_ascii_lowercase().contains("weekly");
    Some(if far { at } else { next })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Civil {
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
}

impl Civil {
    /// Seconds since the epoch if this were the time in UTC.
    fn as_utc(self) -> i64 {
        // Howard Hinnant's days_from_civil: years start in March, so leap days come last.
        let year = i64::from(self.year) - i64::from(self.month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year.rem_euclid(400);
        let month = (i64::from(self.month) + 9) % 12;
        let day_of_year = (153 * month + 2) / 5 + i64::from(self.day) - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        let days = era * 146_097 + day_of_era - 719_468;
        days * 86_400
            + i64::from(self.hour) * 3600
            + i64::from(self.minute) * 60
            + i64::from(self.second)
    }
}

/// The instant at which local clocks show `civil`, near `now`.
fn to_epoch(civil: Civil, now: i64, local: &impl Fn(i64) -> Civil) -> i64 {
    let offset_at = |at: i64| local(at).as_utc() - at;
    let guess = civil.as_utc() - offset_at(now);
    // The clocks may change between now and then.
    civil.as_utc() - offset_at(guess)
}

fn civil(epoch: i64) -> Civil {
    // SAFETY: `tm` is plain data, valid when zeroed, and both pointers live through the call.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let at = epoch as libc::time_t;
        #[cfg(unix)]
        libc::localtime_r(&at, &mut tm);
        #[cfg(windows)]
        libc::localtime_s(&mut tm, &at);
        tm
    };
    Civil {
        year: tm.tm_year + 1900,
        month: tm.tm_mon as u32 + 1,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        second: tm.tm_sec as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// UTC-5 all year, like Lima.
    fn lima(epoch: i64) -> Civil {
        from_utc(epoch - 5 * 3600)
    }

    fn from_utc(at: i64) -> Civil {
        let days = at.div_euclid(86_400);
        let second = at.rem_euclid(86_400) as u32;
        let mut year = 1970 + (days / 366) as i32;
        let start = |year, month| {
            Civil {
                year,
                month,
                day: 1,
                hour: 0,
                minute: 0,
                second: 0,
            }
            .as_utc()
                / 86_400
        };
        while start(year + 1, 1) <= days {
            year += 1;
        }
        let month = (1..=12).rev().find(|m| start(year, *m) <= days).unwrap();
        Civil {
            year,
            month,
            day: (days - start(year, month)) as u32 + 1,
            hour: second / 3600,
            minute: second / 60 % 60,
            second: second % 60,
        }
    }

    /// 2026-12-23 at the given time in Lima.
    fn dec_23(hour: i64, minute: i64) -> i64 {
        1_798_002_000 + hour * 3600 + minute * 60
    }

    fn wall(hour: u32, minute: u32) -> WallTime {
        WallTime {
            date: None,
            hour,
            minute,
        }
    }

    #[test]
    fn a_time_of_day_is_the_next_one_unless_it_has_passed() {
        assert_eq!(
            lima(dec_23(0, 0)),
            Civil {
                year: 2026,
                month: 12,
                day: 23,
                hour: 0,
                minute: 0,
                second: 0
            }
        );
        let at = |w, notice, now| resolve(w, notice, now, lima).unwrap();
        let short = "You've hit your 5-hour limit";
        assert_eq!(at(wall(15, 30), short, dec_23(12, 0)), dec_23(15, 30));
        // Read a moment after its time, also in a weekly notice, it has passed.
        for notice in [short, "You've hit your weekly limit"] {
            assert_eq!(at(wall(15, 30), notice, dec_23(15, 35)), dec_23(15, 30));
        }
        // Late at night the reset is tomorrow morning.
        assert_eq!(at(wall(2, 10), short, dec_23(22, 0)), dec_23(26, 10));
        // An old notice in a chat opened later is over, not almost a day away.
        assert_eq!(at(wall(15, 30), short, dec_23(17, 0)), dec_23(15, 30));
        let weekly = "You've hit your weekly limit";
        assert_eq!(at(wall(15, 0), weekly, dec_23(17, 0)), dec_23(39, 0));
    }

    #[test]
    fn a_date_without_a_year_is_the_closest_one() {
        let on = |month, day, now| {
            let date = Some((None, month, day));
            let at = resolve(
                WallTime {
                    date,
                    ..wall(22, 0)
                },
                "",
                now,
                lima,
            )
            .unwrap();
            lima(at)
        };
        let next = on(1, 2, dec_23(9, 0));
        assert_eq!(
            (next.year, next.month, next.day, next.hour),
            (2027, 1, 2, 22)
        );
        let past = on(12, 20, dec_23(9, 0));
        assert_eq!((past.year, past.day), (2026, 20));
    }

    #[test]
    fn a_clock_change_on_the_way_does_not_move_the_reset() {
        // One hour is added at 02:00 on this day.
        let jump = dec_23(2, 0);
        let local = |at: i64| lima(if at >= jump { at + 3600 } else { at });
        let at = resolve(wall(4, 0), "", dec_23(1, 0), local).unwrap();
        let shown = local(at);
        assert_eq!((shown.hour, shown.minute), (4, 0));
    }

    #[test]
    fn local_times_agree_with_the_system() {
        for at in [0, 951_782_400, 1_798_002_000, 1_814_400_000] {
            let shown = civil(at);
            assert_eq!(to_epoch(shown, at, &civil), at);
        }
    }

    #[test]
    fn only_an_interrupted_task_within_a_day_goes_on() {
        let now = SystemTime::now();
        let wait = |hours: u64| LimitWait {
            notice: String::new(),
            seen_at: now,
            resets_at: now + Duration::from_secs(hours * 3600),
            interrupted: true,
            handled_by_agent: false,
        };
        assert!(wait(4).may_continue());
        assert!(!wait(30).may_continue());
        assert!(
            !LimitWait {
                interrupted: false,
                ..wait(4)
            }
            .may_continue()
        );
        assert!(
            !LimitWait {
                handled_by_agent: true,
                ..wait(4)
            }
            .may_continue()
        );
        assert!(!wait(1).is_over(now + Duration::from_secs(3600)));
        assert!(wait(1).is_over(now + Duration::from_secs(3661)));
    }
}

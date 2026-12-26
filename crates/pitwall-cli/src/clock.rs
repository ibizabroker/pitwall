use pitwall_core::units::UnixMillis;

const DAY_S: i64 = 86_400;
const EPOCH_IS_THURSDAY: i64 = 4;
const EPOCH_FROM_MARCH_OF_YEAR_0: i64 = 719_468;
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

#[derive(Clone, Copy)]
pub struct Clock(pub fn(i64) -> i64);

impl Default for Clock {
    fn default() -> Self {
        Self(system_offset)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Local {
    pub day: i64,
    pub hour: u8,
    pub minute: u8,
}

impl Clock {
    pub fn local(self, at: UnixMillis) -> Local {
        let utc = i64::try_from(at.0 / 1000).unwrap_or(i64::MAX / 2);
        let wall = utc + (self.0)(utc);
        let second = wall.rem_euclid(DAY_S);
        Local {
            day: wall.div_euclid(DAY_S),
            hour: u8::try_from(second / 3600).unwrap_or(0),
            minute: u8::try_from(second % 3600 / 60).unwrap_or(0),
        }
    }

    pub fn start_of(self, day: i64) -> UnixMillis {
        let midnight = day * DAY_S;
        let guess = midnight - (self.0)(midnight);
        let start = midnight - (self.0)(guess);
        let on_day = (start + (self.0)(start)).div_euclid(DAY_S) == day;
        let start = if on_day { start } else { guess };
        UnixMillis(u64::try_from(start).unwrap_or(0) * 1000)
    }

    pub fn time(self, at: UnixMillis) -> String {
        self.stamp(at).replace(":00", "")
    }

    pub fn stamp(self, at: UnixMillis) -> String {
        let Local { hour, minute, .. } = self.local(at);
        let half = if hour < 12 { "AM" } else { "PM" };
        let hour = match hour % 12 {
            0 => 12,
            hour => hour,
        };
        format!("{hour}:{minute:02} {half}")
    }

    pub fn day_name(self, at: UnixMillis, now: UnixMillis) -> String {
        let (day, today) = (self.local(at).day, self.local(now).day);
        match day - today {
            0 => "today".into(),
            1 => "tomorrow".into(),
            -1 => "yesterday".into(),
            -6..=6 => weekday(day).into(),
            _ => date(day),
        }
    }
}

pub fn rough(at: UnixMillis) -> UnixMillis {
    const QUARTER: u64 = 15 * 60_000;
    UnixMillis((at.0 + QUARTER / 2) / QUARTER * QUARTER)
}

pub fn weekday(day: i64) -> &'static str {
    let index = usize::try_from((day + EPOCH_IS_THURSDAY).rem_euclid(7)).unwrap_or(0);
    DAYS[index]
}

pub fn date(day: i64) -> String {
    let from_march = day + EPOCH_FROM_MARCH_OF_YEAR_0;
    let of_era = from_march.rem_euclid(146_097);
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let of_month = of_year - (153 * month + 2) / 5 + 1;
    let index = usize::try_from((month + 2) % 12).unwrap_or(0);
    format!("{} {of_month}", MONTHS[index])
}

fn system_offset(at: i64) -> i64 {
    let at: libc::time_t = at;
    let mut parts = std::mem::MaybeUninit::<libc::tm>::uninit();
    let done = unsafe { libc::localtime_r(&raw const at, parts.as_mut_ptr()) };
    if done.is_null() {
        return 0;
    }
    unsafe { parts.assume_init() }.tm_gmtoff
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3600;
    const SPRING: i64 = 1_772_964_000;
    const AUTUMN: i64 = 1_793_523_600;

    fn california() -> Clock {
        Clock(|at| {
            let summer = (SPRING..AUTUMN).contains(&at);
            if summer { -7 * HOUR } else { -8 * HOUR }
        })
    }

    fn ms(seconds: i64) -> UnixMillis {
        UnixMillis(u64::try_from(seconds).unwrap() * 1000)
    }

    #[test]
    fn a_time_reads_the_way_a_person_says_it() {
        let utc = Clock(|_| 0);
        assert_eq!(utc.time(ms(0)), "12 AM");
        assert_eq!(utc.time(ms(12 * HOUR)), "12 PM");
        assert_eq!(utc.time(ms(14 * HOUR + 38 * 60)), "2:38 PM");
        assert_eq!(utc.time(rough(ms(15 * HOUR + 4 * 60))), "3 PM");
        assert_eq!(utc.stamp(ms(5 * HOUR)), "5:00 AM");
        assert_eq!(utc.time(rough(ms(15 * HOUR + 40 * 60))), "3:45 PM");
    }

    #[test]
    fn days_and_dates_follow_the_calendar() {
        let day = |seconds: i64| seconds / DAY_S;
        assert_eq!((weekday(0), date(0)), ("Thursday", "Jan 1".into()));
        assert_eq!(date(day(1_709_164_800)), "Feb 29");
        assert_eq!(date(day(1_709_251_200)), "Mar 1");
        assert_eq!(
            (weekday(day(1_798_000_000)), date(day(1_798_000_000))),
            ("Wednesday", "Dec 23".into())
        );
        assert_eq!(date(day(1_798_761_599)), "Dec 31");
    }

    #[test]
    fn a_day_is_named_from_where_the_user_is() {
        let clock = california();
        let now = ms(AUTUMN + 20 * HOUR);
        assert_eq!(clock.day_name(now, now), "today");
        assert_eq!(clock.day_name(ms(AUTUMN + 24 * HOUR), now), "tomorrow");
        assert_eq!(clock.day_name(ms(AUTUMN - 3 * HOUR), now), "yesterday");
        assert_eq!(clock.day_name(ms(AUTUMN + 72 * HOUR), now), "Wednesday");
        assert_eq!(clock.day_name(ms(AUTUMN + 9 * 24 * HOUR), now), "Nov 10");
    }

    #[test]
    fn midnights_stay_on_midnight_when_the_clocks_change() {
        let clock = california();
        for change in [SPRING, AUTUMN] {
            let day = clock.local(ms(change)).day;
            for day in day - 1..=day + 2 {
                let start = clock.local(clock.start_of(day));
                assert_eq!(
                    start,
                    Local {
                        day,
                        hour: 0,
                        minute: 0
                    }
                );
            }
        }
        let day = clock.local(ms(AUTUMN)).day;
        let long = clock.start_of(day + 1).0 - clock.start_of(day).0;
        assert_eq!(long, 25 * 3_600_000);
    }

    #[test]
    fn a_day_without_a_midnight_starts_when_the_clocks_have_changed() {
        const CHANGE: i64 = 1_772_920_800;
        let clock = Clock(|at| if at < CHANGE { 2 * HOUR } else { 3 * HOUR });
        let day = clock.local(ms(CHANGE)).day;
        assert_eq!(clock.start_of(day), ms(CHANGE));
        assert_eq!(clock.local(ms(CHANGE)).hour, 1);
        assert_eq!(clock.local(ms(CHANGE - 1)).day, day - 1);
    }

    #[test]
    fn the_system_clock_answers_with_a_real_offset() {
        let offset = system_offset(1_798_000_000);
        assert!((-12 * HOUR..=14 * HOUR).contains(&offset) && offset % 900 == 0);
    }
}

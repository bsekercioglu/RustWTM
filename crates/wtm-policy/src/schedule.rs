//! When a rule applies at all: on battery or plugged in, at certain hours,
//! on certain days.

use std::fmt;

use serde::Deserialize;

/// The local time and power source, read by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    /// Minutes since local midnight, 0..1440.
    pub minute: u16,
    pub day: Day,
    /// `None` while unknown: rules for either power source then wait.
    pub on_battery: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Day {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Day {
    pub const ALL: [Day; 7] = [
        Day::Mon,
        Day::Tue,
        Day::Wed,
        Day::Thu,
        Day::Fri,
        Day::Sat,
        Day::Sun,
    ];

    /// From Windows' numbering, where 0 is Sunday.
    pub fn from_sunday(day: u16) -> Self {
        Self::ALL[(usize::from(day) + 6) % 7]
    }

    fn previous(self) -> Self {
        Self::ALL[(self as usize + 6) % 7]
    }

    /// As written in the configuration.
    pub(crate) fn key(self) -> &'static str {
        ["mon", "tue", "wed", "thu", "fri", "sat", "sun"][self as usize]
    }

    /// The English short name, which the window translates.
    pub fn label(self) -> &'static str {
        ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][self as usize]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerIs {
    Battery,
    PluggedIn,
}

impl PowerIs {
    pub(crate) fn key(self) -> &'static str {
        match self {
            PowerIs::Battery => "battery",
            PowerIs::PluggedIn => "plugged_in",
        }
    }

    /// The English name, which the window translates.
    pub fn label(self) -> &'static str {
        match self {
            PowerIs::Battery => "On battery",
            PowerIs::PluggedIn => "Plugged in",
        }
    }
}

/// A part of the day, `"09:00-18:00"`; the end is not included. An end
/// before the start is on the next day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Hours {
    /// Minutes since midnight.
    pub from: u16,
    pub to: u16,
}

impl Hours {
    /// Whether the end is on the day after the start.
    pub fn overnight(self) -> bool {
        self.to < self.from
    }
}

/// `"09:30"` as minutes since midnight.
pub fn parse_clock(text: &str) -> Option<u16> {
    let (hour, minute) = text.trim().split_once(':')?;
    let number = |s: &str| {
        ((1..=2).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u16>().ok())
            .flatten()
    };
    let (hour, minute) = (number(hour)?, number(minute)?);
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

/// Minutes since midnight as `"09:30"`.
pub fn format_clock(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

impl TryFrom<String> for Hours {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.split_once('-')
            .and_then(|(from, to)| {
                Some(Hours {
                    from: parse_clock(from)?,
                    to: parse_clock(to)?,
                })
            })
            .ok_or_else(|| format!("hours must look like \"09:00-18:00\", got \"{text}\""))
    }
}

impl fmt::Display for Hours {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", format_clock(self.from), format_clock(self.to))
    }
}

/// A rule's `only`: everything given must be true for the rule to apply.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Only {
    pub power: Option<PowerIs>,
    pub hours: Option<Hours>,
    /// Empty for every day. Hours past midnight belong to the day they
    /// started on.
    pub days: Vec<Day>,
}

impl Only {
    /// Whether nothing is restricted.
    pub fn is_empty(&self) -> bool {
        self.power.is_none() && self.hours.is_none() && self.days.is_empty()
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.is_empty() {
            return Err("only needs `power`, `hours` and/or `days`".into());
        }
        if self.hours.is_some_and(|h| h.from == h.to) {
            return Err("only.hours must not start and end at the same time".into());
        }
        Ok(())
    }

    pub(crate) fn holds(&self, now: &Moment) -> bool {
        let power = self
            .power
            .is_none_or(|p| now.on_battery == Some(p == PowerIs::Battery));
        // The day the current stretch of hours started on, if inside one.
        let day = match self.hours {
            None => Some(now.day),
            Some(h) if h.overnight() => {
                if now.minute >= h.from {
                    Some(now.day)
                } else {
                    (now.minute < h.to).then(|| now.day.previous())
                }
            }
            Some(h) => (h.from..h.to).contains(&now.minute).then_some(now.day),
        };
        power && day.is_some_and(|d| self.days.is_empty() || self.days.contains(&d))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: Day, clock: &str) -> Moment {
        Moment {
            minute: parse_clock(clock).unwrap(),
            day,
            on_battery: Some(false),
        }
    }

    fn hours(text: &str) -> Option<Hours> {
        Some(Hours::try_from(text.to_owned()).unwrap())
    }

    #[test]
    fn working_hours_hold_on_their_days_without_the_end() {
        let only = Only {
            hours: hours("09:00-18:00"),
            days: Day::ALL[..5].to_vec(),
            ..Default::default()
        };
        for (day, clock, holds) in [
            (Day::Mon, "08:59", false),
            (Day::Mon, "09:00", true),
            (Day::Fri, "17:59", true),
            (Day::Fri, "18:00", false),
            (Day::Sat, "12:00", false),
        ] {
            assert_eq!(only.holds(&at(day, clock)), holds, "{day:?} {clock}");
        }
    }

    #[test]
    fn hours_past_midnight_belong_to_the_day_they_started_on() {
        let only = Only {
            hours: hours("22:00-06:00"),
            days: vec![Day::Sun],
            ..Default::default()
        };
        for (day, clock, holds) in [
            (Day::Sun, "05:00", false),
            (Day::Sun, "21:59", false),
            (Day::Sun, "22:00", true),
            (Day::Mon, "05:59", true),
            (Day::Mon, "06:00", false),
            (Day::Mon, "23:00", false),
        ] {
            assert_eq!(only.holds(&at(day, clock)), holds, "{day:?} {clock}");
        }
        // Midnight as the end.
        let evening = Only {
            hours: hours("18:00-00:00"),
            ..Default::default()
        };
        assert!(evening.holds(&at(Day::Tue, "23:59")));
        assert!(!evening.holds(&at(Day::Wed, "00:00")));
    }

    #[test]
    fn power_is_combined_with_the_rest() {
        let only = Only {
            power: Some(PowerIs::Battery),
            days: vec![Day::Mon],
            ..Default::default()
        };
        let plugged = at(Day::Mon, "12:00");
        let battery = Moment {
            on_battery: Some(true),
            ..plugged
        };
        assert!(!only.holds(&plugged));
        assert!(only.holds(&battery));
        assert!(!only.holds(&Moment {
            day: Day::Tue,
            ..battery
        }));
        let plugged_only = Only {
            power: Some(PowerIs::PluggedIn),
            ..Default::default()
        };
        assert!(plugged_only.holds(&plugged) && !plugged_only.holds(&battery));
        let unknown = Moment {
            on_battery: None,
            ..plugged
        };
        assert!(!plugged_only.holds(&unknown) && !only.holds(&unknown));
    }

    #[test]
    fn clocks_and_days_are_read_strictly() {
        assert_eq!(parse_clock("9:05"), Some(545));
        assert_eq!(format_clock(545), "09:05");
        for bad in ["24:00", "12:60", "12", "+1:00", "", "1:2:3", "012:00"] {
            assert_eq!(parse_clock(bad), None, "{bad}");
        }
        assert!(Hours::try_from("09:00".to_owned()).is_err());
        assert_eq!(hours("9:00 - 18:00").unwrap().to_string(), "09:00-18:00");
        assert_eq!(Day::from_sunday(0), Day::Sun);
        assert_eq!(Day::from_sunday(1), Day::Mon);
        assert_eq!(Day::from_sunday(6), Day::Sat);
        assert!(Only::default().validate().is_err());
        let same = Only {
            hours: hours("09:00-09:00"),
            ..Default::default()
        };
        assert!(same.validate().is_err());
    }
}

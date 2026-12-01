pub mod history;
pub mod store;

use jiff::{
    Timestamp,
    civil::Time,
    tz::{AmbiguousOffset, TimeZone},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Rule {
    Once {
        at: i64,
    },
    Interval {
        start: i64,
        seconds: u32,
    },
    Weekly {
        time: String,
        weekdays: Vec<u8>,
        time_zone: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CatchUp {
    Skip,
    Latest,
    All,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    Export {
        name: String,
        #[serde(default)]
        args: Value,
    },
    Agent {
        prompt: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Definition {
    pub id: String,
    pub title: String,
    pub description: String,
    pub rule: Rule,
    pub catch_up: CatchUp,
    #[serde(default)]
    pub allow_multiple_devices: bool,
    pub action: Action,
}

impl Definition {
    pub fn valid(&self, exports: &[String]) -> bool {
        super::valid_id(&self.id)
            && !self.title.trim().is_empty()
            && self.title.len() <= 256
            && self.description.len() <= 2048
            && self.rule.valid()
            && match &self.action {
                Action::Export { name, args } => {
                    exports.contains(name) && args.to_string().len() <= 32_768
                }
                Action::Agent { prompt } => !prompt.trim().is_empty() && prompt.len() <= 16_384,
            }
    }
}

pub fn current_zone() -> Option<String> {
    TimeZone::try_system().ok()?.iana_name().map(str::to_owned)
}

impl Rule {
    fn valid(&self) -> bool {
        match self {
            Self::Once { at } => Timestamp::from_millisecond(*at).is_ok(),
            Self::Interval { start, seconds } => {
                *seconds > 0 && Timestamp::from_millisecond(*start).is_ok()
            }
            Self::Weekly {
                time,
                weekdays,
                time_zone,
            } => {
                time.len() == 5
                    && time.parse::<Time>().is_ok()
                    && !weekdays.is_empty()
                    && weekdays.len() <= 7
                    && weekdays.iter().all(|day| (1..=7).contains(day))
                    && time_zone
                        .as_deref()
                        .is_none_or(|zone| TimeZone::get(zone).is_ok())
            }
        }
    }

    pub fn bind_zone(&self, current: &str) -> Option<Self> {
        let mut rule = self.clone();
        if let Self::Weekly { time_zone, .. } = &mut rule {
            time_zone.get_or_insert_with(|| current.into());
        }
        rule.valid().then_some(rule)
    }

    pub fn next(&self, after: i64) -> Option<i64> {
        self.find(after.checked_add(1)?, true)
    }
    pub fn latest(&self, at: i64) -> Option<i64> {
        self.find(at, false)
    }
    fn find(&self, at: i64, forward: bool) -> Option<i64> {
        Timestamp::from_millisecond(at).ok()?;
        let matches = |time| if forward { time >= at } else { time <= at };
        match self {
            Self::Once { at: time } => matches(*time).then_some(*time),
            Self::Interval { start, seconds } => {
                let step = i64::from(*seconds).checked_mul(1000).filter(|n| *n > 0)?;
                if at <= *start {
                    return (forward || at == *start).then_some(*start);
                }
                let elapsed = at.checked_sub(*start)?;
                let steps = elapsed / step + i64::from(forward && elapsed % step != 0);
                let due = start.checked_add(steps.checked_mul(step)?)?;
                Timestamp::from_millisecond(due).ok().map(|_| due)
            }
            Self::Weekly {
                time,
                weekdays,
                time_zone,
            } => {
                let zone = TimeZone::get(time_zone.as_deref()?).ok()?;
                let time = time.parse::<Time>().ok()?;
                let mut day = Timestamp::from_millisecond(at)
                    .ok()?
                    .to_zoned(zone.clone())
                    .date();
                // A civil time in the spring-forward gap does not occur; a folded time occurs once.
                for _ in 0..=14 {
                    if weekdays.contains(&((day.weekday().to_monday_zero_offset() + 1) as u8)) {
                        let occurrence = zone.to_ambiguous_zoned(day.to_datetime(time));
                        if !matches!(occurrence.offset(), AmbiguousOffset::Gap { .. }) {
                            let utc = occurrence.earlier().ok()?.timestamp().as_millisecond();
                            if matches(utc) {
                                return Some(utc);
                            }
                        }
                    }
                    day = if forward {
                        day.tomorrow()
                    } else {
                        day.yesterday()
                    }
                    .ok()?;
                }
                None
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Due {
    Run(i64),
    Skip(i64),
}

pub fn due(rule: &Rule, policy: &CatchUp, cursor: i64, reopened: i64, now: i64) -> Option<Due> {
    let first = rule.next(cursor).filter(|due| *due <= now)?;
    if first < reopened {
        let last_missed = rule.latest(reopened.checked_sub(1)?.min(now))?;
        return Some(match policy {
            CatchUp::Skip => Due::Skip(last_missed),
            CatchUp::Latest => Due::Run(last_missed),
            CatchUp::All => Due::Run(first),
        });
    }
    Some(Due::Run(first))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn utc(value: &str) -> i64 {
        value.parse::<Timestamp>().unwrap().as_millisecond()
    }
    #[test]
    fn weekly_time_stays_local_across_dst() {
        let rule = Rule::Weekly {
            time: "08:00".into(),
            weekdays: vec![1, 2, 3, 4, 5],
            time_zone: None,
        }
        .bind_zone("Europe/Berlin")
        .unwrap();
        assert_eq!(
            rule.next(utc("2026-01-04T23:00:00Z")),
            Some(utc("2026-01-05T07:00:00Z"))
        );
        assert_eq!(
            rule.next(utc("2026-07-05T22:00:00Z")),
            Some(utc("2026-07-06T06:00:00Z"))
        );
        assert_eq!(rule.bind_zone("America/New_York"), Some(rule));
    }
    #[test]
    fn skips_a_gap_and_only_uses_the_earlier_fold() {
        let rule = Rule::Weekly {
            time: "02:30".into(),
            weekdays: vec![7],
            time_zone: Some("Europe/Berlin".into()),
        };
        assert_eq!(
            rule.next(utc("2026-03-29T00:00:00Z")),
            Some(utc("2026-04-05T00:30:00Z"))
        );
        assert_eq!(
            rule.next(utc("2026-10-25T00:00:00Z")),
            Some(utc("2026-10-25T00:30:00Z"))
        );
        assert_eq!(
            rule.next(utc("2026-10-25T00:30:00Z")),
            Some(utc("2026-11-01T01:30:00Z"))
        );
    }
    #[test]
    fn rejects_unknown_actions_and_invalid_schedule_rules() {
        let mut schedule = Definition {
            id: "morning-check".into(),
            title: "Morning check".into(),
            description: "Checks synthetic records.".into(),
            rule: Rule::Interval {
                start: 0,
                seconds: 0,
            },
            catch_up: CatchUp::Latest,
            allow_multiple_devices: false,
            action: Action::Export {
                name: "check".into(),
                args: Value::Null,
            },
        };
        let exports = ["check".to_owned()];
        assert!(!schedule.valid(&exports));
        schedule.rule = Rule::Once { at: 2000 };
        assert!(!schedule.valid(&[]));
        assert!(schedule.valid(&exports));
        schedule.action = Action::Agent { prompt: " ".into() };
        assert!(!schedule.valid(&exports));
    }

    #[test]
    fn missed_policy_does_not_discard_queue_while_open() {
        let rule = Rule::Interval {
            start: 1000,
            seconds: 1,
        };
        assert_eq!(
            due(&rule, &CatchUp::Skip, 0, 3500, 5500),
            Some(Due::Skip(3000))
        );
        assert_eq!(
            due(&rule, &CatchUp::Latest, 0, 3500, 5500),
            Some(Due::Run(3000))
        );
        assert_eq!(
            due(&rule, &CatchUp::All, 0, 3500, 5500),
            Some(Due::Run(1000))
        );
        assert_eq!(
            due(&rule, &CatchUp::Skip, 3000, 3500, 5500),
            Some(Due::Run(4000))
        );
        assert_eq!(
            due(&rule, &CatchUp::Skip, 4000, 3500, 5500),
            Some(Due::Run(5000))
        );
    }
}

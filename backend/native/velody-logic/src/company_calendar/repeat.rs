//! The rule of repetition: what `dateutil.rrule` 2.9 makes of an RRULE, its mistakes included. Dates come lazily, for
//! an error comes only when the generator gets there.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "every number of a rule is held within 10^12 where it is read, and a year that leaves 1..=9999 ends the series"
)]

use super::ical::{first_of, free_date, unfold};
use super::{Error, Result, seconds};
use crate::py::{num, text};
use jiff::ToSpan;
use jiff::civil::{Date, DateTime, Time};
use std::collections::VecDeque;
use std::iter::Peekable;

const MAX_YEAR: i64 = 9999;
const WEEKDAYS: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
const FREQUENCIES: [(&str, Freq); 7] = [
    ("YEARLY", Freq::Yearly),
    ("MONTHLY", Freq::Monthly),
    ("WEEKLY", Freq::Weekly),
    ("DAILY", Freq::Daily),
    ("HOURLY", Freq::Hourly),
    ("MINUTELY", Freq::Minutely),
    ("SECONDLY", Freq::Secondly),
];

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Freq {
    Yearly,
    Monthly,
    Weekly,
    Daily,
    Hourly,
    Minutely,
    Secondly,
}

/// An empty list says nothing and lets every date pass.
#[derive(Default)]
struct By {
    set_pos: Vec<i64>,
    months: Vec<i64>,
    month_days: Vec<i64>,
    year_days: Vec<i64>,
    easter: Vec<i64>,
    weeks: Vec<i64>,
    weekdays: Vec<i64>,
    nth_weekdays: Vec<(i64, i64)>,
    hours: Vec<i64>,
    minutes: Vec<i64>,
    seconds: Vec<i64>,
}

struct Rule {
    freq: Freq,
    start: DateTime,
    interval: i64,
    count: Option<i64>,
    until: Option<DateTime>,
    week_start: i64,
    by: By,
}

fn int(value: &str) -> Result<i64> {
    let n = num::int_of(value).map_err(|_wrong| Error::Value)?;
    // Past every calendar a greater number does no more than a great one.
    Ok(i64::try_from(n.clamp(-1_000_000_000_000, 1_000_000_000_000)).unwrap_or(0))
}

fn ints(value: &str) -> Result<Vec<i64>> {
    let mut list: Vec<i64> = value.split(',').map(int).collect::<Result<_>>()?;
    list.sort_unstable();
    Ok(list)
}

fn weekday(name: &str) -> Result<i64> {
    WEEKDAYS.iter().zip(0..).find(|(day, _)| **day == name).map(|(_, n)| n).ok_or(Error::Value)
}

/// `MO`, `+1MO`, `-1SU` or `TH(+1)`: the day, and which of the month or year (0: every one).
fn nth_weekday(said: &str) -> Result<(i64, i64)> {
    if let Some((day, rest)) = said.split_once('(') {
        let rest = rest.split('(').next().unwrap_or_default();
        let mut n = rest.chars();
        n.next_back();
        let n = int(n.as_str())?;
        return if n == 0 { Err(Error::Value) } else { Ok((weekday(day)?, n)) };
    }
    if said.is_empty() {
        return Err(Error::Value);
    }
    let at = said.find(|c| !"+-0123456789".contains(c)).unwrap_or_else(|| said.len() - usize::from(!said.is_empty()));
    let (n, day) = said.split_at_checked(at).ok_or(Error::Value)?;
    let n = if n.is_empty() {
        0
    } else {
        let n = int(n)?;
        if n == 0 {
            return Err(Error::Value);
        }
        n
    };
    Ok((weekday(day)?, n))
}

impl Rule {
    /// One `RRULE` line.
    fn parse(line: &str, start: DateTime, ignore_tz: bool) -> Result<Self> {
        let value = match line.split_once(':') {
            Some(("RRULE", value)) if !value.contains(':') => value,
            Some(_) => return Err(Error::Value),
            None => line,
        };
        let (mut freq, mut interval, mut count, mut until, mut week_start) = (None, 1, None, None, 0);
        let mut by = By::default();
        let mut days = Vec::new();
        for pair in value.split(';') {
            let (name, value) = pair.split_once('=').filter(|(_, value)| !value.contains('=')).ok_or(Error::Value)?;
            let (name, value) = (text::upper(name), text::upper(value));
            match name.as_str() {
                "FREQ" => freq = Some(FREQUENCIES.iter().find(|(said, _)| *said == value).ok_or(Error::Value)?.1),
                "INTERVAL" => interval = int(&value)?,
                "COUNT" => count = Some(int(&value)?),
                "UNTIL" => until = Some(free_date(&value)?),
                "WKST" => week_start = weekday(&value)?,
                "BYDAY" | "BYWEEKDAY" => days = value.split(',').map(nth_weekday).collect::<Result<_>>()?,
                "BYSETPOS" => by.set_pos = ints(&value)?,
                "BYMONTH" => by.months = ints(&value)?,
                "BYMONTHDAY" => by.month_days = ints(&value)?,
                "BYYEARDAY" => by.year_days = ints(&value)?,
                "BYEASTER" => by.easter = ints(&value)?,
                "BYWEEKNO" => by.weeks = ints(&value)?,
                "BYHOUR" => by.hours = ints(&value)?,
                "BYMINUTE" => by.minutes = ints(&value)?,
                "BYSECOND" => by.seconds = ints(&value)?,
                _ => return Err(Error::Value),
            }
        }
        let freq = freq.ok_or(Error::Type)?;
        // A rule of a time zone drops the `Z`; one of an entry has a local start, which an end in UTC does not fit.
        let until = match until {
            Some((_, true)) if !ignore_tz => return Err(Error::Value),
            until => until.map(|(at, _)| at),
        };
        if by.set_pos.iter().any(|&pos| pos == 0 || !(-366..=366).contains(&pos)) {
            return Err(Error::Value);
        }
        if by.weeks.is_empty() && by.year_days.is_empty() && by.month_days.is_empty() && days.is_empty() && by.easter.is_empty() {
            match freq {
                Freq::Yearly => {
                    if by.months.is_empty() {
                        by.months.push(i64::from(start.month()));
                    }
                    by.month_days.push(i64::from(start.day()));
                }
                Freq::Monthly => by.month_days.push(i64::from(start.day())),
                Freq::Weekly => by.weekdays.push(i64::from(start.weekday().to_monday_zero_offset())),
                Freq::Daily | Freq::Hourly | Freq::Minutely | Freq::Secondly => {}
            }
        }
        by.month_days.retain(|&day| day != 0);
        for (day, n) in days {
            if n == 0 || freq > Freq::Monthly {
                by.weekdays.push(day);
            } else {
                by.nth_weekdays.push((day, n));
            }
        }
        // Of the hour, the minute and the second, those finer than the step are taken from the start.
        for (list, own, finer, most) in [
            (&mut by.hours, start.hour(), freq < Freq::Hourly, 24),
            (&mut by.minutes, start.minute(), freq < Freq::Minutely, 60),
            (&mut by.seconds, start.second(), freq < Freq::Secondly, 60),
        ] {
            if list.is_empty() && finer {
                list.push(i64::from(own));
            }
            list.dedup();
            if finer && list.iter().any(|n| !(0..most).contains(n)) {
                return Err(Error::Value);
            }
        }
        Ok(Self { freq, start, interval, count, until, week_start, by })
    }
}

/// `month` as Python's slice `mrange[month-1:month+1]` reads it: a step backwards can leave it below 1.
fn month_of(month: i64) -> Result<i64> {
    match month {
        1..=12 => Ok(month),
        -12..=-2 => Ok(month + 13),
        _ => Err(Error::Value),
    }
}

/// Days of the year are counted from 0; a week at its end runs on into the next one.
struct Year {
    first: Date,
    weekday: i64,
    days: i64,
    next_days: i64,
}

impl Year {
    fn new(year: i64) -> Result<Self> {
        let first = first_of(year, 1)?;
        let leap = |year: i64| if year % 4 == 0 && year % 100 != 0 || year % 400 == 0 { 366 } else { 365 };
        Ok(Self { first, weekday: i64::from(first.weekday().to_monday_zero_offset()), days: leap(year), next_days: leap(year + 1) })
    }

    fn weekday_of(&self, i: i64) -> i64 {
        (self.weekday + i).rem_euclid(7)
    }

    fn date(&self, i: i64) -> Result<Date> {
        self.first.checked_add(i.days()).map_err(|_wrong| Error::Value)
    }

    /// Month, day of the month and length of the month.
    fn month_day(&self, i: i64) -> Result<(i64, i64, i64)> {
        if i >= self.days {
            return Ok((1, i - self.days + 1, 31));
        }
        let date = self.date(i)?;
        Ok((i64::from(date.month()), i64::from(date.day()), i64::from(date.days_in_month())))
    }

    fn month_range(&self, month: i64) -> Result<(i64, i64)> {
        let first = first_of(i64::from(self.first.year()), month_of(month)?)?;
        let start = i64::from(first.day_of_year()) - 1;
        Ok((start, start + i64::from(first.days_in_month())))
    }

    /// The days that `+1MO` or `-1SU` name in the given months (none given: in the whole year).
    fn nth(&self, ranges: &[(i64, i64)], wanted: &[(i64, i64)]) -> Result<Vec<i64>> {
        // `dateutil` looks them up in a table of this length, from the end for a negative place.
        let table = 385 - self.weekday;
        let mut found = Vec::new();
        for &(first, end) in ranges {
            let last = end - 1;
            for &(day, n) in wanted {
                let from = if n < 0 { last } else { first };
                let i = from + (if n < 0 { n + 1 } else { n - 1 }) * 7;
                if i >= table || i < -table {
                    return Err(Error::Index);
                }
                let held = if i < 0 { i.rem_euclid(7) } else { self.weekday_of(i) };
                let i = if n < 0 { i - (held - day).rem_euclid(7) } else { i + (day - held).rem_euclid(7) };
                if (first..=last).contains(&i) {
                    found.push(i);
                }
            }
        }
        Ok(found)
    }

    /// The days of the numbered weeks, as `dateutil` marks them.
    fn weeks(&self, year: i64, week_start: i64, wanted: &[i64]) -> Result<Vec<bool>> {
        let mut mask = vec![false; usize::try_from(self.days + 7).map_err(|_wrong| Error::Value)?];
        let mut week = |from: i64| -> Result<()> {
            for i in from..from + 7 {
                let at = usize::try_from(i).map_err(|_wrong| Error::Index)?;
                *mask.get_mut(at).ok_or(Error::Index)? = true;
                if self.weekday_of(i + 1) == week_start {
                    break;
                }
            }
            Ok(())
        };
        // Where week 1 begins, and how many days its weeks have to share.
        let begins = |year: &Self| (7 - year.weekday + week_start).rem_euclid(7);
        let carried = |year: &Self| year.days + (year.weekday - week_start).rem_euclid(7);
        let first_week = begins(self);
        let first = if first_week >= 4 { 0 } else { first_week };
        let length = if first_week >= 4 { carried(self) } else { self.days - first };
        let count = length.div_euclid(7) + length.rem_euclid(7).div_euclid(4);
        let start_of = |n: i64| first + (n - 1) * 7 - if first == first_week { 0 } else { 7 - first_week };
        for &n in wanted {
            let n = if n < 0 { n + count + 1 } else { n };
            if 0 < n && n <= count {
                week(if n > 1 { start_of(n) } else { first })?;
            }
        }
        if wanted.contains(&1) && start_of(count + 1) < self.days {
            week(start_of(count + 1))?;
        }
        if first != 0 {
            // The last week of the year before may reach into this one.
            let last = if wanted.contains(&-1) {
                -1
            } else {
                let before = Self::new(year - 1)?;
                let rest = if begins(&before) >= 4 { carried(&before) } else { self.days - first };
                52 + rest.rem_euclid(7).div_euclid(4)
            };
            if wanted.contains(&last) {
                mask.iter_mut().take(usize::try_from(first).unwrap_or(0)).for_each(|marked| *marked = true);
            }
        }
        Ok(mask)
    }

    /// Days so many after or before Easter Sunday, as places of a table that Python indexes from either end.
    fn easter(&self, year: i64, offsets: &[i64]) -> Result<Vec<i64>> {
        let (g, c) = (year.rem_euclid(19), year.div_euclid(100));
        let h = (c - c.div_euclid(4) - (8 * c + 13).div_euclid(25) + 19 * g + 15).rem_euclid(30);
        let late = h.div_euclid(28);
        let i = h - late * (1 - late * 29_i64.div_euclid(h + 1) * (21 - g).div_euclid(11));
        let p = i - (year + year.div_euclid(4) + i + 2 - c + c.div_euclid(4)).rem_euclid(7);
        let day = 1 + (p + 27 + (p + 6).div_euclid(40)).rem_euclid(31);
        let sunday = i64::from(first_of(year, 3 + (p + 26).div_euclid(30))?.day_of_year()) + day - 2;
        let table = self.days + 7;
        let place = |at: i64| if (-table..table).contains(&at) { Ok(at.rem_euclid(table)) } else { Err(Error::Index) };
        offsets.iter().map(|&offset| place(sunday + offset)).collect()
    }
}

/// The dates of one rule, a period (a year, month, week, day or shorter) at a time.
pub(super) struct Instances {
    rule: Rule,
    year: i64,
    month: i64,
    day: i64,
    weekday: i64,
    clock: [i64; 3],
    begun: bool,
    over: bool,
    found: VecDeque<Result<DateTime>>,
}

impl Instances {
    fn new(rule: Rule) -> Self {
        let start = rule.start;
        Self {
            year: i64::from(start.year()),
            month: i64::from(start.month()),
            day: i64::from(start.day()),
            weekday: i64::from(start.weekday().to_monday_zero_offset()),
            clock: [i64::from(start.hour()), i64::from(start.minute()), i64::from(start.second())],
            begun: false,
            over: false,
            found: VecDeque::new(),
            rule,
        }
    }

    fn date(&self) -> Result<Date> {
        let day = i8::try_from(self.day).map_err(|_wrong| Error::Value)?;
        let first = first_of(self.year, self.month)?;
        Date::new(first.year(), first.month(), day).map_err(|_wrong| Error::Value)
    }

    /// `day` may have left the month: forwards it goes on into the next ones, backwards it is an error when it is used.
    fn roll(&mut self) -> Result<bool> {
        let first = first_of(self.year, self.month)?;
        if self.day <= i64::from(first.days_in_month()) {
            return Ok(true);
        }
        let Some(date) = jiff::Span::new().try_days(self.day - 1).ok().and_then(|days| first.checked_add(days).ok()) else {
            return Ok(false);
        };
        (self.year, self.month, self.day) = (i64::from(date.year()), i64::from(date.month()), i64::from(date.day()));
        Ok(true)
    }

    fn fits(&self) -> bool {
        let by = &self.rule.by;
        [&by.hours, &by.minutes, &by.seconds].into_iter().zip(self.clock).all(|(list, n)| list.is_empty() || list.contains(&n))
    }

    /// On to the next period; `false` when the calendar ends.
    fn advance(&mut self) -> Result<bool> {
        let interval = self.rule.interval;
        match self.rule.freq {
            Freq::Yearly => {
                self.year += interval;
                Ok(self.year <= MAX_YEAR)
            }
            Freq::Monthly => {
                self.month += interval;
                if self.month > 12 {
                    self.year += (self.month - 1).div_euclid(12);
                    self.month = (self.month - 1).rem_euclid(12) + 1;
                    return Ok(self.year <= MAX_YEAR);
                }
                Ok(true)
            }
            Freq::Weekly => {
                self.day += interval * 7 - (self.weekday - self.rule.week_start).rem_euclid(7);
                self.weekday = self.rule.week_start;
                self.roll()
            }
            Freq::Daily => {
                self.day += interval;
                self.roll()
            }
            Freq::Hourly | Freq::Minutely | Freq::Secondly => self.tick(),
        }
    }

    /// Steps of an hour, minute or second to the next one that the rule allows.
    fn tick(&mut self) -> Result<bool> {
        let unit = match self.rule.freq {
            Freq::Hourly => 3600,
            Freq::Minutely => 60,
            Freq::Yearly | Freq::Monthly | Freq::Weekly | Freq::Daily | Freq::Secondly => 1,
        };
        let [hour, minute, second] = self.clock.map(|n| i8::try_from(n).unwrap_or(0));
        let mut at = self.date()?.to_datetime(Time::new(hour, minute, second, 0).map_err(|_wrong| Error::Value)?);
        for _ in 0..86_400 {
            let Ok(next) = seconds(at, self.rule.interval * unit) else { return Ok(false) };
            if (next.year(), next.month()) < (at.year(), at.month()) {
                return Err(Error::Value);
            }
            at = next;
            (self.year, self.month, self.day) = (i64::from(at.year()), i64::from(at.month()), i64::from(at.day()));
            self.clock = [i64::from(at.hour()), i64::from(at.minute()), i64::from(at.second())];
            if self.fits() {
                return Ok(true);
            }
        }
        Err(Error::Value)
    }

    fn times(&self) -> Result<Vec<Time>> {
        let by = &self.rule.by;
        let [hour, minute, second] = self.clock;
        let (hours, minutes) = ([hour], [minute]);
        let (hours, minutes, secs): (&[i64], &[i64], &[i64]) = match self.rule.freq {
            Freq::Hourly if self.fits() => (&hours, &by.minutes, &by.seconds),
            Freq::Minutely if self.fits() => (&hours, &minutes, &by.seconds),
            Freq::Secondly if self.fits() => return Ok(vec![time(hour, minute, second)?]),
            Freq::Hourly | Freq::Minutely | Freq::Secondly => return Ok(Vec::new()),
            Freq::Yearly | Freq::Monthly | Freq::Weekly | Freq::Daily => (&by.hours, &by.minutes, &by.seconds),
        };
        let mut times = Vec::new();
        for &hour in hours {
            for &minute in minutes {
                for &second in secs {
                    times.push(time(hour, minute, second)?);
                }
            }
        }
        Ok(times)
    }

    /// The dates of this period that the rule lets pass.
    fn fill(&mut self) -> Result<()> {
        let rule = &self.rule;
        let by = &rule.by;
        let year = Year::new(self.year)?;
        let weeks = if by.weeks.is_empty() { Vec::new() } else { year.weeks(self.year, rule.week_start, &by.weeks)? };
        let nth = if by.nth_weekdays.is_empty() {
            Vec::new()
        } else {
            let ranges = match rule.freq {
                Freq::Yearly if by.months.is_empty() => vec![(0, year.days)],
                Freq::Yearly => by.months.iter().map(|&month| year.month_range(month)).collect::<Result<_>>()?,
                Freq::Monthly => vec![year.month_range(self.month)?],
                Freq::Weekly | Freq::Daily | Freq::Hourly | Freq::Minutely | Freq::Secondly => Vec::new(),
            };
            year.nth(&ranges, &by.nth_weekdays)?
        };
        let easter = if by.easter.is_empty() { Vec::new() } else { year.easter(self.year, &by.easter)? };
        let (start, end) = match rule.freq {
            Freq::Yearly => (0, year.days),
            Freq::Monthly => year.month_range(self.month)?,
            Freq::Weekly | Freq::Daily | Freq::Hourly | Freq::Minutely | Freq::Secondly => {
                let start = i64::from(self.date()?.day_of_year()) - 1;
                let mut end = start + 1;
                while rule.freq == Freq::Weekly && end - start < 7 && year.weekday_of(end) != rule.week_start {
                    end += 1;
                }
                (start, end)
            }
        };
        let mut days = Vec::new();
        for i in start..end {
            let (month, day, length) = year.month_day(i)?;
            let has = |list: &[i64], n: i64| list.is_empty() || list.contains(&n);
            let year_day = by.year_days.is_empty() || {
                let (place, from_end) =
                    if i < year.days { (i + 1, i - year.days) } else { (i - year.days + 1, i - year.days - year.next_days) };
                by.year_days.contains(&place) || by.year_days.contains(&from_end)
            };
            if has(&by.months, month)
                && (weeks.is_empty() || usize::try_from(i).ok().and_then(|i| weeks.get(i)) == Some(&true))
                && has(&by.weekdays, year.weekday_of(i))
                && (by.nth_weekdays.is_empty() || nth.contains(&i))
                && (by.easter.is_empty() || easter.contains(&i))
                && (by.month_days.contains(&day) || has(&by.month_days, day - length - 1))
                && year_day
            {
                days.push(i);
            }
        }
        let times = self.times()?;
        if by.set_pos.is_empty() || times.is_empty() {
            for i in days {
                match year.date(i) {
                    Ok(date) => self.found.extend(times.iter().map(|&time| Ok(date.to_datetime(time)))),
                    Err(wrong) => self.found.push_back(Err(wrong)),
                }
            }
            return Ok(());
        }
        let per_day = i64::try_from(times.len()).map_err(|_wrong| Error::Value)?;
        let mut picked = Vec::new();
        for &pos in &by.set_pos {
            let pos = if pos < 0 { pos } else { pos - 1 };
            let day = pos.div_euclid(per_day);
            let day = if day < 0 { day + i64::try_from(days.len()).unwrap_or(0) } else { day };
            let (Some(&i), Some(&time)) = (
                usize::try_from(day).ok().and_then(|day| days.get(day)),
                usize::try_from(pos.rem_euclid(per_day)).ok().and_then(|time| times.get(time)),
            ) else {
                continue;
            };
            let at = year.date(i)?.to_datetime(time);
            if !picked.contains(&at) {
                picked.push(at);
            }
        }
        picked.sort_unstable();
        self.found.extend(picked.into_iter().map(Ok));
        Ok(())
    }

    fn step(&mut self) -> Result<()> {
        if self.begun && !self.advance()? {
            self.over = true;
            return Ok(());
        }
        self.begun = true;
        self.fill()
    }
}

fn time(hour: i64, minute: i64, second: i64) -> Result<Time> {
    let small = |n: i64| i8::try_from(n).map_err(|_wrong| Error::Value);
    Time::new(small(hour)?, small(minute)?, small(second)?, 0).map_err(|_wrong| Error::Value)
}

impl Iterator for Instances {
    type Item = Result<DateTime>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            match self.found.pop_front() {
                Some(Ok(at)) if self.rule.until.is_some_and(|until| at > until) => break,
                Some(Ok(at)) if at < self.rule.start => {}
                Some(Ok(at)) => {
                    if let Some(count) = &mut self.rule.count {
                        *count -= 1;
                        if *count < 0 {
                            break;
                        }
                    }
                    return Some(Ok(at));
                }
                Some(Err(wrong)) => {
                    self.found.clear();
                    self.over = true;
                    return Some(Err(wrong));
                }
                None if self.over => return None,
                None => {
                    if let Err(wrong) = self.step() {
                        self.found.push_back(Err(wrong));
                    }
                }
            }
        }
        self.found.clear();
        self.over = true;
        None
    }
}

type Source = Peekable<Series>;

/// The date a source stands at.
fn head(source: &mut Source) -> Result<Option<DateTime>> {
    source.peek().copied().transpose()
}

/// `rruleset`: what any source names and no excluding one does, each date once.
struct Set {
    include: Vec<Source>,
    exclude: Vec<Source>,
    /// The source whose date was given last; it moves on when the next is asked for.
    used: Option<usize>,
    last: Option<DateTime>,
}

impl Set {
    fn advance(&mut self, n: usize) {
        if let Some(source) = self.include.get_mut(n) {
            source.next();
        }
    }

    fn pull(&mut self) -> Result<Option<DateTime>> {
        if let Some(n) = self.used.take() {
            self.advance(n);
        }
        loop {
            let mut least: Option<(DateTime, usize)> = None;
            for (n, source) in self.include.iter_mut().enumerate() {
                if let Some(at) = head(source)?
                    && least.is_none_or(|(found, _)| at < found)
                {
                    least = Some((at, n));
                }
            }
            for source in &mut self.exclude {
                head(source)?;
            }
            let Some((item, n)) = least else { return Ok(None) };
            if self.last != Some(item) {
                self.last = Some(item);
                let mut excluded = false;
                for source in &mut self.exclude {
                    while head(source)?.is_some_and(|at| at < item) {
                        source.next();
                    }
                    excluded |= head(source)? == Some(item);
                }
                if !excluded {
                    self.used = Some(n);
                    return Ok(Some(item));
                }
            }
            self.advance(n);
        }
    }
}

impl Iterator for Set {
    type Item = Result<DateTime>;

    fn next(&mut self) -> Option<Self::Item> {
        self.pull().transpose()
    }
}

/// The dates of a rule or a set of them.
pub(super) type Series = Box<dyn Iterator<Item = Result<DateTime>>>;

/// `between(after, before, inc=True)`: it stops at the first date past `before`.
pub(super) fn between(series: Series, after: DateTime, before: DateTime) -> Result<Vec<DateTime>> {
    let mut found = Vec::new();
    for at in series {
        let at = at?;
        if at > before {
            break;
        }
        if !found.is_empty() || at >= after {
            found.push(at);
        }
    }
    Ok(found)
}

/// The dates of a series as far as somebody has asked, kept so that the centuries since 1601 are walked once.
pub(super) struct Kept {
    got: Vec<DateTime>,
    more: Option<Series>,
    failed: Option<Error>,
}

impl Kept {
    pub(super) fn new(series: Series) -> Self {
        Self { got: Vec::new(), more: Some(series), failed: None }
    }

    /// `before(at, inc=True)`. Like `dateutil` with its cache it works out ten dates at a time, so an error a few dates on is met.
    pub(super) fn before(&mut self, at: DateTime) -> Result<Option<DateTime>> {
        let mut n = 0_usize;
        let mut last = None;
        loop {
            while n >= self.got.len() {
                if let Some(wrong) = self.failed {
                    return Err(wrong);
                }
                let Some(series) = &mut self.more else { return Ok(last) };
                for _ in 0..10 {
                    match series.next() {
                        Some(Ok(next)) => self.got.push(next),
                        Some(Err(wrong)) => {
                            self.failed = Some(wrong);
                            return Err(wrong);
                        }
                        None => {
                            self.more = None;
                            break;
                        }
                    }
                }
            }
            match self.got.get(n) {
                Some(&next) if next <= at => last = Some(next),
                _ => return Ok(last),
            }
            n += 1;
        }
    }
}

/// The values of a `DTSTART` or `EXDATE` line. One with a zone of its own would be compared with local times.
fn date_values<'a>(value: &str, parms: impl Iterator<Item = &'a str>, ignore_tz: bool) -> Result<Vec<DateTime>> {
    let mut said = false;
    for parm in parms {
        if parm.starts_with("TZID=") {
            return Err(Error::Guessed);
        }
        if said || !matches!(parm, "VALUE=DATE-TIME" | "VALUE=DATE") {
            return Err(Error::Value);
        }
        said = true;
    }
    value
        .split(',')
        .map(|one| match free_date(one)? {
            (_, true) if !ignore_tz => Err(Error::Guessed),
            (at, _) => Ok(at),
        })
        .collect()
}

/// `rrulestr(text, dtstart=start)`, `text` in capitals. `zone`: as a time zone of a calendar asks for it, unfolded,
/// always a set with the start in it, and with no zones in its dates.
pub(super) fn rrulestr(written: &str, mut start: DateTime, zone: bool) -> Result<Series> {
    if text::strip(written).is_empty() {
        return Err(Error::Value);
    }
    let lines: Vec<String> = if zone { unfold(written) } else { text::split(written).into_iter().map(str::to_owned).collect() };
    let one = |line: &str, start: DateTime| Ok::<Series, Error>(Box::new(Instances::new(Rule::parse(line, start, zone)?)));
    if let [line] = lines.as_slice()
        && !zone
        && (!written.contains(':') || written.starts_with("RRULE:"))
    {
        return one(line, start);
    }
    let (mut rules, mut more, mut except, mut out) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for line in &lines {
        let (name, value) = line.split_once(':').unwrap_or(("RRULE", line));
        let mut parms = name.split(';');
        match parms.next().unwrap_or_default() {
            "RRULE" if parms.next().is_none() => rules.push(value),
            "EXRULE" if parms.next().is_none() => except.push(value),
            "RDATE" if parms.all(|parm| parm == "VALUE=DATE-TIME") => more.push(value),
            "EXDATE" => out.extend(date_values(value, parms, zone)?),
            "DTSTART" => match date_values(value, parms, zone)?.as_slice() {
                &[only] => start = only,
                _ => return Err(Error::Value),
            },
            _ => return Err(Error::Value),
        }
    }
    if !zone && rules.len() <= 1 && more.is_empty() && except.is_empty() && out.is_empty() {
        return one(rules.first().ok_or(Error::Index)?, start);
    }
    let ruled = |line: &str| Ok::<_, Error>(one(line, start)?.peekable());
    let given = |mut dates: Vec<DateTime>| -> Source {
        dates.sort_unstable();
        (Box::new(dates.into_iter().map(Ok)) as Series).peekable()
    };
    let mut include = rules.into_iter().map(ruled).collect::<Result<Vec<_>>>()?;
    let mut dates = Vec::new();
    for one in more.iter().flat_map(|value| value.split(',')) {
        match free_date(one)? {
            (_, true) if !zone => return Err(Error::Guessed),
            (at, _) => dates.push(at),
        }
    }
    let mut exclude = except.into_iter().map(ruled).collect::<Result<Vec<_>>>()?;
    if zone {
        dates.push(start);
    }
    include.insert(0, given(dates));
    exclude.insert(0, given(out));
    Ok(Box::new(Set { include, exclude, used: None, last: None }))
}

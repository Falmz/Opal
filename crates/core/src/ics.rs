//! Reads calendars in iCalendar form and lists what happens between two days.
use crate::date::{Date, DAY};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Shared by the subscriptions in one refresh. A rejected subscription
/// must not consume space reserved for the last known good copy.
#[derive(Clone, Copy)]
pub struct Budget {
    events: usize,
    text: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self { events: 32_768, text: 16 << 20 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub title: String,
    pub place: String,
    /// Local seconds.
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
}

#[derive(Default, Clone)]
struct Raw<'a> {
    title: String,
    place: String,
    /// By the clocks of its zone. The other times are local seconds.
    start: Option<(i64, bool, Option<&'a Zone>)>,
    end: Option<i64>,
    length: Option<i64>,
    rule: String,
    skip: Vec<i64>,
    recurrence_id: Option<i64>,
    uid: String,
    cancelled: bool,
}

fn unescape(s: &str) -> String {
    s.replace("\\n", " ").replace("\\N", " ").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\").trim().to_string()
}

/// A line as name, parameters and value. A colon in quotes belongs to a parameter.
fn property(line: &str) -> Option<(String, &str, &str)> {
    let mut quoted = false;
    let at = line.find(|c| {
        quoted ^= c == '"';
        c == ':' && !quoted
    })?;
    let (name, params) = line[..at].split_once(';').unwrap_or((&line[..at], ""));
    Some((name.to_ascii_uppercase(), params, &line[at + 1..]))
}

/// `TZID=Europe/Warsaw` among the parameters.
fn tzid(params: &str) -> Option<&str> {
    params.split(';').filter_map(|p| p.split_once('=')).find(|p| p.0.eq_ignore_ascii_case("TZID")).map(|p| p.1.trim_matches('"'))
}

/// `-0500` in seconds.
fn offset(v: &str) -> Option<i64> {
    let n = |a: usize| v.get(a..a + 2)?.parse::<i64>().ok();
    let t = n(1)? * 3600 + n(3)? * 60 + n(5).unwrap_or(0);
    match v.get(..1)? {
        "+" => Some(t),
        "-" => Some(-t),
        _ => None,
    }
}

/// A time zone, the way the calendar describes it.
#[derive(Default)]
struct Zone {
    name: String,
    /// When its clocks change, in UTC, and how far ahead of UTC they are before and after.
    changes: Vec<(i64, i64, i64)>,
}

impl Zone {
    fn ahead(&self, changed: usize) -> i64 {
        match changed {
            0 => self.changes.first().map_or(0, |c| c.1),
            n => self.changes[n - 1].2,
        }
    }
    /// What its clocks show at a moment in UTC.
    fn clock(&self, utc: i64) -> i64 {
        utc + self.ahead(self.changes.partition_point(|c| c.0 <= utc))
    }
    /// The moment in UTC when its clocks show `t`. When they are put back that happens twice, and the first time counts.
    /// When they are put forward some times never come, and are taken as if the clocks had not changed yet.
    fn utc(&self, t: i64) -> i64 {
        t - self.ahead(self.changes.partition_point(|c| c.0 + c.1.max(c.2) <= t))
    }
}

/// The time zones a calendar describes, with the changes of their clocks until `hi`.
fn zones(text: &str, hi: i64, work: &mut usize) -> Option<Vec<Zone>> {
    // UTC needs no description.
    let mut all = vec![Zone { name: "UTC".into(), changes: vec![] }];
    let mut remaining = 65_536usize;
    for block in text.split("\nBEGIN:VTIMEZONE\n").skip(1) {
        let block = block.split("\nEND:VTIMEZONE").next().unwrap_or("");
        let mut zone = Zone::default();
        // Standard time and summer time have a part each.
        for part in block.split("\nBEGIN:") {
            let (mut from, mut to, mut start, mut rule, mut dates) = (None, None, None, "", vec![]);
            for (name, _, val) in part.lines().filter_map(property) {
                match name.as_str() {
                    "TZID" => zone.name = unescape(val),
                    "TZOFFSETFROM" => from = offset(val),
                    "TZOFFSETTO" => to = offset(val),
                    "DTSTART" => start = stamp(val, &|u| u),
                    "RRULE" => rule = val,
                    "RDATE" => {
                        for (t, _) in val.split(',').filter_map(|v| stamp(v, &|u| u)) {
                            if dates.len() == remaining {
                                return None;
                            }
                            dates.push(t);
                        }
                    }
                    _ => {}
                }
            }
            let (Some(from), Some(to), Some((start, _))) = (from, to, start) else { continue };
            // The clocks still show the old time when they change.
            let mut add = |t: i64| {
                remaining = remaining.checked_sub(1)?;
                zone.changes.push((t - from, from, to));
                Some(())
            };
            for t in dates {
                add(t)?;
            }
            repeat(rule, start, i64::MIN, hi, &|u| u + from, work, &mut add)?;
        }
        zone.changes.sort();
        if !zone.changes.is_empty() {
            all.push(zone);
        }
    }
    Some(all)
}

/// `20261224T150000Z`, `20261224T150000`, `20261224`. Returns local seconds and "is a whole day".
fn stamp(v: &str, to_local: &dyn Fn(i64) -> i64) -> Option<(i64, bool)> {
    let n = |a: usize, b: usize| v.get(a..b)?.parse::<i64>().ok();
    let d = Date::new(n(0, 4)? as i32, n(4, 6)? as u8, n(6, 8)? as u8);
    if !(1..=12).contains(&d.m) || d.d == 0 || d.d > d.month_len() {
        return None;
    }
    if v.len() < 15 {
        return Some((d.days() * DAY, true));
    }
    let t = d.days() * DAY + n(9, 11)? * 3600 + n(11, 13)? * 60 + n(13, 15)?;
    Some((if v.ends_with('Z') { to_local(t) } else { t }, false))
}

/// `PT1H30M`, `P2D`, `P1W` → seconds. Negative lengths and months are not lengths an event can have.
fn length(v: &str) -> Option<i64> {
    let v = v.trim();
    let v = v.strip_prefix('+').unwrap_or(v).strip_prefix('P')?;
    let (mut total, mut num, mut time, mut any) = (0i64, String::new(), false, false);
    for c in v.chars() {
        let k = match c {
            '0'..='9' => {
                num.push(c);
                continue;
            }
            'T' if num.is_empty() && !time => {
                time = true;
                continue;
            }
            'W' | 'D' if !time => DAY * if c == 'W' { 7 } else { 1 },
            'H' if time => 3600,
            'M' if time => 60,
            'S' if time => 1,
            _ => return None,
        };
        total = total.checked_add(num.parse::<i64>().ok()?.checked_mul(k)?)?;
        num.clear();
        any = true;
    }
    (any && num.is_empty()).then_some(total)
}

/// Everything touching `from..to` (days, `to` excluded). `to_local` turns UTC seconds into local ones.
pub fn events(text: &str, from: Date, to: Date, to_local: &dyn Fn(i64) -> i64) -> Vec<Event> {
    try_events(text, from, to, to_local, &mut Budget::default()).unwrap_or_default()
}

/// Return no partial calendar on resource exhaustion. The caller can use
/// its previous snapshot without publishing or caching a truncated result.
pub fn try_events(text: &str, from: Date, to: Date, to_local: &dyn Fn(i64) -> i64, budget: &mut Budget) -> Option<Vec<Event>> {
    let mut room = *budget;
    let mut work = 2_000_000;
    let unfolded = text.replace("\r\n", "\n").replace("\n ", "").replace("\n\t", "");
    let (lo, hi) = (from.days() * DAY, to.days() * DAY);
    // No two clocks in the world are further apart.
    const APART: i64 = 2 * DAY;
    let zones = zones(&unfolded, hi + APART, &mut work)?;
    let mut by_name = HashMap::new();
    for zone in &zones {
        by_name.entry(zone.name.as_str()).or_insert(zone);
    }
    // A time, whether it is a whole day, and the zone it is written in. Whole days are the same everywhere, and a time in a
    // zone nobody has described is taken as a local one.
    let read = |params: &str, val: &str| {
        let (t, day) = stamp(val, &|u| u)?;
        let name = if val.ends_with('Z') { Some("UTC") } else { tzid(params) };
        Some((t, day, if day { None } else { name.and_then(|n| by_name.get(n).copied()) }))
    };
    let here = |t: i64, zone: Option<&Zone>| zone.map_or(t, |z| to_local(z.utc(t)));
    let local = |params: &str, val: &str| read(params, val).map(|(t, _, zone)| here(t, zone));
    let mut raws: Vec<Raw> = Vec::new();
    let mut cur: Option<Raw> = None;
    let mut nested = 0usize;
    for (name, params, val) in unfolded.lines().filter_map(property) {
        match (name.as_str(), val) {
            ("BEGIN", "VEVENT") => {
                if cur.is_some() {
                    return None;
                }
                cur = Some(Raw::default());
            }
            ("END", "VEVENT") => {
                if nested != 0 || raws.len() == 65_536 {
                    return None;
                }
                let mut item = cur.take()?;
                item.skip.sort_unstable();
                raws.push(item);
            }
            ("BEGIN", _) if cur.is_some() => nested += 1,
            ("END", _) if cur.is_some() => nested = nested.checked_sub(1)?,
            _ => {}
        }
        let Some(r) = cur.as_mut().filter(|_| nested == 0) else { continue };
        match name.as_str() {
            "SUMMARY" => r.title = unescape(val),
            "LOCATION" => r.place = unescape(val),
            "DTSTART" => r.start = read(params, val),
            "DTEND" => r.end = local(params, val),
            "DURATION" => r.length = length(val),
            "RRULE" => r.rule = val.to_string(),
            "EXDATE" => r.skip.extend(val.split(',').filter_map(|v| local(params, v))),
            "RECURRENCE-ID" => r.recurrence_id = local(params, val),
            "UID" => r.uid = val.to_string(),
            "STATUS" => r.cancelled = val.eq_ignore_ascii_case("CANCELLED"),
            _ => {}
        }
    }
    if cur.is_some() {
        return None;
    }
    let mut moved: HashMap<&str, HashSet<i64>> = HashMap::new();
    for r in &raws {
        if let Some(t) = r.recurrence_id.filter(|_| !r.uid.is_empty()) {
            moved.entry(&r.uid).or_default().insert(t);
        }
    }
    let mut out = Vec::new();
    for r in &raws {
        let Some((first, all_day, zone)) = r.start else { continue };
        if r.cancelled {
            continue;
        }
        let start = here(first, zone);
        let len = r.end.map(|end| end.saturating_sub(start).max(0)).or(r.length).unwrap_or(if all_day { DAY } else { 0 });
        // DURATION must end within the range of four-digit calendar dates.
        if start.saturating_add(len) > Date::new(10_000, 1, 1).at(0) {
            continue;
        }
        let exceptions = moved.get(r.uid.as_str()).filter(|_| r.recurrence_id.is_none());
        let mut push = |t: i64| {
            let s = here(t, zone);
            let end = s.checked_add(len)?;
            if s < hi && (end > lo || s >= lo) && r.skip.binary_search(&s).is_err() && !exceptions.is_some_and(|times| times.contains(&s)) {
                room.events = room.events.checked_sub(1)?;
                room.text = room.text.checked_sub(r.title.len() + r.place.len())?;
                out.push(Event { title: r.title.clone(), place: r.place.clone(), start: s, end, all_day });
            }
            Some(())
        };
        if r.rule.is_empty() || r.recurrence_id.is_some() {
            push(first)?;
        } else {
            // It repeats by the clocks of its zone. Those here may change on another day, so each one is translated by itself.
            repeat(&r.rule, first, lo.saturating_sub(len).saturating_sub(APART), hi + APART, &|u| zone.map_or_else(|| to_local(u), |z| z.clock(u)), &mut work, &mut push)?;
        }
    }
    out.sort_by(|a, b| (a.start, &a.title).cmp(&(b.start, &b.title)));
    *budget = room;
    Some(out)
}

/// The times are by the clocks the rule goes by, and `to_local` turns UTC seconds into those.
fn repeat(rule: &str, start: i64, lo: i64, hi: i64, to_local: &dyn Fn(i64) -> i64, work: &mut usize, push: &mut dyn FnMut(i64) -> Option<()>) -> Option<()> {
    let get = |k: &str| rule.split(';').find_map(|p| p.split_once('=').filter(|x| x.0 == k).map(|x| x.1));
    let step = get("INTERVAL").and_then(|v| v.parse::<i64>().ok()).unwrap_or(1).max(1);
    let mut left = get("COUNT").and_then(|v| v.parse::<i64>().ok()).unwrap_or(i64::MAX);
    let until = get("UNTIL").and_then(|v| stamp(v, to_local)).map(|(t, day)| if day { t + DAY - 1 } else { t }).unwrap_or(i64::MAX);
    let (d0, tod) = (Date::of(start), start.rem_euclid(DAY));
    let names = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
    let by: BTreeSet<(i64, usize)> = get("BYDAY")
        .map(|v| {
            v.split(',')
                .filter_map(|x| {
                    let (n, d) = x.split_at_checked(x.len().checked_sub(2)?)?;
                    let n = if n.is_empty() { 0 } else { n.parse::<i64>().ok()? };
                    if !(-53..=53).contains(&n) {
                        return None;
                    }
                    Some((n, names.iter().position(|m| *m == d)?))
                })
                .collect()
        })
        .unwrap_or_default();
    let weekdays: BTreeSet<_> = by.iter().map(|b| b.1).collect();
    let numbers = |k: &str, max: i64| -> BTreeSet<i64> { get(k).into_iter().flat_map(|v| v.split(',')).filter_map(|n| n.parse().ok()).filter(|n| (-max..=max).contains(n)).collect() };
    let (places, mut dates, mut months) = (numbers("BYSETPOS", 366), numbers("BYMONTHDAY", 31), numbers("BYMONTH", 12));
    if by.is_empty() && dates.is_empty() {
        dates.insert(d0.d as i64);
    }
    months.retain(|&m| m > 0);
    let freq = get("FREQ").unwrap_or("");
    // The days of these months that fit, each once and in order, before COUNT and UNTIL are applied.
    let fitting = |months: &[Date]| -> Vec<Date> {
        let fits = |first: &Date, day: i64| {
            let len = first.month_len() as i64;
            let w = (first.weekday() + day as usize) % 7;
            let nth = day / 7 + 1;
            let from_end = -((len - 1 - day) / 7 + 1);
            (by.is_empty() || [0, nth, from_end].iter().any(|&n| by.contains(&(n, w)))) && (dates.is_empty() || dates.contains(&(day + 1)) || dates.contains(&(day - len)))
        };
        let days: Vec<Date> = months.iter().flat_map(|first| (0..first.month_len() as i64).filter(|&day| fits(first, day)).map(|day| first.add(day))).collect();
        // "The second Tuesday" is `BYDAY=TU;BYSETPOS=2` in some programs, "the last working day" in all of them.
        let n = days.len() as i64;
        days.into_iter().zip(1..).filter(|(_, i)| places.is_empty() || places.contains(i) || places.contains(&(i - n - 1))).map(|d| d.0).collect()
    };
    // Work in calendar periods. Bounding the index before multiplying
    // also handles an INTERVAL as large as i64::MAX without wrapping.
    let period = |d: Date| match freq {
        "DAILY" => d.days(),
        "WEEKLY" => (d.days() + 3).div_euclid(7),
        "MONTHLY" => i64::from(d.y) * 12 + i64::from(d.m),
        "YEARLY" => i64::from(d.y),
        _ => 0,
    };
    let last = until.min(hi.saturating_sub(1)).min(Date::new(10_000, 1, 1).at(0) - 1);
    if last < start || last < lo || left <= 0 {
        return Some(());
    }
    let index = |t| (period(Date::of(t)) - period(d0)) / step;
    // COUNT includes occurrences before the visible range, even when
    // exceptions hide them. Only skip whole periods for uncounted rules.
    let first = if left == i64::MAX { index(lo.max(start)) } else { 0 };
    let cost = match freq {
        "YEARLY" if !months.is_empty() => 31 * months.len(),
        "MONTHLY" => 31,
        "WEEKLY" => weekdays.len().max(1),
        _ => 1,
    };
    for i in first..=index(last) {
        *work = work.checked_sub(cost)?;
        let k = i * step;
        let mut emit = |d: Date| -> Option<()> {
            let t = d.days() * DAY + tod;
            if t >= start && t <= last && left > 0 {
                left -= 1;
                if t >= lo {
                    push(t)?;
                }
            }
            Some(())
        };
        match freq {
            "DAILY" => {
                let d = d0.add(k);
                if weekdays.is_empty() || weekdays.contains(&d.weekday()) {
                    emit(d)?;
                }
            }
            "WEEKLY" if weekdays.is_empty() => emit(d0.add(7 * k))?,
            "WEEKLY" => {
                let mon = d0.week_start(true).add(7 * k);
                for &w in &weekdays {
                    emit(mon.add(w as i64))?;
                }
            }
            "MONTHLY" => {
                let first = Date { d: 1, ..d0 }.add_months(k as i32);
                for d in fitting(&[first]) {
                    emit(d)?;
                }
            }
            "YEARLY" if !months.is_empty() => {
                let firsts: Vec<Date> = months.iter().map(|&m| Date { y: d0.y + k as i32, m: m as u8, d: 1 }).collect();
                for d in fitting(&firsts) {
                    emit(d)?;
                }
            }
            "YEARLY" => {
                let d = Date { y: d0.y + k as i32, ..d0 };
                if d.d <= d.month_len() {
                    emit(d)?;
                }
            }
            _ => emit(d0)?,
        }
        if left <= 0 {
            break;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn list(body: &str, from: Date, days: i64) -> Vec<(String, String)> {
        let t = format!("BEGIN:VCALENDAR\r\n{}\r\nEND:VCALENDAR", body.replace('\n', "\r\n"));
        events(&t, from, from.add(days), &|u| u + 3600).into_iter().map(|e| (e.title, format!("{} {}", Date::of(e.start).key(), crate::date::clock(crate::date::minutes(e.start), true)))).collect()
    }
    #[test]
    fn single_folded_and_utc() {
        let r = list("BEGIN:VEVENT\nSUMMARY:Design\\, rev\n iew\nDTSTART:20261224T130000Z\nDTEND:20261224T140000Z\nBEGIN:VALARM\nSUMMARY:no\nEND:VALARM\nEND:VEVENT", Date::new(2026, 12, 24), 1);
        assert_eq!(r, [("Design, review".to_string(), "2026-12-24 14:00".to_string())]);
    }
    /// The way Google writes it.
    const NEW_YORK: &str = "BEGIN:VTIMEZONE\nTZID:America/New_York\nBEGIN:DAYLIGHT\nTZOFFSETFROM:-0500\nTZOFFSETTO:-0400\nDTSTART:19700308T020000\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU\nEND:DAYLIGHT\nBEGIN:STANDARD\nTZOFFSETFROM:-0400\nTZOFFSETTO:-0500\nDTSTART:19701101T020000\nRRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU\nEND:STANDARD\nEND:VTIMEZONE";
    #[test]
    fn other_time_zones() {
        let at = |event: &str, from: Date, days| list(&format!("{NEW_YORK}\nBEGIN:VEVENT\nUID:a\nSUMMARY:x\n{event}\nEND:VEVENT"), from, days).into_iter().map(|e| e.1).collect::<Vec<_>>();
        let standup = "DTSTART;TZID=America/New_York:20261207T093000\nRRULE:FREQ=WEEKLY;BYDAY=MO";
        assert_eq!(at(standup, Date::new(2026, 12, 21), 7), ["2026-12-21 15:30"]);
        assert_eq!(at(standup, Date::new(2027, 3, 8), 14), ["2027-03-08 15:30", "2027-03-15 14:30"], "they change their clocks, we do not");
        assert_eq!(at("DTSTART;TZID=America/New_York:20261204T200000\nRRULE:FREQ=WEEKLY;BYDAY=FR", Date::new(2026, 12, 12), 7), ["2026-12-12 2:00"], "still Friday over there");
        assert_eq!(
            at(
                "DTSTART;TZID=America/New_York:20261207T093000\nRRULE:FREQ=DAILY;UNTIL=20261211T143000Z\nEXDATE;TZID=America/New_York:20261208T093000\nEXDATE:20261209T143000Z\nEND:VEVENT\nBEGIN:VEVENT\nUID:a\nRECURRENCE-ID;TZID=America/New_York:20261210T093000\nDTSTART;TZID=America/New_York:20261210T110000",
                Date::new(2026, 12, 7), 7),
            ["2026-12-07 15:30", "2026-12-10 17:00", "2026-12-11 15:30"]
        );
        assert_eq!(at("DTSTART;VALUE=DATE;TZID=America/New_York:20261224", Date::new(2026, 12, 24), 1), ["2026-12-24 0:00"], "a whole day stays one");
        assert_eq!(at("DTSTART;TZID=Nowhere:20261224T093000", Date::new(2026, 12, 24), 1), ["2026-12-24 9:30"]);
    }
    #[test]
    fn time_zones_of_outlook() {
        let zone = "BEGIN:VTIMEZONE\nTZID:(UTC-05:00) Eastern Time\\, US\nBEGIN:STANDARD\nDTSTART:16010101T020000\nTZOFFSETFROM:-0400\nTZOFFSETTO:-0500\nRRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=1SU;BYMONTH=11\nEND:STANDARD\nBEGIN:DAYLIGHT\nDTSTART:16010101T020000\nTZOFFSETFROM:-0500\nTZOFFSETTO:-0400\nRRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=2SU;BYMONTH=3\nEND:DAYLIGHT\nEND:VTIMEZONE";
        let r =
            list(&format!("{zone}\nBEGIN:VEVENT\nSUMMARY:x\nDTSTART;TZID=\"(UTC-05:00) Eastern Time, US\":20260601T093000\nRRULE:FREQ=MONTHLY;BYMONTHDAY=1\nEND:VEVENT"), Date::new(2026, 10, 15), 60);
        assert_eq!(r.iter().map(|e| e.1.as_str()).collect::<Vec<_>>(), ["2026-11-01 15:30", "2026-12-01 15:30"]);
    }
    #[test]
    fn clocks_that_change() {
        let zones = zones(&format!("\n{NEW_YORK}\n"), Date::new(2030, 1, 1).at(0), &mut 2_000_000).unwrap();
        let ny = &zones[1];
        let utc = |m, d, minutes| crate::date::clock(crate::date::minutes(ny.utc(Date::new(2007, m, d).at(minutes))), true);
        // Both examples are from RFC 5545, 3.3.5.
        assert_eq!(utc(11, 4, 90), "5:30", "twice that night, and the first time is meant");
        assert_eq!(utc(3, 11, 150), "7:30", "never that night, so it is an hour later");
        for (m, d) in [(1, 1), (3, 10), (3, 12), (7, 1), (11, 3), (11, 5)] {
            let t = Date::new(2027, m, d).at(720);
            assert_eq!(ny.clock(ny.utc(t)), t);
        }
    }
    #[test]
    fn utc_does_not_follow_the_clocks_here() {
        let summer = Date::new(2026, 10, 25).at(60);
        let here = |utc| utc + if utc < summer { 7200 } else { 3600 };
        let t = "BEGIN:VEVENT\nDTSTART:20261019T130000Z\nRRULE:FREQ=WEEKLY\nEND:VEVENT";
        let hours: Vec<_> = events(t, Date::new(2026, 10, 19), Date::new(2026, 11, 1), &here).iter().map(|e| crate::date::minutes(e.start) / 60).collect();
        assert_eq!(hours, [15, 14]);
    }
    #[test]
    fn rules_that_name_months_and_days() {
        let days = |rule: &str, start: &str, n| {
            let r = list(&format!("BEGIN:VEVENT\nSUMMARY:x\nDTSTART:{start}\nRRULE:{rule}\nEND:VEVENT"), Date::new(2026, 11, 1), n);
            r.into_iter().map(|e| e.1.split(' ').next().unwrap().to_string()).collect::<Vec<_>>()
        };
        assert_eq!(days("FREQ=YEARLY;BYMONTH=11;BYDAY=4TH", "20251127T090000", 400), ["2026-11-26", "2027-11-25"], "Thanksgiving");
        assert_eq!(days("FREQ=YEARLY;BYMONTH=12,11;BYMONTHDAY=24", "20251124T090000", 60), ["2026-11-24", "2026-12-24"]);
        assert_eq!(days("FREQ=MONTHLY;BYMONTHDAY=1,-1", "20251101T090000", 61), ["2026-11-01", "2026-11-30", "2026-12-01", "2026-12-31"]);
        assert_eq!(days("FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30", "20260101T090000", 400), [""; 0]);
    }
    #[test]
    fn weekly_with_exceptions_and_moves() {
        let r = list(
            "BEGIN:VEVENT\nUID:a\nSUMMARY:Standup\nDTSTART;TZID=Europe/Warsaw:20261130T093000\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE,FR\nEXDATE;TZID=Europe/Warsaw:20261225T093000\nEND:VEVENT\nBEGIN:VEVENT\nUID:a\nRECURRENCE-ID:20261223T093000\nSUMMARY:Standup late\nDTSTART:20261223T110000\nEND:VEVENT",
            Date::new(2026, 12, 21), 7);
        assert_eq!(r.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["2026-12-21 9:30", "2026-12-23 11:00"]);
    }
    #[test]
    fn rules() {
        let one =
            |rule: &str, start: &str, from: Date, days| list(&format!("BEGIN:VEVENT\nSUMMARY:x\nDTSTART:{start}\nRRULE:{rule}\nEND:VEVENT"), from, days).into_iter().map(|x| x.1).collect::<Vec<_>>();
        assert_eq!(one("FREQ=DAILY;COUNT=3", "20261224T100000", Date::new(2026, 12, 20), 30).len(), 3);
        assert_eq!(one("FREQ=DAILY;INTERVAL=2;UNTIL=20261230", "20261224T100000", Date::new(2026, 12, 20), 30).len(), 4);
        assert_eq!(one("FREQ=MONTHLY;BYDAY=-1FR", "20261127T100000", Date::new(2026, 12, 1), 31), ["2026-12-25 10:00"]);
        assert_eq!(one("FREQ=MONTHLY;BYDAY=2TU", "20261110T100000", Date::new(2026, 12, 1), 31), ["2026-12-08 10:00"]);
        assert_eq!(one("FREQ=MONTHLY", "20260131T100000", Date::new(2026, 3, 1), 31), ["2026-03-31 10:00"]);
        assert_eq!(one("FREQ=YEARLY", "19900315", Date::new(2027, 3, 1), 31), ["2027-03-15 0:00"]);
        assert_eq!(one("FREQ=SECONDLY", "20261224T100000", Date::new(2026, 12, 24), 1).len(), 1);
    }
    #[test]
    fn monthly_plain_weekdays_include_every_match() {
        let r = list("BEGIN:VEVENT\nSUMMARY:x\nDTSTART:20261207T090000\nRRULE:FREQ=MONTHLY;BYDAY=MO;COUNT=5\nEND:VEVENT", Date::new(2026, 12, 1), 50);
        assert_eq!(r.iter().map(|e| e.1.as_str()).collect::<Vec<_>>(), ["2026-12-07 9:00", "2026-12-14 9:00", "2026-12-21 9:00", "2026-12-28 9:00", "2027-01-04 9:00",]);
    }
    #[test]
    fn monthly_weekdays_are_counted_in_date_order() {
        let r = list("BEGIN:VEVENT\nSUMMARY:x\nDTSTART:20261207T090000\nRRULE:FREQ=MONTHLY;BYDAY=-1FR,1MO;COUNT=3\nEND:VEVENT", Date::new(2026, 12, 1), 62);
        assert_eq!(r.iter().map(|e| e.1.as_str()).collect::<Vec<_>>(), ["2026-12-07 9:00", "2026-12-25 9:00", "2027-01-04 9:00"]);
    }
    #[test]
    fn monthly_overlapping_weekdays_count_once() {
        let r = list("BEGIN:VEVENT\nSUMMARY:x\nDTSTART:20260803T090000\nRRULE:FREQ=MONTHLY;BYDAY=1MO,-5MO;COUNT=3\nEXDATE:20260907T090000\nEND:VEVENT", Date::new(2026, 8, 1), 92);
        assert_eq!(r.iter().map(|e| e.1.as_str()).collect::<Vec<_>>(), ["2026-08-03 9:00", "2026-10-05 9:00"]);
    }
    #[test]
    fn monthly_weekdays_respect_start_and_until() {
        let r = list("BEGIN:VEVENT\nSUMMARY:x\nDTSTART:20261209T090000\nRRULE:FREQ=MONTHLY;BYDAY=WE,MO;UNTIL=20270104T090000\nEND:VEVENT", Date::new(2026, 12, 1), 45);
        assert_eq!(
            r.iter().map(|e| e.1.as_str()).collect::<Vec<_>>(),
            ["2026-12-09 9:00", "2026-12-14 9:00", "2026-12-16 9:00", "2026-12-21 9:00", "2026-12-23 9:00", "2026-12-28 9:00", "2026-12-30 9:00", "2027-01-04 9:00",]
        );
    }
    #[test]
    fn monthly_places_among_the_weekdays() {
        let days = |rule: &str| {
            let r = list(&format!("BEGIN:VEVENT\nSUMMARY:x\nDTSTART:20261201T090000\nRRULE:FREQ=MONTHLY;{rule}\nEND:VEVENT"), Date::new(2026, 12, 1), 62);
            r.into_iter().map(|e| e.1.split(' ').next().unwrap().to_string()).collect::<Vec<_>>()
        };
        assert_eq!(days("BYDAY=TU;BYSETPOS=2"), ["2026-12-08", "2027-01-12"], "the second Tuesday");
        assert_eq!(days("BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1"), ["2026-12-31", "2027-01-29"], "the last working day");
        assert_eq!(days("BYDAY=SA,SU;BYSETPOS=1,-1;COUNT=3"), ["2026-12-05", "2026-12-27", "2027-01-02"]);
    }
    #[test]
    fn daily_keeps_to_its_weekdays() {
        let r = list("BEGIN:VEVENT\nSUMMARY:x\nDTSTART:20261221T090000\nRRULE:FREQ=DAILY;BYDAY=MO,TU,WE,TH,FR;COUNT=7\nEND:VEVENT", Date::new(2026, 12, 21), 14);
        assert_eq!(
            r.iter().map(|e| e.1.as_str()).collect::<Vec<_>>(),
            ["2026-12-21 9:00", "2026-12-22 9:00", "2026-12-23 9:00", "2026-12-24 9:00", "2026-12-25 9:00", "2026-12-28 9:00", "2026-12-29 9:00"]
        );
    }
    #[test]
    fn length_from_duration() {
        let len = |body: &str| {
            let t = format!("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:x\r\n{body}\r\nEND:VEVENT\r\nEND:VCALENDAR");
            events(&t, Date::new(2026, 12, 20), Date::new(2026, 12, 31), &|u| u).into_iter().map(|e| (e.end - e.start) / 60).collect::<Vec<_>>()
        };
        assert_eq!(len("DTSTART:20261222T090000\r\nDURATION:PT1H30M"), [90]);
        assert_eq!(len("DTSTART;VALUE=DATE:20261222\r\nDURATION:P2D"), [2 * 24 * 60]);
        assert_eq!(len("DTSTART:20261222T090000\r\nDURATION:P1W"), [7 * 24 * 60]);
        assert_eq!(len("DTSTART:20261222T090000\r\nDTEND:20261222T100000\r\nDURATION:PT5H"), [60], "DTEND wins");
        for bad in ["P1M", "PT", "P", "-PT1H", "PT1H5", "PTXH"] {
            assert_eq!(len(&format!("DTSTART:20261222T090000\r\nDURATION:{bad}")), [0], "{bad}");
        }
    }
    #[test]
    fn old_series_jump_to_the_window_without_losing_interval_or_count() {
        let start = Date::new(1601, 1, 1);
        let from = Date::new(2026, 12, 21);
        let mut work = 3;
        let mut hits = vec![];
        repeat("FREQ=DAILY", start.at(0), from.at(0), from.add(3).at(0), &|u| u, &mut work, &mut |t| {
            hits.push(t);
            Some(())
        })
        .unwrap();
        assert_eq!(hits, [from.at(0), from.add(1).at(0), from.add(2).at(0)]);
        assert_eq!(work, 0);
        let query = |rule: &str| list(&format!("BEGIN:VEVENT\nDTSTART:20261207\nRRULE:{rule}\nEND:VEVENT"), from, 14);
        assert!(query("FREQ=WEEKLY;COUNT=2").is_empty());
        assert_eq!(query("FREQ=WEEKLY;BYDAY=MO,MO,WE;COUNT=5").len(), 1);
        assert_eq!(query("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,MO,WE").len(), 2);
        assert_eq!(query("FREQ=DAILY;INTERVAL=3")[0].1, "2026-12-22 0:00");
    }

    #[test]
    fn extreme_intervals_and_durations_never_wrap() {
        let from = Date::new(2026, 12, 24);
        for freq in ["DAILY", "WEEKLY", "MONTHLY", "YEARLY"] {
            let rule = format!("BEGIN:VEVENT\nDTSTART:20261224\nRRULE:FREQ={freq};INTERVAL={}\nEND:VEVENT", i64::MAX);
            assert_eq!(list(&rule, from, 400).len(), 1);
        }
        let huge = format!("BEGIN:VEVENT\nDTSTART:20261224\nDURATION:PT{}S\nEND:VEVENT", i64::MAX);
        assert!(list(&huge, from, 1).is_empty());
        let explicit = huge.replace("DURATION:", "DTEND:20261225\nDURATION:");
        assert_eq!(list(&explicit, from, 1).len(), 1);
    }

    #[test]
    fn exhausted_budget_rejects_whole_series_and_allows_fallback() {
        let from = Date::new(2026, 12, 24);
        let body = "BEGIN:VEVENT\nDTSTART:20261224\nSUMMARY:abcd\nLOCATION:é\nRRULE:FREQ=DAILY;COUNT=3\nEND:VEVENT";
        let parse = |s: &str, room: &mut Budget| try_events(s, from, from.add(10), &|u| u, room);
        for (events, text) in [(2, 18), (3, 17)] {
            let mut room = Budget { events, text };
            assert!(parse(body, &mut room).is_none());
            assert_eq!((room.events, room.text), (events, text));
            assert_eq!(parse(&body.replace("COUNT=3", "COUNT=2"), &mut room).unwrap().len(), 2);
            assert_eq!((room.events, room.text), (events - 2, text - 12));
        }
    }

    #[test]
    fn impossible_rules_and_zone_changes_have_finite_budgets() {
        let from = Date::new(2026, 1, 1);
        let mut work = 31;
        let result = repeat("FREQ=MONTHLY;BYMONTHDAY=0", from.at(0), from.at(0), from.add(100).at(0), &|u| u, &mut work, &mut |_| panic!("no matches"));
        assert!(result.is_none());
        let zone = "\nBEGIN:VTIMEZONE\nTZID:X\nBEGIN:STANDARD\nTZOFFSETFROM:+0000\nTZOFFSETTO:+0100\nDTSTART:16010101T000000\nRRULE:FREQ=DAILY\nEND:STANDARD\nEND:VTIMEZONE";
        assert!(zones(zone, from.at(0), &mut 100_000).is_none());
    }
    #[test]
    fn garbage_is_harmless() {
        assert!(events("BEGIN:VEVENT\nDTSTART:2026\nDTSTART:ąąąąąąąąąąąą\nRRULE:FREQ=WEEKLY;BYDAY=X\nRRULE:FREQ=WEEKLY;BYDAY=€\nEND:VEVENT", Date::new(2026, 1, 1), Date::new(2026, 2, 1), &|x| x)
            .is_empty());
    }
}

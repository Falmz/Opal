//! How much of an AI plan is used up, read from what the tools leave on this PC.
use crate::config::{Ai, Number, Seat};
use crate::date::{Date, DAY};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

const MAX_ACCOUNTS: usize = 128;
const MAX_WINDOWS: usize = 64;

fn display_text(s: &str) -> String {
    s.chars().take(256).filter(|c| !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    /// What is limited, when it is not simply everything: a model, a feature.
    pub label: String,
    /// Per cent.
    pub used: f32,
    /// Unix seconds; 0 when nobody said.
    pub resets_at: i64,
    pub length: i64,
}

/// One account somewhere.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// Stays the same from one reading to the next, whoever did the reading.
    pub id: String,
    pub name: String,
    /// Whose service it is; may be the same as the name.
    pub maker: String,
    pub windows: Vec<Window>,
    /// When the numbers were written, Unix seconds.
    pub seen: i64,
    /// How often a limit can still be reset by hand.
    pub spare: u32,
}

/// Something worth telling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    NearlyOut,
    Fresh,
}
const NEARLY: f32 = 90.0;

/// What happened between two readings of the same limit, in per cent.
pub fn turn(was: f32, is: f32) -> Option<Turn> {
    match (was >= NEARLY, is >= NEARLY) {
        (false, true) => Some(Turn::NearlyOut),
        (true, false) if is < was / 2.0 => Some(Turn::Fresh),
        _ => None,
    }
}

impl Window {
    fn used_at(&self, now: i64) -> f32 {
        if self.resets_at > 0 && now >= self.resets_at {
            0.0
        } else {
            self.used
        }
    }

    /// The window as of `now`: after its reset nothing is used.
    pub fn current(&self, now: i64) -> Window {
        Window { used: self.used_at(now), ..self.clone() }
    }
    /// How much of its time has gone by, 0–1.
    pub fn gone(&self, now: i64) -> Option<f32> {
        let left = self.resets_at.saturating_sub(now);
        (self.length > 0 && left > 0 && left <= self.length).then_some(1.0 - left as f32 / self.length as f32)
    }
    /// In how many seconds it will be used up, if things go on like this and that is before the reset.
    pub fn runs_out(&self, now: i64) -> Option<i64> {
        let left = self.resets_at.saturating_sub(now);
        let gone = self.length.saturating_sub(left);
        // The first moments of a window say little about the rest.
        if left <= 0 || gone <= self.length / 20 || self.used <= 1.0 {
            return None;
        }
        let empty = ((100.0 - self.used) * gone as f32 / self.used) as i64;
        (empty < left).then_some(empty.max(0))
    }
}

impl Plan {
    /// The one number that stands for the whole plan.
    pub fn main(&self, which: Number, now: i64) -> Option<Window> {
        // A limit on everything says more than one on a single model.
        let whole = self.windows.iter().any(|w| w.label.is_empty());
        let from = self.windows.iter().filter(|w| !whole || w.label.is_empty());
        match which {
            Number::Fullest => from.max_by(|a, b| a.used_at(now).total_cmp(&b.used_at(now))),
            Number::Session => from.min_by_key(|w| w.length),
            Number::Week => from.min_by_key(|w| w.length.abs_diff(7 * DAY)),
        }
        .map(|w| w.current(now))
    }
}

/// Where each account is shown. Unless told otherwise, the first account of each of the first three
/// services is on the bar.
pub fn seats(cfg: &Ai, plans: &[Plan]) -> Vec<Seat> {
    let mut makers = HashSet::new();
    plans
        .iter()
        .map(|p| {
            let first = makers.insert(p.maker.as_str());
            cfg.accounts.get(&p.id).copied().unwrap_or(if first && makers.len() <= 3 { Seat::Bar } else { Seat::Panel })
        })
        .collect()
}

/// The same account can be read in more than one way: keep the newest numbers, in the order of first sight.
pub fn merge(all: Vec<Plan>) -> Vec<Plan> {
    let mut out: Vec<Plan> = vec![];
    let mut indices = HashMap::<String, usize>::new();
    for p in all {
        if let Some(&i) = indices.get(&p.id) {
            if p.seen > out[i].seen {
                out[i] = p;
            }
        } else {
            indices.insert(p.id.clone(), out.len());
            out.push(p);
        }
    }
    out
}

fn num(v: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|k| v.get(k)).and_then(|x| x.as_f64().or_else(|| x.as_str()?.parse().ok())).filter(|n| n.is_finite())
}
fn percent(v: &Value, keys: &[&str]) -> Option<f32> {
    Some(num(v, keys)?.clamp(0.0, 100.0) as f32)
}
/// Whole seconds, within reason: what is read may be anything.
fn secs(n: f64) -> i64 {
    n.clamp(0.0, 1e11) as i64
}
fn length(minutes: Option<f64>) -> i64 {
    secs(minutes.unwrap_or(0.0) * 60.0)
}
/// A moment as Unix seconds, or written out: `2026-12-26T17:50:51.000Z`.
fn moment(v: &Value) -> Option<i64> {
    if let Some(n) = v.as_f64() {
        // Some count in thousandths.
        return Some(secs(if n > 1e11 { n / 1000.0 } else { n }));
    }
    let s = v.as_str()?;
    let day = Date::parse(s.get(..10)?)?;
    let part = |r: std::ops::Range<usize>| s.get(r).and_then(|x| x.parse::<i64>().ok());
    let mut t = day.days() * DAY;
    if s.len() > 10 {
        t += part(11..13)? * 3600 + part(14..16)? * 60 + part(17..19).unwrap_or(0);
    }
    // `+02:00` at the end.
    let zone = s.len().checked_sub(6).and_then(|i| s.get(i..)).filter(|z| s.len() > 19 && z.starts_with(['+', '-']) && z.as_bytes()[3] == b':');
    if let Some(z) = zone {
        let away = z.get(1..3)?.parse::<i64>().ok()? * 3600 + z.get(4..6)?.parse::<i64>().ok()? * 60;
        t -= if z.starts_with('-') { -away } else { away };
    }
    Some(t)
}

/// What Claude Code passes to a status line command on stdin.
pub fn claude(json: &str, seen: i64) -> Option<Plan> {
    let v: Value = serde_json::from_str(json).ok()?;
    claude_plan(&v, seen)
}

/// The built-in status line writes this label directly to a terminal.
pub fn claude_model(v: &Value) -> String {
    v.pointer("/model/display_name").and_then(Value::as_str).map(display_text).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "Claude".into())
}

pub fn claude_plan(v: &Value, seen: i64) -> Option<Plan> {
    let limits = v.get("rate_limits")?;
    let win = |k: &str, length: i64| {
        let w = limits.get(k)?;
        Some(Window { label: String::new(), used: percent(w, &["used_percentage"])?, resets_at: secs(num(w, &["resets_at"])?), length })
    };
    let windows: Vec<_> = [win("five_hour", 5 * 3600), win("seven_day", 7 * DAY)].into_iter().flatten().collect();
    (!windows.is_empty()).then(|| Plan { id: "claude".into(), name: "Claude".into(), maker: "Claude".into(), windows, seen, spare: 0 })
}

/// Keep only normalized counters, even if a future version supplies more
/// fields inside rate_limits. Older readers accept the same envelope.
pub fn claude_cache(plan: &Plan) -> Value {
    let mut limits = serde_json::Map::new();
    for w in &plan.windows {
        let key = if w.length == 5 * 3600 { "five_hour" } else { "seven_day" };
        limits.insert(key.into(), serde_json::json!({"used_percentage": w.used, "resets_at": w.resets_at}));
    }
    serde_json::json!({"rate_limits": limits})
}

/// The last limits recorded in a Codex session file (one JSON object per line).
pub fn codex(jsonl: &str, seen: i64) -> Option<Plan> {
    jsonl.lines().rev().filter(|l| l.contains("rate_limits")).find_map(|l| {
        let v: Value = serde_json::from_str(l).ok()?;
        let limits = v.pointer("/payload/rate_limits").or_else(|| v.get("rate_limits"))?;
        let mut windows = vec![];
        for k in ["primary", "secondary"] {
            let Some(w) = limits.get(k).filter(|w| w.is_object()) else { continue };
            let long = num(w, &["window_minutes"]).map(|m| length(Some(m))).unwrap_or(if k == "primary" { 5 * 3600 } else { 7 * DAY });
            let Some(resets_at) = num(w, &["resets_at", "resetsAt", "reset_at"]).map(secs).or_else(|| num(w, &["resets_in_seconds"]).map(|t| seen.saturating_add(secs(t)))) else { continue };
            let Some(used) = percent(w, &["used_percent", "usedPercent"]) else { continue };
            windows.push(Window { label: String::new(), used, resets_at, length: long });
        }
        (!windows.is_empty()).then(|| Plan { id: "codex".into(), name: "Codex".into(), maker: "Codex".into(), windows, seen, spare: 0 })
    })
}

/// One of the files in which T3 Code keeps what it knows about a provider.
pub fn t3(json: &str) -> Option<Plan> {
    let v: Value = serde_json::from_str(json).ok()?;
    t3_plan(&v)
}

fn t3_plan(v: &Value) -> Option<Plan> {
    let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default();
    if v.get("enabled").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let limits = v.get("usageLimits")?;
    let windows: Vec<_> = limits
        .get("windows")?
        .as_array()?
        .iter()
        .filter_map(|w| {
            let label = w.get("label").and_then(Value::as_str).unwrap_or_default();
            Some(Window {
                label: if ["", "Session", "Weekly", "Monthly", "Overall"].contains(&label) { String::new() } else { display_text(label) },
                used: percent(w, &["usedPercent"])?,
                resets_at: w.get("resetsAt").and_then(moment).unwrap_or(0),
                length: length(num(w, &["windowDurationMins"])),
            })
        })
        .take(MAX_WINDOWS)
        .collect();
    let (driver, instance) = (text("driver"), text("instanceId"));
    if driver.len() > 1024 || instance.len() > 1024 {
        return None;
    }
    let maker = match driver {
        "claudeAgent" => "Claude".into(),
        "opencode" => "OpenCode".into(),
        d => crate::i18n::capital(&display_text(d)),
    };
    let id = match instance {
        "claudeAgent" => "claude",
        "" => driver,
        i => i,
    };
    if windows.is_empty() || id.is_empty() {
        return None;
    }
    Some(Plan {
        id: id.into(),
        name: if text("displayName").is_empty() { maker.clone() } else { display_text(text("displayName")) },
        maker,
        windows,
        seen: limits.get("checkedAt").and_then(moment).unwrap_or(0),
        spare: limits.pointer("/resetCredits/availableCount").and_then(Value::as_u64).unwrap_or(0).min(u32::MAX as u64) as u32,
    })
}

/// Numbers somebody writes down for us: one account, a list of them, or `{"accounts": […]}`.
/// `{"name": "…", "windows": [{"label": "…", "used": 42, "of": 100, "resets_at": …, "minutes": 10080}]}`
pub fn own(json: &str, from: &str, seen: i64) -> Vec<Plan> {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return vec![] };
    if let Some(p) = t3_plan(&v) {
        return vec![p];
    }
    let list: &[Value] = match v.get("accounts").unwrap_or(&v) {
        Value::Array(a) => a,
        one => std::slice::from_ref(one),
    };
    let plan = |v: &Value| {
        let raw = v.get("name")?.as_str()?;
        if raw.len() > 1024 {
            return None;
        }
        let name = display_text(raw);
        if name.trim().is_empty() {
            return None;
        }
        let one = |w: &Value| {
            let of = if w.get("of").is_some() { num(w, &["of"]).filter(|o| *o > 0.0)? } else { 100.0 };
            Some(Window {
                label: display_text(w.get("label").and_then(Value::as_str).unwrap_or_default()),
                used: (num(w, &["used"])? / of * 100.0).clamp(0.0, 100.0) as f32,
                resets_at: w.get("resets_at").and_then(moment).unwrap_or(0),
                length: length(num(w, &["minutes"])),
            })
        };
        let windows: Vec<_> = v.get("windows")?.as_array()?.iter().filter_map(one).take(MAX_WINDOWS).collect();
        let seen = v.get("seen").and_then(moment).unwrap_or(seen);
        (!windows.is_empty()).then(|| Plan { id: format!("{from}#{raw}"), maker: name.clone(), name, windows, seen, spare: 0 })
    };
    list.iter().filter_map(plan).take(MAX_ACCOUNTS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn win(used: f32, resets_at: i64, length: i64) -> Window {
        Window { label: String::new(), used, resets_at, length }
    }
    #[test]
    fn reads_claude() {
        let p = claude(r#"{"model":{},"rate_limits":{"five_hour":{"used_percentage":34,"resets_at":1000},"seven_day":{"used_percentage":58.5,"resets_at":2000}}}"#, 5).unwrap();
        assert_eq!(p.windows, [win(34.0, 1000, 18000), win(58.5, 2000, 7 * DAY)]);
        assert_eq!(claude(r#"{"rate_limits":{}}"#, 0), None);
        assert_eq!(claude("nope", 0), None);
    }
    #[test]
    fn reads_the_last_codex_line() {
        let f = "{\"payload\":{\"type\":\"token_count\",\"rate_limits\":{\"primary\":{\"used_percent\":10.0,\"window_minutes\":300,\"resets_at\":50}}}}\n{\"x\":1}\n{\"payload\":{\"rate_limits\":{\"primary\":{\"used_percent\":46.0,\"window_minutes\":300,\"resets_at\":99},\"secondary\":{\"used_percent\":61.0,\"window_minutes\":10080,\"resets_in_seconds\":10}}}}\nbroken rate_limits";
        assert_eq!(codex(f, 100).unwrap().windows, [win(46.0, 99, 18000), win(61.0, 110, 7 * DAY)]);
    }
    const T3: &str = r#"{"displayName":"Work","driver":"cursor","instanceId":"cursor_work","enabled":true,"auth":{"x":1},"usageLimits":{"checkedAt":"1970-01-02T00:00:10.500Z","windows":[
        {"id":"a","kind":"monthly","label":"Other Models","usedPercent":100,"resetsAt":"1970-01-03T01:00:00.000Z","windowDurationMins":44640},
        {"id":"t","kind":"monthly","label":"Overall","usedPercent":66.6,"resetsAt":"1970-01-03T01:00:00.000Z","windowDurationMins":44640}],"resetCredits":{"availableCount":2}}}"#;
    #[test]
    fn reads_t3_code() {
        let p = t3(T3).unwrap();
        assert_eq!((p.id.as_str(), p.name.as_str(), p.maker.as_str(), p.seen, p.spare), ("cursor_work", "Work", "Cursor", DAY + 10, 2));
        assert_eq!(p.windows[1], win(66.6, 2 * DAY + 3600, 44640 * 60));
        assert_eq!(p.main(Number::Fullest, 0).unwrap().used, 66.6, "one model being used up is not the whole plan");
        assert_eq!(t3(r#"{"driver":"claudeAgent","instanceId":"claudeAgent","usageLimits":{"windows":[{"label":"Weekly","usedPercent":3}]}}"#).unwrap().id, "claude");
        for bad in ["", "[]", "{}", r#"{"driver":"x","usageLimits":{"windows":[],"unavailable":{}}}"#, &T3.replace("true", "false")] {
            assert_eq!(t3(bad), None, "{bad}");
        }
    }
    #[test]
    fn reads_what_people_write() {
        let p = own(r#"[{"name":"Budget","windows":[{"label":"Tokens","used":5,"of":20,"resets_at":"1970-01-02","minutes":60}]},{"name":"empty","windows":[]},7]"#, "f", 9);
        assert_eq!((p.len(), p[0].id.as_str(), p[0].windows[0].used, p[0].windows[0].resets_at, p[0].seen), (1, "f#Budget", 25.0, DAY, 9));
        assert_eq!(own(r#"{"accounts":[{"name":"A","windows":[{"used":300}]}]}"#, "f", 0)[0].windows[0].used, 100.0);
        assert_eq!(own(T3, "f", 0)[0].id, "cursor_work");
        assert!(own("{", "f", 0).is_empty() && own("{}", "f", 0).is_empty());
    }
    #[test]
    fn knows_moments() {
        let m = |s: &str| moment(&Value::String(s.into()));
        assert_eq!(m("1970-01-01T02:00:00+02:00"), Some(0));
        assert_eq!(m("1970-01-01T00:00:05.250Z"), Some(5));
        assert_eq!(moment(&serde_json::json!(1_700_000_000_000i64)), Some(1_700_000_000));
        assert_eq!((m("soon"), m("1970-01-01T"), m("ąęśćżźółnń")), (None, None, None));
    }
    #[test]
    fn status_cache_never_copies_unrelated_fields_or_nested_metadata() {
        let raw = r#"{"cwd":"private","session_id":"private","model":{"display_name":"private"},
          "rate_limits":{"unknown":"private","five_hour":{"used_percentage":"41.5","resets_at":123,"metadata":"private"},
          "seven_day":{"used_percentage":20,"resets_at":456,"details":{"path":"private"}}}}"#;
        let plan = claude(raw, 33).unwrap();
        let cache = claude_cache(&plan);
        assert_eq!(
            cache,
            serde_json::json!({"rate_limits":{
                "five_hour":{"used_percentage":41.5,"resets_at":123},
                "seven_day":{"used_percentage":20.0,"resets_at":456}
            }})
        );
        assert_eq!(claude(&cache.to_string(), 33).unwrap(), plan);
        let weekly = claude(r#"{"rate_limits":{"seven_day":{"used_percentage":1,"resets_at":2}}}"#, 7).unwrap();
        assert_eq!(claude_plan(&claude_cache(&weekly), 7), Some(weekly));
    }

    #[test]
    fn malformed_windows_do_not_hide_good_siblings_or_emit_nonfinite_percentages() {
        let text = r#"{"rate_limits":{"primary":{"used_percent":"NaN","resets_at":4},"secondary":{"used_percent":151,"resets_in_seconds":12}}}"#;
        assert_eq!(codex(text, i64::MAX).unwrap().windows, [win(100.0, i64::MAX, 7 * DAY)]);
        assert!(claude(r#"{"rate_limits":{"five_hour":{"used_percentage":"inf","resets_at":123}}}"#, 1).is_none());
        let custom = own(r#"{"name":"Te\u202est\n","windows":[{"used":"NaN"},{"used":12,"of":0},{"used":4,"of":"inf"},{"used":3,"of":5}]}"#, "s", 1);
        assert_eq!(custom[0].name, "Test");
        assert_eq!(custom[0].windows, [win(60.0, 0, 0)]);
    }

    #[test]
    fn status_line_model_is_bounded_and_cannot_emit_terminal_controls() {
        let model = |name| claude_model(&serde_json::json!({"model": {"display_name": name}}));
        assert_eq!(model("\x1b[31mTest\r\n\u{202e}"), "[31mTest");
        assert_eq!(model(" \t\n"), "Claude");
        assert_eq!(model(&"я".repeat(300)), "я".repeat(256));
    }

    #[test]
    fn large_usage_sources_bound_accounts_windows_and_display_labels() {
        let window = serde_json::json!({"label":"Ł".repeat(300),"used":12});
        let plan = serde_json::json!({"name":"A","windows":vec![window; MAX_WINDOWS+10]});
        let plans = own(&plan.to_string(), "source", 0);
        assert_eq!(plans[0].windows.len(), MAX_WINDOWS);
        assert_eq!(plans[0].windows[0].label.chars().count(), 256);
        let many = serde_json::json!(vec![serde_json::json!({"name":"B","windows":[{"used":1}]}); MAX_ACCOUNTS + 1]);
        assert_eq!(own(&many.to_string(), "s", 0).len(), MAX_ACCOUNTS);
    }

    #[test]
    fn selection_uses_active_windows_and_handles_extreme_timestamps() {
        let p = Plan { windows: vec![win(98.0, 123, 3600), win(40.0, 456, 7 * DAY)], ..Default::default() };
        assert_eq!(p.main(Number::Fullest, 124).unwrap().used, 40.0);
        assert_eq!(p.main(Number::Session, 124).unwrap().used, 0.0);
        let invalid = win(90.0, i64::MIN, i64::MAX);
        assert_eq!(invalid.runs_out(i64::MAX), None);
        assert_eq!(invalid.gone(i64::MAX), None);
    }

    #[test]
    fn the_newest_reading_counts() {
        let p = |id: &str, seen| Plan { id: id.into(), seen, ..Default::default() };
        let m = merge(vec![p("a", 1), p("b", 5), p("a", 3), p("b", 2)]);
        assert_eq!(m.iter().map(|p| (p.id.as_str(), p.seen)).collect::<Vec<_>>(), [("a", 3), ("b", 5)]);
    }
    #[test]
    fn one_account_of_each_service_is_on_the_bar() {
        let p = |id: &str, maker: &str| Plan { id: id.into(), maker: maker.into(), ..Default::default() };
        let all = [p("a", "A"), p("a2", "A"), p("b", "B"), p("c", "C"), p("d", "D")];
        let mut cfg = Ai::default();
        assert_eq!(seats(&cfg, &all), [Seat::Bar, Seat::Panel, Seat::Bar, Seat::Bar, Seat::Panel]);
        cfg.accounts = [("a".to_string(), Seat::Hidden), ("a2".to_string(), Seat::Bar)].into();
        assert_eq!(seats(&cfg, &all)[..2], [Seat::Hidden, Seat::Bar]);
    }
    #[test]
    fn predicts() {
        let w = win(80.0, 18000, 18000);
        assert!(w.runs_out(9000).is_some_and(|s| (s - 2250).abs() < 3));
        assert_eq!((w.current(18000).used, win(80.0, 0, 0).current(5).used), (0.0, 80.0));
        assert_eq!((w.gone(9000), w.gone(-1), w.gone(18000)), (Some(0.5), None, None));
        assert_eq!((win(30.0, 7 * DAY, 7 * DAY).runs_out(5 * DAY), win(9.0, 18000, 18000).runs_out(10), win(50.0, 0, 0).runs_out(5)), (None, None, None));
    }
    #[test]
    fn says_it_once() {
        assert_eq!([turn(89.0, 91.0), turn(91.0, 95.0), turn(95.0, 89.0), turn(95.0, 0.0), turn(0.0, 10.0)], [Some(Turn::NearlyOut), None, None, Some(Turn::Fresh), None]);
    }
}

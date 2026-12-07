//! What the suite measured, the budgets it holds the browser to, and the plain tables.
use crate::cpu::{Usage, DECODE_THREAD, WEB_ROLES};
use kanto_live::stats::Stats;
use serde_json::{json, Value};
use std::fmt::Write as _;

/// Key, click and hover: input sent to the picture showing it, in this viewer.
pub const POINTER_P50: f64 = 30.0;
pub const POINTER_P95: f64 = 50.0;
/// Wheel and touchpad: input sent to the first picture that moved.
pub const SCROLL_P50: f64 = 50.0;
pub const SCROLL_P95: f64 = 80.0;
/// Under load, the last second's p95 may not be more than this above the first second's.
pub const GROWTH: f64 = 10.0;
/// After the last scroll or move, pictures stop changing within this.
pub const STOP_LAG: f64 = 100.0;
/// Sound and picture of the sync video stay within this of each other.
pub const AV_OFFSET: f64 = 80.0;

pub const STAGES: [&str; 13] = [
    "to app",
    "to daemon",
    "daemon queue",
    "input helper",
    "to engine",
    "engine to paint",
    "paint to capture",
    "encode",
    "relay",
    "to viewer",
    "decode",
    "app draw",
    "engine total",
];

/// Where one input's time went, in milliseconds; a stage nothing stamped is unknown.
/// Timing the app, "to app" runs from its display to the input leaving it, "to viewer" and
/// "decode" are the app's own, and "app draw" from its decode to its paint.
pub type Stages = [Option<f64>; 13];

const ENCODE: usize = 7;
const DECODE: usize = 10;
const APP_DRAW: usize = 11;

/// The clients a run can time.
pub const CLIENTS: [&str; 4] = ["app", "web", "phone-bridge", "viewer"];

/// The client a report times, in words.
pub fn client_text(client: &str) -> &'static str {
    match client {
        "app" => "the desktop app",
        "web" => "the web viewer in Chromium",
        "phone-bridge" => {
            "the phone's live pipeline (kanto-live, BGRA pictures) run on this machine"
        }
        _ => "this tool's viewer, made of the apps' own live client code",
    }
}

/// A video encoder or decoder, as a report names it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Codec {
    pub name: String,
    /// On the video hardware; None when the side that ran it could not tell.
    pub hardware: Option<bool>,
    pub detail: String,
}

impl Codec {
    pub fn text(&self) -> String {
        let path = match self.hardware {
            Some(true) => "hardware",
            Some(false) => "software",
            None => "hardware unknown",
        };
        if self.detail.is_empty() {
            format!("{} ({path})", self.name)
        } else {
            format!("{} ({path}; {})", self.name, self.detail)
        }
    }

    fn json(&self) -> Value {
        json!({ "name": self.name, "hardware": self.hardware, "detail": self.detail })
    }
}

fn codec_text(codec: Option<&Codec>, missing: &str) -> String {
    codec.map_or_else(|| missing.to_owned(), Codec::text)
}

/// The CPU columns of a load, % of one core.
pub const CPU_COLUMNS: [&str; 7] = [
    "client", "decode", "main", "engine", "content", "daemon", "input",
];

/// The client, its decoding thread and its main thread, the engine's parent and content
/// processes, the daemon and its input helper. The web viewer decodes in Chromium's own
/// processes, which the JSON names one by one.
pub fn cpu_columns(client: &str, usage: &Usage) -> [Option<f64>; 7] {
    let (total, decode, main) = match client {
        "app" => (
            usage.percent(&["app"]),
            usage.thread("app", DECODE_THREAD),
            usage.main("app"),
        ),
        "web" => (usage.percent(&WEB_ROLES), None, None),
        _ => (
            usage.percent(&["this tool"]),
            usage.thread("this tool", DECODE_THREAD),
            None,
        ),
    };
    [
        total,
        decode,
        main,
        usage.percent(&["engine parent"]),
        usage.percent(&["engine content"]),
        usage.percent(&["daemon"]),
        usage.percent(&["input helper"]),
    ]
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Budget {
    /// Key, click, hover.
    Pointer,
    /// Wheel and touchpad to the first moved picture.
    Scroll,
    /// Reported only.
    None,
}

impl Budget {
    fn text(self) -> &'static str {
        match self {
            Budget::Pointer => "p50<=30 p95<=50",
            Budget::Scroll => "p50<=50 p95<=80",
            Budget::None => "",
        }
    }
}

pub struct Latency {
    pub name: String,
    pub budget: Budget,
    pub samples: Vec<f64>,
    pub sent: usize,
    pub stages: Vec<Stages>,
    pub note: String,
}

pub struct Load {
    pub name: String,
    /// Held to over every answer, when the load is one a person meets typing or clicking.
    pub budget: Budget,
    pub sent: usize,
    pub missed: usize,
    pub dropped: u64,
    pub all: Vec<f64>,
    pub first: Vec<f64>,
    pub last: Vec<f64>,
    /// After the last input, how long pictures kept changing; None when not measured.
    pub stop_lag: Option<f64>,
    pub stages: Vec<Stages>,
    pub note: String,
    /// What the processes used while the input went.
    pub cpu: Option<Usage>,
    /// Pictures a person saw a second while the input went: drawn by the client, or
    /// decoded by this tool when the client says nothing.
    pub pictures_per_second: Option<f64>,
    /// Pictures the stream carried a second meanwhile.
    pub stream_per_second: Option<f64>,
}

pub struct Check {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Default)]
pub struct Report {
    pub label: String,
    /// One of CLIENTS.
    pub client: String,
    /// Timed through the client's display, from there to its drawn picture: the
    /// desktop app or the web viewer.
    pub app: bool,
    /// The decoder that showed the pictures, as the client said; earlier ones it fell
    /// back from before it.
    pub decoder: Option<Codec>,
    pub earlier_decoders: Vec<Codec>,
    /// The decoder this tool read the same pictures with.
    pub tool_decoder: Option<Codec>,
    /// The engine's encoder, as the stream's configuration said.
    pub encoder: Option<Codec>,
    /// This tool's live pipeline over the whole run.
    pub stream: Option<Stats>,
    pub latencies: Vec<Latency>,
    pub loads: Vec<Load>,
    pub checks: Vec<Check>,
    pub notes: Vec<String>,
}

pub fn percentile(values: &[f64], q: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = ((q * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    Some(sorted[rank - 1])
}

fn ms(value: Option<f64>) -> String {
    value.map_or("-".into(), |value| format!("{value:.1}"))
}

fn rate(value: Option<f64>) -> String {
    value.map_or("-".into(), |value| format!("{value:.0}"))
}

fn stage_percentile(stages: &[Stages], index: usize, q: f64) -> Option<f64> {
    let values: Vec<f64> = stages.iter().filter_map(|stage| stage[index]).collect();
    percentile(&values, q)
}

fn median_stages(stages: &[Stages]) -> Vec<Option<f64>> {
    (0..STAGES.len())
        .map(|index| stage_percentile(stages, index, 0.5))
        .collect()
}

fn p95_stages(stages: &[Stages]) -> Vec<Option<f64>> {
    (0..STAGES.len())
        .map(|index| stage_percentile(stages, index, 0.95))
        .collect()
}

/// "p50/p95" of one stage.
fn stage_pair(stages: &[Stages], index: usize) -> String {
    format!(
        "{}/{}",
        ms(stage_percentile(stages, index, 0.5)),
        ms(stage_percentile(stages, index, 0.95))
    )
}

fn stats_json(stats: &Stats) -> Value {
    json!({
        "decoder": stats.decoder.map(|kind| kind.to_string()),
        "received": stats.received,
        "decoded": stats.decoded,
        "shown": stats.shown,
        "skipped": stats.skipped,
        "key_requests": stats.key_requests,
        "fallbacks": stats.fallbacks,
    })
}

impl Latency {
    /// Why this check fails its budget, if it does.
    pub fn failure(&self) -> Option<String> {
        let (p50, p95) = match self.budget {
            Budget::Pointer => (POINTER_P50, POINTER_P95),
            Budget::Scroll => (SCROLL_P50, SCROLL_P95),
            Budget::None => return None,
        };
        if self.samples.is_empty() {
            return Some(format!("{}: no input was ever shown", self.name));
        }
        let missed = self.sent - self.samples.len();
        let got50 = percentile(&self.samples, 0.5).unwrap_or(f64::MAX);
        let got95 = percentile(&self.samples, 0.95).unwrap_or(f64::MAX);
        let mut problems = Vec::new();
        if got50 > p50 {
            problems.push(format!("p50 {got50:.1} ms > {p50} ms"));
        }
        if got95 > p95 {
            problems.push(format!("p95 {got95:.1} ms > {p95} ms"));
        }
        if missed > 0 {
            problems.push(format!("{missed} of {} never shown", self.sent));
        }
        (!problems.is_empty()).then(|| format!("{}: {}", self.name, problems.join(", ")))
    }

    fn budget_text(&self) -> &'static str {
        self.budget.text()
    }
}

impl Load {
    pub fn growth(&self) -> Option<f64> {
        Some(percentile(&self.last, 0.95)? - percentile(&self.first, 0.95)?)
    }

    pub fn failure(&self) -> Option<String> {
        let mut problems = Vec::new();
        let limits = match self.budget {
            Budget::Pointer => Some((POINTER_P50, POINTER_P95)),
            Budget::Scroll => Some((SCROLL_P50, SCROLL_P95)),
            Budget::None => None,
        };
        if let Some((p50, p95)) = limits {
            let got50 = percentile(&self.all, 0.5).unwrap_or(f64::MAX);
            let got95 = percentile(&self.all, 0.95).unwrap_or(f64::MAX);
            if got50 > p50 {
                problems.push(format!("p50 {got50:.1} ms > {p50} ms"));
            }
            if got95 > p95 {
                problems.push(format!("p95 {got95:.1} ms > {p95} ms"));
            }
        }
        match self.growth() {
            Some(growth) if growth > GROWTH => {
                problems.push(format!("p95 grew {growth:.1} ms (first to last second)"))
            }
            Some(_) => {}
            None => problems.push("no answers in the first or last second".into()),
        }
        if let Some(lag) = self.stop_lag.filter(|lag| *lag > STOP_LAG) {
            problems.push(format!("stop lag {lag:.0} ms > {STOP_LAG} ms"));
        }
        if self.missed > 0 {
            problems.push(format!("{} of {} never shown", self.missed, self.sent));
        }
        if self.dropped > 0 {
            problems.push(format!("{} could not be sent", self.dropped));
        }
        (!problems.is_empty()).then(|| format!("{}: {}", self.name, problems.join(", ")))
    }
}

impl Report {
    pub fn failures(&self) -> Vec<String> {
        let mut failures: Vec<String> =
            self.latencies.iter().filter_map(Latency::failure).collect();
        failures.extend(self.loads.iter().filter_map(Load::failure));
        failures.extend(
            self.checks
                .iter()
                .filter(|check| !check.passed)
                .map(|check| format!("{}: {}", check.name, check.detail)),
        );
        failures
    }

    pub fn check(&mut self, name: impl Into<String>, passed: bool, detail: impl Into<String>) {
        self.checks.push(Check {
            name: name.into(),
            passed,
            detail: detail.into(),
        });
    }

    pub fn json(&self) -> Value {
        let named = |values: Vec<Option<f64>>| -> Value {
            STAGES
                .iter()
                .zip(values)
                .map(|(name, value)| (name.to_string(), json!(value)))
                .collect::<serde_json::Map<_, _>>()
                .into()
        };
        let stages = |stages: &[Stages]| named(median_stages(stages));
        let p95 = |stages: &[Stages]| named(p95_stages(stages));
        json!({
            "label": self.label,
            "client": self.client,
            "through_app": self.app,
            "decoder": self.decoder.as_ref().map(Codec::json),
            "earlier_decoders": self.earlier_decoders.iter().map(Codec::json).collect::<Vec<_>>(),
            "tool_decoder": self.tool_decoder.as_ref().map(Codec::json),
            "encoder": self.encoder.as_ref().map(Codec::json),
            "stream": self.stream.as_ref().map(stats_json),
            "latencies": self.latencies.iter().map(|l| json!({
                "name": l.name,
                "sent": l.sent,
                "shown": l.samples.len(),
                "p50_ms": percentile(&l.samples, 0.5),
                "p95_ms": percentile(&l.samples, 0.95),
                "samples_ms": l.samples,
                "stage_medians_ms": stages(&l.stages),
                "stage_p95_ms": p95(&l.stages),
                "note": l.note,
                "failure": l.failure(),
            })).collect::<Vec<_>>(),
            "loads": self.loads.iter().map(|l| json!({
                "name": l.name,
                "sent": l.sent,
                "missed": l.missed,
                "dropped": l.dropped,
                "p50_ms": percentile(&l.all, 0.5),
                "p95_ms": percentile(&l.all, 0.95),
                "first_second": {"p50_ms": percentile(&l.first, 0.5), "p95_ms": percentile(&l.first, 0.95)},
                "last_second": {"p50_ms": percentile(&l.last, 0.5), "p95_ms": percentile(&l.last, 0.95)},
                "growth_ms": l.growth(),
                "budget": l.budget.text(),
                "stop_lag_ms": l.stop_lag,
                "stage_medians_ms": stages(&l.stages),
                "stage_p95_ms": p95(&l.stages),
                "pictures_per_second": l.pictures_per_second,
                "stream_pictures_per_second": l.stream_per_second,
                "cpu": l.cpu.as_ref().map(Usage::json),
                "note": l.note,
                "failure": l.failure(),
            })).collect::<Vec<_>>(),
            "checks": self.checks.iter().map(|c| json!({"name": c.name, "passed": c.passed, "detail": c.detail})).collect::<Vec<_>>(),
            "notes": self.notes,
            "failures": self.failures(),
        })
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "Kanto browser latency: {}", self.label);
        let _ = writeln!(out, "Client: {}.", client_text(&self.client));
        let mut decoder = codec_text(self.decoder.as_ref(), "the client did not say");
        if !self.earlier_decoders.is_empty() {
            let earlier: Vec<String> = self.earlier_decoders.iter().map(Codec::text).collect();
            decoder = format!("{decoder}, after {}", earlier.join(", then "));
        }
        let _ = writeln!(out, "Decoder: {decoder}.");
        if self.app {
            let _ = writeln!(
                out,
                "This tool read the same pictures with {}.",
                codec_text(self.tool_decoder.as_ref(), "no decoder")
            );
        }
        let _ = writeln!(
            out,
            "Engine encoder: {}.",
            codec_text(self.encoder.as_ref(), "the engine did not say")
        );
        let _ = writeln!(
            out,
            "{}\n",
            if self.app {
                "Times are from when the input reached the client's display to when the client drew the picture showing it, in ms."
            } else {
                "Times are from when this viewer sent the input to when it decoded the picture showing it, in ms."
            }
        );
        let _ = writeln!(
            out,
            "{:<44} {:>5} {:>7} {:>7}  {:<16} {}",
            "Single inputs", "shown", "p50", "p95", "budget", "result"
        );
        for l in &self.latencies {
            let result = match (l.budget, l.failure()) {
                (Budget::None, _) => "",
                (_, Some(_)) => "FAIL",
                (_, None) => "pass",
            };
            let _ = writeln!(
                out,
                "{:<44} {:>2}/{:<2} {:>7} {:>7}  {:<16} {}",
                l.name,
                l.samples.len(),
                l.sent,
                ms(percentile(&l.samples, 0.5)),
                ms(percentile(&l.samples, 0.95)),
                l.budget_text(),
                result
            );
        }
        let _ = writeln!(
            out,
            "\n{:<46} {:>6} {:>13} {:>13} {:>13} {:>7} {:>9}  {}",
            "Under load, no waits",
            "sent",
            "all p50/95",
            "1st s p50/95",
            "last s p50/95",
            "growth",
            "stop lag",
            "result"
        );
        for l in &self.loads {
            let pair = |values: &[f64]| {
                format!(
                    "{}/{}",
                    ms(percentile(values, 0.5)),
                    ms(percentile(values, 0.95))
                )
            };
            let _ = writeln!(
                out,
                "{:<46} {:>6} {:>13} {:>13} {:>13} {:>7} {:>9}  {}",
                l.name,
                l.sent,
                pair(&l.all),
                pair(&l.first),
                pair(&l.last),
                ms(l.growth()),
                l.stop_lag.map_or("-".into(), |lag| format!("{lag:.0}")),
                if l.failure().is_some() {
                    "FAIL"
                } else {
                    "pass"
                }
            );
        }
        self.cpu_text(&mut out);
        let _ = writeln!(out, "\nEncode and decode per input (p50/p95, ms)");
        let _ = writeln!(
            out,
            "{:<46} {:>13} {:>13} {:>13}",
            "", "encode", "decode", "app draw"
        );
        let rows = self
            .latencies
            .iter()
            .map(|l| (&l.name, &l.stages))
            .chain(self.loads.iter().map(|l| (&l.name, &l.stages)));
        for (name, stages) in rows {
            if stages.is_empty() {
                continue;
            }
            let _ = writeln!(
                out,
                "{:<46} {:>13} {:>13} {:>13}",
                truncate(name, 46),
                stage_pair(stages, ENCODE),
                stage_pair(stages, DECODE),
                stage_pair(stages, APP_DRAW)
            );
        }
        let _ = writeln!(out, "\nWhere the time goes (medians, ms)");
        let _ = write!(out, "{:<46}", "");
        for name in STAGES {
            let _ = write!(out, " {:>9}", short(name));
        }
        let _ = writeln!(out);
        let rows = self
            .latencies
            .iter()
            .map(|l| (&l.name, &l.stages))
            .chain(self.loads.iter().map(|l| (&l.name, &l.stages)));
        for (name, stages) in rows {
            if stages.is_empty() {
                continue;
            }
            let _ = write!(out, "{:<46}", truncate(name, 46));
            for value in median_stages(stages) {
                let _ = write!(out, " {:>9}", ms(value));
            }
            let _ = writeln!(out);
        }
        let _ = writeln!(out, "\nChecks");
        for c in &self.checks {
            let _ = writeln!(
                out,
                "{} {}: {}",
                if c.passed { "pass" } else { "FAIL" },
                c.name,
                c.detail
            );
        }
        for l in self.latencies.iter().filter(|l| !l.note.is_empty()) {
            let _ = writeln!(out, "note {}: {}", l.name, l.note);
        }
        for l in self.loads.iter().filter(|l| !l.note.is_empty()) {
            let _ = writeln!(out, "note {}: {}", l.name, l.note);
        }
        for note in &self.notes {
            let _ = writeln!(out, "note: {note}");
        }
        let failures = self.failures();
        if failures.is_empty() {
            let _ = writeln!(out, "\nAll budgets met.");
        } else {
            let _ = writeln!(out, "\nFailed ({}):", failures.len());
            for failure in failures {
                let _ = writeln!(out, "- {failure}");
            }
        }
        out
    }
}

impl Report {
    /// Pictures a second and CPU for every load that measured them, then where each
    /// load's CPU went thread by thread.
    fn cpu_text(&self, out: &mut String) {
        let measured: Vec<&Load> = self
            .loads
            .iter()
            .filter(|l| l.cpu.is_some() || l.pictures_per_second.is_some())
            .collect();
        if measured.is_empty() {
            return;
        }
        let _ = writeln!(
            out,
            "\nWhile the input went: pictures a second and CPU (% of one core)"
        );
        let _ = write!(out, "{:<46} {:>7} {:>8}", "", "shown/s", "stream/s");
        for column in CPU_COLUMNS {
            let _ = write!(out, " {column:>7}");
        }
        let _ = writeln!(out);
        for l in &measured {
            let _ = write!(
                out,
                "{:<46} {:>7} {:>8}",
                truncate(&l.name, 46),
                rate(l.pictures_per_second),
                rate(l.stream_per_second)
            );
            let columns = l
                .cpu
                .as_ref()
                .map_or([None; 7], |usage| cpu_columns(&self.client, usage));
            for value in columns {
                let _ = write!(out, " {:>7}", rate(value));
            }
            let _ = writeln!(out);
        }
        for l in &measured {
            let Some(usage) = &l.cpu else {
                continue;
            };
            let roles: Vec<String> = usage
                .roles
                .iter()
                .filter(|used| used.percent >= 1.0)
                .map(|used| {
                    let threads: Vec<String> = used
                        .threads
                        .iter()
                        .filter(|(_, percent)| *percent >= 1.0)
                        .take(3)
                        .map(|(name, percent)| format!("{name} {percent:.0}"))
                        .collect();
                    if threads.is_empty() {
                        format!("{} {:.0}", used.role, used.percent)
                    } else {
                        format!("{} {:.0} ({})", used.role, used.percent, threads.join(", "))
                    }
                })
                .collect();
            let _ = writeln!(out, "cpu {}: {}", l.name, roles.join("; "));
        }
    }
}

fn short(stage: &str) -> &str {
    match stage {
        "to app" => "to app",
        "to daemon" => "to daemon",
        "daemon queue" => "queue",
        "input helper" => "helper",
        "to engine" => "to engine",
        "engine to paint" => "paint",
        "paint to capture" => "capture",
        "encode" => "encode",
        "relay" => "relay",
        "to viewer" => "to viewer",
        "decode" => "decode",
        "app draw" => "app draw",
        _ => "engine",
    }
}

fn truncate(text: &str, width: usize) -> String {
    text.chars().take(width).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_use_the_nearest_rank() {
        let values: Vec<f64> = (1..=20).map(f64::from).collect();
        assert_eq!(percentile(&values, 0.5), Some(10.0));
        assert_eq!(percentile(&values, 0.95), Some(19.0));
        assert_eq!(percentile(&[], 0.5), None);
    }

    #[test]
    fn budgets_fail_slow_missing_and_growing_inputs() {
        let quick = Latency {
            name: "key".into(),
            budget: Budget::Pointer,
            samples: vec![20.0; 20],
            sent: 20,
            stages: vec![],
            note: String::new(),
        };
        assert!(quick.failure().is_none());
        let missing = Latency { sent: 21, ..quick };
        assert!(missing.failure().unwrap().contains("never shown"));
        let load = Load {
            name: "moves".into(),
            budget: Budget::None,
            sent: 10,
            missed: 0,
            dropped: 0,
            all: vec![],
            first: vec![20.0; 10],
            last: vec![35.0; 10],
            stop_lag: Some(60.0),
            stages: vec![],
            note: String::new(),
            cpu: None,
            pictures_per_second: None,
            stream_per_second: None,
        };
        assert!(load.failure().unwrap().contains("grew 15.0"));
        let steady = Load {
            last: vec![25.0; 10],
            stop_lag: Some(140.0),
            ..load
        };
        assert!(steady.failure().unwrap().starts_with("moves: stop lag 140"));
        let mashed = Load {
            name: "mash".into(),
            budget: Budget::Pointer,
            all: vec![45.0; 20],
            stop_lag: None,
            ..steady
        };
        assert!(mashed.failure().unwrap().contains("p50 45.0 ms > 30 ms"));
    }

    #[test]
    fn codecs_say_whether_they_ran_on_the_hardware() {
        let vaapi = Codec {
            name: "vaapi".into(),
            hardware: Some(true),
            detail: String::new(),
        };
        assert_eq!(vaapi.text(), "vaapi (hardware)");
        let fallback = Codec {
            name: "openh264".into(),
            hardware: Some(false),
            ..vaapi.clone()
        };
        assert_eq!(fallback.text(), "openh264 (software)");
        let web = Codec {
            name: "webcodecs".into(),
            hardware: None,
            detail: "hardware likely".into(),
        };
        assert_eq!(web.text(), "webcodecs (hardware unknown; hardware likely)");
    }

    #[test]
    fn cpu_columns_follow_the_client() {
        use crate::cpu::RoleUse;
        let role = |role: &str, percent: f64, main: f64, threads: &[(&str, f64)]| RoleUse {
            role: role.into(),
            processes: 1,
            percent,
            main,
            threads: threads
                .iter()
                .map(|(name, p)| (name.to_string(), *p))
                .collect(),
        };
        let usage = Usage {
            seconds: 5.0,
            roles: vec![
                role("app", 60.0, 20.0, &[(DECODE_THREAD, 30.0), ("main", 20.0)]),
                role("engine parent", 55.0, 10.0, &[]),
                role("engine content", 39.0, 30.0, &[]),
                role("daemon", 3.0, 1.0, &[]),
                role("web renderer", 25.0, 5.0, &[]),
                role("web gpu", 10.0, 5.0, &[]),
                role("this tool", 15.0, 1.0, &[(DECODE_THREAD, 12.0)]),
            ],
        };
        assert_eq!(
            cpu_columns("app", &usage),
            [
                Some(60.0),
                Some(30.0),
                Some(20.0),
                Some(55.0),
                Some(39.0),
                Some(3.0),
                None
            ]
        );
        assert_eq!(cpu_columns("web", &usage)[..3], [Some(35.0), None, None]);
        assert_eq!(
            cpu_columns("phone-bridge", &usage)[..3],
            [Some(15.0), Some(12.0), None]
        );

        let load = Load {
            name: "long page wheel every 50 ms, 5 s (page moved)".into(),
            budget: Budget::None,
            sent: 100,
            missed: 0,
            dropped: 0,
            all: vec![40.0; 100],
            first: vec![40.0; 20],
            last: vec![40.0; 20],
            stop_lag: Some(50.0),
            stages: vec![],
            note: String::new(),
            cpu: Some(usage),
            pictures_per_second: Some(58.4),
            stream_per_second: Some(59.0),
        };
        let report = Report {
            label: "test".into(),
            client: "app".into(),
            app: true,
            encoder: Some(Codec {
                name: "h264_vaapi".into(),
                hardware: Some(true),
                detail: String::new(),
            }),
            loads: vec![load],
            ..Report::default()
        };
        let text = report.text();
        assert!(text.contains("Client: the desktop app."));
        assert!(text.contains("Decoder: the client did not say."));
        assert!(text.contains("Engine encoder: h264_vaapi (hardware)."));
        assert!(text.contains(
            "cpu long page wheel every 50 ms, 5 s (page moved): app 60 (browser-video 30, main 20)"
        ));
        let json = report.json();
        assert_eq!(json["client"], "app");
        assert_eq!(json["encoder"]["hardware"], true);
        assert_eq!(json["loads"][0]["pictures_per_second"], 58.4);
        assert_eq!(json["loads"][0]["cpu"]["roles"][0]["role"], "app");
    }
}

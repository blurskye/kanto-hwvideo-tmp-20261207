//! Usage figures and labels shared by web, mobile and desktop.

use kanto_contracts::{
    conversations::sessions::ChatContextUsage,
    inspection::RequestMetrics,
    providers::usage::reporting::{CostTotal, Measurement, Statistics},
};

/// The ranges, in days, in the order the page lists them.
pub const RANGE_DAYS: [u32; 3] = [1, 7, 30];

/// The name of a range.
pub fn range_label(days: u32) -> &'static str {
    match days {
        1 => "Last 24 hours",
        7 => "Last 7 days",
        _ => "Last 30 days",
    }
}

/// Usage over one day is counted by the hour; longer ranges are counted by the day.
pub fn is_hourly(days: u32) -> bool {
    days <= 1
}

/// A provider-reported count, with how many attempts reported it.
pub fn measured(m: &Measurement) -> String {
    match m.value {
        Some(v) => format!("{v} (reported {}/{})", m.reported, m.attempts),
        None => format!("Unknown (reported {}/{})", m.reported, m.attempts),
    }
}

/// A money amount at the report's millionth precision, without trailing zeros.
pub fn money_amount(millionths: u64) -> String {
    let whole = millionths / 1_000_000;
    let fraction = millionths % 1_000_000;
    if fraction == 0 {
        whole.to_string()
    } else {
        let fraction = format!("{fraction:06}");
        format!("{whole}.{}", fraction.trim_end_matches('0'))
    }
}

/// One cost total, with its basis and how many attempts reported it.
pub fn money(c: &CostTotal) -> String {
    let whole = c.millionths / 1_000_000;
    let fraction = c.millionths % 1_000_000;
    format!(
        "{} {whole}.{fraction:06} · {:?} · reported {}/{}",
        c.currency, c.basis, c.reported, c.attempts
    )
}

/// How the attempts in a range ended, in the order the page lists them.
pub fn attempt_outcomes(s: &Statistics) -> String {
    format!(
        "{} succeeded / {} failed / {} rejected / {} unknown / {} pending / {} cancelled",
        s.succeeded, s.failed, s.rejected, s.unknown, s.pending, s.cancelled
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ContextUsage {
    pub used: Option<u64>,
    pub window: Option<u64>,
    pub costs: [Option<f64>; 4],
}

/// Which window to use when both the last run and the catalog report one.
pub enum ContextWindow {
    CatalogFirst(Option<u64>),
    RecordedFirst(Option<u64>),
}

/// Keep only measurements for the current chat and direct model.
pub fn context_usage(
    usage: Option<&ChatContextUsage>,
    chat_id: i64,
    provider: &str,
    model: &str,
    window: ContextWindow,
) -> ContextUsage {
    let usage =
        usage.filter(|u| u.chat_id == chat_id && u.provider_id == provider && u.model_id == model);
    let recorded = usage.and_then(|u| u.context_window).filter(|w| *w > 0);
    let window = match window {
        ContextWindow::CatalogFirst(catalog) => catalog.filter(|w| *w > 0).or(recorded),
        ContextWindow::RecordedFirst(catalog) => recorded.or(catalog.filter(|w| *w > 0)),
    };
    ContextUsage {
        used: usage.and_then(|u| u.input_tokens.checked_add(u.output_tokens)),
        window,
        costs: usage
            .map(|u| {
                [
                    u.input_cost,
                    u.cache_read_cost,
                    u.cache_write_cost,
                    u.output_cost,
                ]
            })
            .unwrap_or([None; 4])
            .map(|cost| cost.filter(|value| value.is_finite() && *value >= 0.0)),
    }
}

impl ContextUsage {
    pub fn total_cost(self) -> Option<f64> {
        self.costs.into_iter().try_fold(0.0, |total, cost| {
            let next = total + cost?;
            next.is_finite().then_some(next)
        })
    }
    pub fn percent(self) -> Option<f64> {
        Some(((self.used? as f64 / self.window? as f64) * 100.0).clamp(0.0, 100.0))
    }
}

/// The last reply in plain words; unknown figures are left out.
pub fn last_reply_label(m: &RequestMetrics) -> String {
    let (ttft, rate, hit) = request_figures(m);
    [
        ttft.map(|s| format!("{s:.2} s to first token")),
        rate.map(|n| format!("{n:.0} tok/s")),
        hit.map(|n| format!("{n:.0}% cached")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

/// Seconds to first output, output tokens per second and cache-hit percent;
/// a figure the provider reported inconsistently stays unknown.
pub fn request_figures(m: &RequestMetrics) -> (Option<f64>, Option<f64>, Option<f64>) {
    let ttft = m
        .ttft_ms
        .filter(|ms| *ms <= m.elapsed_ms)
        .map(|ms| ms as f64 / 1000.0);
    let timing_consistent = m.generation_ms.is_some_and(|generation| {
        generation > 0
            && generation <= m.elapsed_ms
            && m.ttft_ms.is_none_or(|first| {
                first
                    .checked_add(generation)
                    .is_some_and(|sum| sum <= m.elapsed_ms)
            })
    });
    let rate = timing_consistent.then(|| m.tokens_per_second()).flatten();
    let hit = m
        .cache_read_tokens
        .zip(m.input_tokens)
        .filter(|(cached, input)| *input > 0 && cached <= input)
        .map(|(cached, input)| cached as f64 / input as f64 * 100.0);
    (ttft, rate, hit)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> ChatContextUsage {
        ChatContextUsage {
            chat_id: 7,
            provider_id: "provider".into(),
            model_id: "model".into(),
            input_tokens: 20,
            output_tokens: 30,
            context_window: Some(100),
            input_cost: Some(1.0),
            cache_read_cost: Some(2.0),
            cache_write_cost: Some(3.0),
            output_cost: Some(4.0),
        }
    }
    #[test]
    fn absent_or_other_scope_usage_never_becomes_zero_or_stale_cost() {
        let usage = fixture();
        for (chat, provider, model) in [
            (8, "provider", "model"),
            (7, "other", "model"),
            (7, "provider", "other"),
        ] {
            let projected = context_usage(
                Some(&usage),
                chat,
                provider,
                model,
                ContextWindow::RecordedFirst(Some(200)),
            );
            assert_eq!(projected.used, None);
            assert_eq!(projected.window, Some(200));
            assert_eq!(projected.total_cost(), None);
            assert_eq!(projected.percent(), None);
        }
        assert_eq!(
            context_usage(
                None,
                7,
                "provider",
                "model",
                ContextWindow::RecordedFirst(None),
            )
            .costs,
            [None; 4]
        );
        let project = |window| context_usage(Some(&usage), 7, "provider", "model", window);
        let projected = project(ContextWindow::RecordedFirst(Some(200)));
        assert_eq!(projected.percent(), Some(50.0));
        assert_eq!(
            project(ContextWindow::CatalogFirst(Some(200))).percent(),
            Some(25.0)
        );
        assert_eq!(projected.total_cost(), Some(10.0));
    }
    #[test]
    fn invalid_counts_windows_and_costs_stay_unknown() {
        let mut usage = fixture();
        usage.input_tokens = u64::MAX;
        usage.context_window = Some(0);
        usage.output_cost = Some(f64::NAN);
        let projected = context_usage(
            Some(&usage),
            7,
            "provider",
            "model",
            ContextWindow::RecordedFirst(None),
        );
        assert_eq!(projected.used, None);
        assert_eq!(projected.window, None);
        assert_eq!(projected.total_cost(), None);
        usage.output_cost = Some(-1.0);
        assert_eq!(
            context_usage(
                Some(&usage),
                7,
                "provider",
                "model",
                ContextWindow::RecordedFirst(None),
            )
            .total_cost(),
            None
        );
    }
    #[test]
    fn context_count_overflow_and_zero_capacity_stay_unknown() {
        let mut usage = ChatContextUsage {
            chat_id: 1,
            provider_id: "p".into(),
            model_id: "m".into(),
            input_tokens: 30,
            output_tokens: 20,
            context_window: Some(100),
            input_cost: None,
            cache_read_cost: None,
            cache_write_cost: None,
            output_cost: None,
        };
        let project = |usage: &ChatContextUsage, window| {
            context_usage(
                Some(usage),
                1,
                "p",
                "m",
                ContextWindow::RecordedFirst(window),
            )
        };
        let figures = |usage: ContextUsage| (usage.used, usage.window, usage.percent());
        assert_eq!(
            figures(project(&usage, None)),
            (Some(50), Some(100), Some(50.))
        );
        usage.context_window = Some(0);
        assert_eq!(figures(project(&usage, None)), (Some(50), None, None));
        assert_eq!(
            figures(project(&usage, Some(200))),
            (Some(50), Some(200), Some(25.))
        );
        usage.input_tokens = u64::MAX;
        assert_eq!(figures(project(&usage, None)), (None, None, None));
    }
    #[test]
    fn the_last_reply_reads_in_plain_words_and_skips_unknown_figures() {
        let metrics = RequestMetrics {
            ttft_ms: Some(1540),
            elapsed_ms: 2000,
            generation_ms: Some(400),
            input_tokens: Some(200),
            output_tokens: Some(68),
            cache_read_tokens: Some(190),
            ..Default::default()
        };
        assert_eq!(
            last_reply_label(&metrics),
            "1.54 s to first token · 170 tok/s · 95% cached"
        );
        assert_eq!(last_reply_label(&RequestMetrics::default()), "");
        let cached_only = RequestMetrics {
            input_tokens: Some(100),
            cache_read_tokens: Some(40),
            ..Default::default()
        };
        assert_eq!(last_reply_label(&cached_only), "40% cached");
        // Timings that don't add up stay unknown instead of showing a wrong rate.
        let inconsistent = RequestMetrics {
            ttft_ms: Some(3000),
            elapsed_ms: 2000,
            generation_ms: Some(1500),
            output_tokens: Some(10),
            ..Default::default()
        };
        assert_eq!(last_reply_label(&inconsistent), "");
    }
}

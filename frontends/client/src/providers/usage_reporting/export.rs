//! Export exactly the returned report, preserving filters, partial flags, units and coverage.
use crate::connection::ClientError;
use kanto_contracts::providers::usage::reporting::*;
pub fn json(report: &UsageReport) -> Result<String, ClientError> {
    serde_json::to_string_pretty(report).map_err(|_| ClientError::InvalidResponse)
}
fn field(s: &str) -> String {
    let formula = s
        .trim_start()
        .chars()
        .next()
        .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@'));
    format!(
        "\"{}{}\"",
        if formula { "'" } else { "" },
        s.replace('"', "\"\"")
    )
}
pub fn csv(report: &UsageReport) -> String {
    let metadata = serde_json::to_string(&report.query).unwrap_or_else(|_| "invalid_query".into());
    let mut out = format!(
        "report_filters,source,truncated,observed_at\r\n{},{},{},{}\r\n",
        field(&metadata),
        field(&report.source),
        report.truncated,
        report.observed_at
    );
    out.push_str("bucket_unix,utc_offset_minutes,logical_requests,physical_attempts,input,input_coverage,output,output_coverage,cached_input,cached_input_coverage,cache_write,cache_write_coverage,reasoning,reasoning_coverage,total_tokens,total_coverage,succeeded,rejected,failed,cancelled,unknown,pending,failovers,duration_p50_ms,duration_p95_ms,duration_reported,first_token_p50_ms,first_token_p95_ms,first_token_reported,cost_basis,currency,cost_millionths,cost_coverage\r\n");
    for b in &report.buckets {
        let s = &b.statistics;
        let mut metrics = vec![
            s.logical_requests.to_string(),
            s.physical_attempts.to_string(),
        ];
        for m in [
            &s.input,
            &s.output,
            &s.cached_input,
            &s.cache_write,
            &s.reasoning,
            &s.total_tokens,
        ] {
            metrics.push(m.value.map(|v| v.to_string()).unwrap_or_default());
            metrics.push(format!("{}/{}", m.reported, m.attempts));
        }
        metrics.extend([
            s.succeeded.to_string(),
            s.rejected.to_string(),
            s.failed.to_string(),
            s.cancelled.to_string(),
            s.unknown.to_string(),
            s.pending.to_string(),
            s.failovers.to_string(),
            s.duration_p50_ms.map(|v| v.to_string()).unwrap_or_default(),
            s.duration_p95_ms.map(|v| v.to_string()).unwrap_or_default(),
            s.duration_reported.to_string(),
            s.first_token_p50_ms
                .map(|v| v.to_string())
                .unwrap_or_default(),
            s.first_token_p95_ms
                .map(|v| v.to_string())
                .unwrap_or_default(),
            s.first_token_reported.to_string(),
        ]);
        let costs = s
            .costs
            .iter()
            .map(Some)
            .chain(s.costs.is_empty().then_some(None));
        for (index, cost) in costs.enumerate() {
            let mut fields = vec![
                b.starts_at.to_string(),
                report.query.utc_offset_minutes.to_string(),
            ];
            if index == 0 {
                fields.extend(metrics.iter().cloned());
            } else {
                fields.resize(fields.len() + metrics.len(), String::new());
            }
            fields.extend([
                cost.map(|c| format!("{:?}", c.basis)).unwrap_or_default(),
                cost.map(|c| c.currency.clone()).unwrap_or_default(),
                cost.map(|c| c.millionths.to_string()).unwrap_or_default(),
                cost.map(|c| format!("{}/{}", c.reported, c.attempts))
                    .unwrap_or_default(),
            ]);
            out.push_str(
                &fields
                    .iter()
                    .map(|s| field(s))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            out.push_str("\r\n");
        }
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quoted_formula_does_not_execute_and_crlf_is_preserved() {
        assert_eq!(field("  =A1"), "\"'  =A1\"");
        assert_eq!(field("a\"b\r\nλ"), "\"a\"\"b\r\nλ\"");
    }
}

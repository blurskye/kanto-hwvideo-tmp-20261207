//! Numbers and chart scaling for `show` pieces, shared by graphical and terminal clients.
use kanto_contracts::runs::pieces::Series;

/// Short chart labels without rounding small nonzero values to zero.
pub fn number_text(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        return format!("{value:.0}");
    }
    if value != 0.0 && value.abs() < 0.005 {
        return format!("{value:e}");
    }
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Maps chart values onto 0..=1. The range always includes zero, so bars grow from it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChartScale {
    pub low: f64,
    pub high: f64,
}

impl ChartScale {
    pub fn new(series: &[Series]) -> Self {
        let values = series.iter().flat_map(|s| s.values.iter().copied());
        let (low, high) = values.fold((0.0_f64, 0.0_f64), |(l, h), v| (l.min(v), h.max(v)));
        Self { low, high }
    }

    /// Where a bar for `value` starts and ends on 0..=1: it grows from zero, so a
    /// negative value extends to the left of the zero mark.
    pub fn bar_span(&self, value: f64) -> (f64, f64) {
        let zero = self.fraction(0.0);
        let end = self.fraction(value);
        (zero.min(end), zero.max(end))
    }

    pub fn fraction(&self, value: f64) -> f64 {
        if self.high <= self.low {
            return 0.0;
        }
        ((value - self.low) / (self.high - self.low)).clamp(0.0, 1.0)
    }
}

/// Which table columns hold only numbers (and blanks), so they line up on the right.
pub fn numeric_columns(columns: &[String], rows: &[Vec<String>]) -> Vec<bool> {
    (0..columns.len())
        .map(|column| {
            let mut cells = rows
                .iter()
                .filter_map(|row| row.get(column))
                .map(|cell| cell.trim())
                .filter(|cell| !cell.is_empty())
                .peekable();
            cells.peek().is_some() && cells.all(|cell| cell.parse::<f64>().is_ok())
        })
        .collect()
}

/// How full a progress bar is, 0..=1.
pub fn progress_fraction(value: f64, max: f64) -> f64 {
    if max <= 0.0 {
        return 0.0;
    }
    (value / max).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(values: &[f64]) -> Series {
        Series {
            name: "s".into(),
            values: values.to_vec(),
        }
    }

    #[test]
    fn numbers_read_short() {
        assert_eq!(number_text(3.0), "3");
        assert_eq!(number_text(2.5), "2.5");
        assert_eq!(number_text(1.0 / 3.0), "0.33");
        assert_eq!(number_text(-4.10), "-4.1");
        assert_eq!(number_text(1234567.0), "1234567");
    }

    #[test]
    fn scale_includes_zero_and_clamps() {
        let scale = ChartScale::new(&[series(&[10.0, 40.0]), series(&[20.0])]);
        assert_eq!((scale.low, scale.high), (0.0, 40.0));
        assert_eq!(scale.fraction(10.0), 0.25);
        let negative = ChartScale::new(&[series(&[-10.0, 30.0])]);
        assert_eq!(negative.fraction(-10.0), 0.0);
        assert_eq!(negative.fraction(30.0), 1.0);
        assert_eq!(ChartScale::new(&[series(&[0.0, 0.0])]).fraction(0.0), 0.0);
    }

    #[test]
    fn bars_grow_from_zero_in_both_directions() {
        let scale = ChartScale::new(&[series(&[-10.0, 0.0, 10.0])]);
        assert_eq!(scale.bar_span(-10.0), (0.0, 0.5));
        assert_eq!(scale.bar_span(0.0), (0.5, 0.5));
        assert_eq!(scale.bar_span(10.0), (0.5, 1.0));
        assert_eq!(ChartScale::new(&[series(&[3.0])]).bar_span(3.0), (0.0, 1.0));
    }

    #[test]
    fn numbers_only_columns_are_right_aligned() {
        let columns = vec!["Name".to_owned(), "Qty".to_owned(), "Empty".to_owned()];
        let rows = vec![
            vec!["Apple".into(), "3".into(), "".into()],
            vec!["Pear".into(), " 10.5 ".into(), "".into()],
            vec!["Fig".into(), "".into(), "".into()],
        ];
        assert_eq!(numeric_columns(&columns, &rows), [false, true, false]);
        let mixed = vec![vec!["Apple".into(), "n/a".into(), "".into()]];
        assert_eq!(numeric_columns(&columns, &mixed), [false, false, false]);
    }

    #[test]
    fn progress_stays_in_range() {
        assert_eq!(progress_fraction(25.0, 100.0), 0.25);
        assert_eq!(progress_fraction(5.0, 0.0), 0.0);
        assert_eq!(progress_fraction(150.0, 100.0), 1.0);
    }
}

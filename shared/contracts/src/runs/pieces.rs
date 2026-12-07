//! Small pieces of UI the agent puts in the chat with the `show` tool. Tables,
//! cards, progress bars and charts are display-only. Choices and forms wait for
//! the person's answer and are answered like `ask_user` questions.
use super::questions::{AskUser, Question, QuestionKind, QuestionOption};
use serde::{Deserialize, Deserializer, Serialize};

pub const MAX_ROWS: usize = 100;
pub const MAX_COLUMNS: usize = 12;
pub const MAX_POINTS: usize = 50;
pub const MAX_SERIES: usize = 2;
const MAX_LINE: usize = 200;
const MAX_CELL: usize = 500;
const MAX_BODY: usize = 4000;
/// A stored transcript row is sent inline only up to 16,384 characters, and a piece
/// must redraw on reload without a second fetch. A choices or form piece is stored
/// twice (as the piece and as its question) and then gets the answers, so it is held
/// to a smaller budget.
const MAX_PIECE_CHARS: usize = 12_000;
const MAX_INTERACTIVE_CHARS: usize = 4_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Piece {
    Table {
        #[serde(default)]
        title: Option<String>,
        columns: Vec<String>,
        #[serde(deserialize_with = "cells")]
        rows: Vec<Vec<String>>,
    },
    Choices {
        question: String,
        options: Vec<QuestionOption>,
        #[serde(default)]
        multi_select: bool,
        #[serde(default)]
        allow_typed_answer: bool,
    },
    Form {
        #[serde(default)]
        title: Option<String>,
        fields: Vec<FormField>,
    },
    Card {
        title: String,
        #[serde(default)]
        body: String,
        #[serde(default)]
        link: Option<Link>,
    },
    Progress {
        label: String,
        #[serde(deserialize_with = "crate::decimal::required")]
        value: f64,
        #[serde(default = "default_max", deserialize_with = "crate::decimal::required")]
        max: f64,
    },
    Chart {
        #[serde(default)]
        title: Option<String>,
        #[serde(rename = "type")]
        chart: ChartKind,
        labels: Vec<String>,
        series: Vec<Series>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FormField {
    pub label: String,
    #[serde(rename = "type")]
    pub field: FieldType,
    /// The choices of a `select` field.
    #[serde(default)]
    pub options: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    Text,
    Number,
    Select,
    Checkbox,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub url: String,
    #[serde(default)]
    pub label: Option<String>,
}

impl Link {
    /// Only absolute web addresses with a nonempty host are drawn as links.
    pub fn is_web(&self) -> bool {
        let Some(rest) = self
            .url
            .strip_prefix("https://")
            .or_else(|| self.url.strip_prefix("http://"))
        else {
            return false;
        };
        // The URL parser can recover a missing authority from a path segment.
        let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or_default();
        let host_and_port = authority.rsplit('@').next().unwrap_or_default();
        !host_and_port.is_empty()
            && !host_and_port.starts_with(':')
            && !self
                .url
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
            && url::Url::parse(&self.url).is_ok_and(|url| url.has_host())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChartKind {
    Bar,
    Line,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Series {
    pub name: String,
    #[serde(deserialize_with = "crate::decimal::list")]
    pub values: Vec<f64>,
}

// `validate` rejects NaN and infinite numbers, so equality is total for shown pieces.
impl Eq for Piece {}
impl Eq for Series {}

fn default_max() -> f64 {
    100.0
}

/// Table cells may be strings, numbers, booleans or null; all are shown as text.
fn cells<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Vec<String>>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Cell {
        Text(String),
        Number(serde_json::Number),
        Flag(bool),
        Empty(()),
    }
    let rows = Vec::<Vec<Cell>>::deserialize(deserializer)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|cell| match cell {
                    Cell::Text(text) => text,
                    Cell::Number(number) => number.to_string(),
                    Cell::Flag(flag) => flag.to_string(),
                    Cell::Empty(()) => String::new(),
                })
                .collect()
        })
        .collect())
}

fn too_long(text: &str, max: usize) -> bool {
    text.chars().count() > max
}

impl Piece {
    /// Choices and forms wait for an answer; everything else is only shown.
    pub fn is_interactive(&self) -> bool {
        matches!(self, Piece::Choices { .. } | Piece::Form { .. })
    }

    pub fn title(&self) -> &'static str {
        match self {
            Piece::Table { .. } => "Table",
            Piece::Choices { .. } => "Choices",
            Piece::Form { .. } => "Form",
            Piece::Card { .. } => "Card",
            Piece::Progress { .. } => "Progress",
            Piece::Chart { .. } => "Chart",
        }
    }

    /// The heading shown above the piece, when it has one.
    pub fn heading(&self) -> Option<&str> {
        match self {
            Piece::Table { title, .. } | Piece::Form { title, .. } | Piece::Chart { title, .. } => {
                title.as_deref().filter(|title| !title.trim().is_empty())
            }
            Piece::Card { title, .. } => Some(title),
            Piece::Choices { .. } | Piece::Progress { .. } => None,
        }
    }

    /// Checks sizes and shapes. The message is written for the model to correct its call.
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Piece::Table {
                title,
                columns,
                rows,
            } => {
                check_line(title.as_deref().unwrap_or_default(), "Table title")?;
                if !(1..=MAX_COLUMNS).contains(&columns.len()) {
                    return Err(format!("A table needs 1 to {MAX_COLUMNS} columns."));
                }
                if rows.len() > MAX_ROWS {
                    return Err(format!(
                        "A table shows at most {MAX_ROWS} rows; got {}. Show fewer rows or summarize.",
                        rows.len()
                    ));
                }
                for (index, row) in rows.iter().enumerate() {
                    if row.len() != columns.len() {
                        return Err(format!(
                            "Row {} has {} cells but the table has {} columns.",
                            index + 1,
                            row.len(),
                            columns.len()
                        ));
                    }
                }
                columns
                    .iter()
                    .try_for_each(|c| check_line(c, "A column name"))?;
                if rows.iter().flatten().any(|cell| too_long(cell, MAX_CELL)) {
                    return Err(format!("A table cell holds at most {MAX_CELL} characters."));
                }
            }
            Piece::Choices { question, .. } => {
                check_line(question, "The question")?;
            }
            Piece::Form { title, fields } => {
                check_line(title.as_deref().unwrap_or_default(), "A form title")?;
                for field in fields {
                    check_line(&field.label, "A field label")?;
                    if field.field != FieldType::Select && !field.options.is_empty() {
                        return Err(format!(
                            "Only a select field takes options; \"{}\" does not.",
                            field.label
                        ));
                    }
                }
            }
            Piece::Card { title, body, link } => {
                if title.trim().is_empty() {
                    return Err("A card needs a title.".into());
                }
                check_line(title, "A card title")?;
                if too_long(body, MAX_BODY) {
                    return Err(format!("A card body holds at most {MAX_BODY} characters."));
                }
                if let Some(link) = link {
                    if !link.is_web() {
                        return Err(
                            "A card link must be an http or https address with a host.".into()
                        );
                    }
                    check_line(link.label.as_deref().unwrap_or_default(), "A link label")?;
                    check_line(&link.url, "A link")?;
                }
            }
            Piece::Progress { label, value, max } => {
                check_line(label, "A progress label")?;
                if !value.is_finite() || !max.is_finite() || *max <= 0.0 {
                    return Err("Progress needs a number value and a max above zero.".into());
                }
                if !(0.0..=*max).contains(value) {
                    return Err(format!(
                        "Progress value {value} must be between 0 and max ({max})."
                    ));
                }
            }
            Piece::Chart {
                title,
                labels,
                series,
                ..
            } => {
                check_line(title.as_deref().unwrap_or_default(), "A chart title")?;
                if !(1..=MAX_POINTS).contains(&labels.len()) {
                    return Err(format!("A chart needs 1 to {MAX_POINTS} labels."));
                }
                if !(1..=MAX_SERIES).contains(&series.len()) {
                    return Err(format!("A chart needs 1 to {MAX_SERIES} series."));
                }
                for item in series {
                    check_line(&item.name, "A series name")?;
                    if item.values.len() != labels.len() {
                        return Err(format!(
                            "Series \"{}\" has {} values but the chart has {} labels.",
                            item.name,
                            item.values.len(),
                            labels.len()
                        ));
                    }
                    if item.values.iter().any(|v| !v.is_finite()) {
                        return Err("Chart values must be finite numbers.".into());
                    }
                }
                let values = series.iter().flat_map(|s| s.values.iter().copied());
                let (low, high) = values.fold((0.0_f64, 0.0_f64), |(l, h), v| (l.min(v), h.max(v)));
                if !(high - low).is_finite() {
                    return Err("Chart values are too large to draw; scale them down.".into());
                }
                labels
                    .iter()
                    .try_for_each(|l| check_line(l, "A chart label"))?;
            }
        }
        if let Some(questions) = self.questions() {
            questions.validate().map_err(str::to_owned)?;
        }
        let size = serde_json::to_string(self).map_or(0, |json| json.chars().count());
        let limit = if self.is_interactive() {
            MAX_INTERACTIVE_CHARS
        } else {
            MAX_PIECE_CHARS
        };
        if size > limit {
            return Err(format!(
                "This piece is too large ({size} characters; the limit is {limit}). Show fewer rows or shorter text."
            ));
        }
        Ok(())
    }

    /// The questions the person answers, for choices and forms.
    pub fn questions(&self) -> Option<AskUser> {
        let questions = match self {
            Piece::Choices {
                question,
                options,
                multi_select,
                allow_typed_answer,
            } => vec![Question {
                question: question.clone(),
                header: None,
                options: options.clone(),
                multi_select: *multi_select,
                kind: QuestionKind::Choice,
                allow_other: *allow_typed_answer,
            }],
            Piece::Form { fields, .. } => fields
                .iter()
                .map(|field| Question {
                    question: field.label.clone(),
                    header: None,
                    options: field
                        .options
                        .iter()
                        .map(|label| QuestionOption {
                            label: label.clone(),
                            description: None,
                        })
                        .collect(),
                    multi_select: false,
                    kind: match field.field {
                        FieldType::Text => QuestionKind::Text,
                        FieldType::Number => QuestionKind::Number,
                        FieldType::Select => QuestionKind::Choice,
                        FieldType::Checkbox => QuestionKind::Checkbox,
                    },
                    allow_other: false,
                })
                .collect(),
            _ => return None,
        };
        Some(AskUser { questions })
    }
}

fn check_line(text: &str, what: &str) -> Result<(), String> {
    if too_long(text, MAX_LINE) {
        Err(format!("{what} holds at most {MAX_LINE} characters."))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests;

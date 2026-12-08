//! Actual incremental Tree-sitter state; no filesystem writes or browser grammar.
use anyhow::{ensure, Context, Result};
use kanto_contracts::projects::language::*;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tree_sitter::{
    InputEdit, Language, ParseOptions, Parser, Point, Query, QueryCursor, StreamingIterator, Tree,
};

pub const MAX_CONTENT: usize = 256 * 1024;
const MAX_WINDOW: u32 = 64 * 1024;
const MAX_RESULTS: usize = 4096;

pub(super) struct Grammar {
    language: Language,
    highlights: Query,
    folds: Query,
}
impl Grammar {
    pub(super) fn load(name: &str) -> Result<Option<Arc<Self>>> {
        let (language, highlights, folds): (Language, String, &str) = match name {
            "rust" => (tree_sitter_rust::LANGUAGE.into(), tree_sitter_rust::HIGHLIGHTS_QUERY.into(),
                "[(block) (declaration_list) (field_declaration_list) (arguments) (array_expression)] @fold"),
            "javascript" | "jsx" => (tree_sitter_javascript::LANGUAGE.into(),
                format!("{}\n{}", tree_sitter_javascript::HIGHLIGHT_QUERY, tree_sitter_javascript::JSX_HIGHLIGHT_QUERY),
                "[(statement_block) (class_body) (object) (array) (jsx_element)] @fold"),
            "typescript" => (tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
                format!("{}\n{}", tree_sitter_javascript::HIGHLIGHT_QUERY, tree_sitter_typescript::HIGHLIGHTS_QUERY),
                "[(statement_block) (class_body) (object) (array) (object_type)] @fold"),
            "tsx" => (tree_sitter_typescript::LANGUAGE_TSX.into(),
                format!("{}\n{}\n{}", tree_sitter_javascript::HIGHLIGHT_QUERY,
                    tree_sitter_typescript::HIGHLIGHTS_QUERY, tree_sitter_javascript::JSX_HIGHLIGHT_QUERY),
                "[(statement_block) (class_body) (object) (array) (object_type) (jsx_element)] @fold"),
            "json" => (tree_sitter_json::LANGUAGE.into(), tree_sitter_json::HIGHLIGHTS_QUERY.into(),
                "[(object) (array)] @fold"),
            "python" => (tree_sitter_python::LANGUAGE.into(), tree_sitter_python::HIGHLIGHTS_QUERY.into(),
                "[(function_definition) (class_definition) (block) (list) (dictionary) (set) (tuple)] @fold"),
            "go" => (tree_sitter_go::LANGUAGE.into(), tree_sitter_go::HIGHLIGHTS_QUERY.into(),
                "[(block) (field_declaration_list) (literal_value) (import_spec_list)] @fold"),
            "c" => (tree_sitter_c::LANGUAGE.into(), tree_sitter_c::HIGHLIGHT_QUERY.into(),
                "[(compound_statement) (field_declaration_list) (initializer_list) (enumerator_list)] @fold"),
            // Upstream C++ highlights extend, rather than replace, the C query.
            "cpp" => (tree_sitter_cpp::LANGUAGE.into(),
                format!("{}\n{}", tree_sitter_c::HIGHLIGHT_QUERY, tree_sitter_cpp::HIGHLIGHT_QUERY),
                "[(compound_statement) (field_declaration_list) (initializer_list) (enumerator_list) (declaration_list)] @fold"),
            _ => return Ok(None),
        };
        Ok(Some(Arc::new(Self {
            highlights: Query::new(&language, &highlights)?,
            folds: Query::new(&language, folds)?,
            language,
        })))
    }
}

pub(super) struct SyntaxDocument {
    pub text: String,
    pub revision: u64,
    parser: Option<Parser>,
    tree: Option<Tree>,
    grammar: Option<Arc<Grammar>>,
}
impl SyntaxDocument {
    pub fn new(text: String, revision: u64, grammar: Option<Arc<Grammar>>) -> Result<Self> {
        ensure!(
            text.len() <= MAX_CONTENT,
            "Language buffer exceeds 256 KiB."
        );
        let mut parser = if let Some(grammar) = &grammar {
            let mut parser = Parser::new();
            parser.set_language(&grammar.language)?;
            Some(parser)
        } else {
            None
        };
        let tree = match parser.as_mut() {
            Some(parser) => Some(parse(parser, &text, None)?),
            None => None,
        };
        Ok(Self {
            text,
            revision,
            parser,
            tree,
            grammar,
        })
    }
    pub fn support(&self) -> SyntaxSupport {
        if self.grammar.is_some() {
            SyntaxSupport::TreeSitter
        } else {
            SyntaxSupport::PlainText
        }
    }
    pub fn change(&mut self, expected: u64, next: u64, edits: &[TextEdit]) -> Result<()> {
        ensure!(self.revision == expected, "Stale language buffer revision.");
        ensure!(next > expected, "Language revision must increase.");
        ensure!(
            !edits.is_empty() && edits.len() <= 128,
            "Choose 1–128 language edits."
        );
        // Validate and edit a private copy; a bad later edit or parse timeout cannot
        // leave the authoritative buffer/tree partly changed.
        let mut text = self.text.clone();
        let mut tree = self.tree.clone();
        for edit in edits {
            validate_range(&text, edit.range)?;
            let start = edit.range.start as usize;
            let end = edit.range.end as usize;
            ensure!(
                text.len() - (end - start) + edit.text.len() <= MAX_CONTENT,
                "Language buffer exceeds 256 KiB."
            );
            if let Some(tree) = &mut tree {
                let start_position = point(&text, start);
                tree.edit(&InputEdit {
                    start_byte: start,
                    old_end_byte: end,
                    new_end_byte: start + edit.text.len(),
                    start_position,
                    old_end_position: point(&text, end),
                    new_end_position: inserted_end(start_position, &edit.text),
                });
            }
            text.replace_range(start..end, &edit.text);
        }
        let parsed = match self.parser.as_mut() {
            Some(parser) => Some(parse(parser, &text, tree.as_ref())?),
            None => None,
        };
        self.text = text;
        self.tree = parsed;
        self.revision = next;
        Ok(())
    }
    pub fn query(&self, document: DocumentVersion, range: ByteRange) -> Result<SyntaxView> {
        ensure!(document.revision == self.revision, "Stale syntax request.");
        let highlights = self.highlights(range)?;
        let folds = match (&self.tree, &self.grammar) {
            (Some(tree), Some(grammar)) if range.start != range.end => {
                captures(&grammar.folds, tree, &self.text, range, true)?
                    .into_iter()
                    .map(|s| s.range)
                    .collect()
            }
            _ => Vec::new(),
        };
        Ok(SyntaxView {
            document,
            queried_range: range,
            support: self.support(),
            highlights,
            folds,
        })
    }
    pub(super) fn highlights(&self, range: ByteRange) -> Result<Vec<SyntaxSpan>> {
        validate_range(&self.text, range)?;
        ensure!(
            range.end - range.start <= MAX_WINDOW,
            "Syntax query exceeds 64 KiB."
        );
        match (&self.tree, &self.grammar) {
            (Some(tree), Some(grammar)) if range.start != range.end => {
                captures(&grammar.highlights, tree, &self.text, range, false)
            }
            _ => Ok(Vec::new()),
        }
    }
}
fn parse(parser: &mut Parser, text: &str, old: Option<&Tree>) -> Result<Tree> {
    let deadline = Instant::now() + Duration::from_millis(100);
    let mut stop = |_: &tree_sitter::ParseState| Instant::now() >= deadline;
    let tree = parser.parse_with_options(
        &mut |offset, _| &text.as_bytes()[offset..],
        old,
        Some(ParseOptions::new().progress_callback(&mut stop)),
    );
    if tree.is_none() {
        parser.reset();
    }
    tree.context("Tree-sitter parse exceeded its budget.")
}
fn captures(
    query: &Query,
    tree: &Tree,
    text: &str,
    range: ByteRange,
    folds: bool,
) -> Result<Vec<SyntaxSpan>> {
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(4096);
    cursor.set_byte_range(range.start as usize..range.end as usize);
    // The core 0.25 API still supports a hard query timeout. Its progress
    // callback is not called for every capture, so also check wall time below.
    #[allow(deprecated)]
    cursor.set_timeout_micros(50_000);
    let start = Instant::now();
    let mut results = Vec::new();
    {
        let mut matches = cursor.captures(query, tree.root_node(), text.as_bytes());
        while let Some((matched, index)) = matches.next() {
            ensure!(
                start.elapsed() < Duration::from_millis(100),
                "Syntax query exceeded its budget."
            );
            let capture = matched.captures[*index];
            let node = capture.node;
            if node.end_byte() <= range.start as usize || node.start_byte() >= range.end as usize {
                continue;
            }
            if folds && node.start_position().row == node.end_position().row {
                continue;
            }
            ensure!(
                results.len() < MAX_RESULTS,
                "Syntax result limit exceeded; request a smaller window."
            );
            results.push(SyntaxSpan {
                range: ByteRange {
                    start: node.start_byte() as u32,
                    end: node.end_byte() as u32,
                },
                capture: query.capture_names()[capture.index as usize].into(),
            });
        }
    }
    ensure!(
        !cursor.did_exceed_match_limit() && start.elapsed() < Duration::from_millis(50),
        "Syntax query budget exceeded; request a smaller window."
    );
    results.sort_by(|a, b| {
        (a.range.start, a.range.end, &a.capture).cmp(&(b.range.start, b.range.end, &b.capture))
    });
    results.dedup();
    Ok(results)
}
pub(super) fn validate_range(text: &str, range: ByteRange) -> Result<()> {
    ensure!(
        range.start <= range.end && range.end as usize <= text.len(),
        "Invalid language byte range."
    );
    ensure!(
        text.is_char_boundary(range.start as usize) && text.is_char_boundary(range.end as usize),
        "Language offsets must be UTF-8 scalar boundaries."
    );
    Ok(())
}
fn point(text: &str, offset: usize) -> Point {
    let prefix = &text.as_bytes()[..offset];
    Point {
        row: prefix.iter().filter(|b| **b == b'\n').count(),
        column: prefix
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(offset, |p| offset - p - 1),
    }
}
fn inserted_end(start: Point, text: &str) -> Point {
    let p = point(text, text.len());
    if p.row == 0 {
        Point {
            row: start.row,
            column: start.column + p.column,
        }
    } else {
        Point {
            row: start.row + p.row,
            column: p.column,
        }
    }
}

#[cfg(test)]
#[path = "syntax_languages.rs"]
mod syntax_languages;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incremental_matches_full_unicode_multiline_and_deletion() {
        for language in ["rust", "javascript", "jsx", "typescript", "tsx", "json"] {
            let grammar = Grammar::load(language).unwrap();
            let mut doc =
                SyntaxDocument::new("{\"é\": [1,2]}\n".into(), 7, grammar.clone()).unwrap();
            let edits = [
                TextEdit {
                    range: ByteRange { start: 2, end: 4 },
                    text: "🙂".into(),
                },
                TextEdit {
                    range: ByteRange { start: 0, end: 0 },
                    text: "\n\n".into(),
                },
                TextEdit {
                    range: ByteRange { start: 11, end: 14 },
                    text: "".into(),
                },
            ];
            doc.change(7, 8, &edits).unwrap();
            let full = SyntaxDocument::new(doc.text.clone(), 8, grammar).unwrap();
            assert_eq!(
                doc.tree.as_ref().unwrap().root_node().to_sexp(),
                full.tree.as_ref().unwrap().root_node().to_sexp()
            );
            let version = DocumentVersion {
                scope: LanguageScope {
                    runtime_id: "r".into(),
                    project_directory_id: "p".into(),
                    client_epoch: "e".into(),
                    chat_id: None,
                },
                document_id: "d".into(),
                revision: 8,
            };
            let range = ByteRange {
                start: 0,
                end: doc.text.len() as u32,
            };
            assert_eq!(
                doc.query(version.clone(), range).unwrap(),
                full.query(version, range).unwrap()
            );
        }
    }
    #[test]
    fn tsx_has_real_typed_jsx_captures_and_incremental_unicode_parity() {
        let grammar = Grammar::load("tsx").unwrap();
        let text = "const value: string = 'é🙂';\nconst view = <section title=\"quiet\">\n  <span>{value}</span>\n</section>;\n";
        let mut doc = SyntaxDocument::new(text.into(), 1, grammar.clone()).unwrap();
        assert!(!doc.tree.as_ref().unwrap().root_node().has_error());
        let version = DocumentVersion {
            scope: LanguageScope {
                runtime_id: "r".into(),
                project_directory_id: "p".into(),
                client_epoch: "e".into(),
                chat_id: None,
            },
            document_id: "tsx".into(),
            revision: 1,
        };
        let view = doc
            .query(
                version.clone(),
                ByteRange {
                    start: 0,
                    end: text.len() as u32,
                },
            )
            .unwrap();
        assert_eq!(view.support, SyntaxSupport::TreeSitter);
        assert!(view
            .highlights
            .iter()
            .any(|span| span.capture.starts_with("tag")));
        assert!(view
            .highlights
            .iter()
            .any(|span| span.capture.starts_with("type")));
        assert!(!view.folds.is_empty());
        for span in &view.highlights {
            validate_range(text, span.range).unwrap();
        }
        let start = text.find("é🙂").unwrap();
        doc.change(
            1,
            2,
            &[TextEdit {
                range: ByteRange {
                    start: start as u32,
                    end: (start + "é🙂".len()) as u32,
                },
                text: "界✨".into(),
            }],
        )
        .unwrap();
        let full = SyntaxDocument::new(doc.text.clone(), 2, grammar).unwrap();
        assert!(!doc.tree.as_ref().unwrap().root_node().has_error());
        assert_eq!(
            doc.tree.as_ref().unwrap().root_node().to_sexp(),
            full.tree.as_ref().unwrap().root_node().to_sexp()
        );
        let version = DocumentVersion {
            revision: 2,
            ..version
        };
        let range = ByteRange {
            start: 0,
            end: doc.text.len() as u32,
        };
        assert_eq!(
            doc.query(version.clone(), range).unwrap(),
            full.query(version, range).unwrap()
        );
    }
    #[test]
    fn multiline_replacement_and_total_deletion_match_full_parse() {
        let grammar = Grammar::load("rust").unwrap();
        let text = "fn main() {\n let s = \"é🙂\";\n foo();\n}\n";
        let mut doc = SyntaxDocument::new(text.into(), 1, grammar.clone()).unwrap();
        let range = ByteRange {
            start: text.find(" let").unwrap() as u32,
            end: text.find("}\n").unwrap() as u32,
        };
        doc.change(
            1,
            2,
            &[TextEdit {
                range,
                text: "\n let x = 1;\n".into(),
            }],
        )
        .unwrap();
        let full = SyntaxDocument::new(doc.text.clone(), 2, grammar).unwrap();
        assert_eq!(
            doc.tree.as_ref().unwrap().root_node().to_sexp(),
            full.tree.as_ref().unwrap().root_node().to_sexp()
        );
        assert_eq!(
            doc.tree.as_ref().unwrap().root_node().end_byte(),
            doc.text.len()
        );
        doc.change(
            2,
            3,
            &[TextEdit {
                range: ByteRange {
                    start: 0,
                    end: doc.text.len() as u32,
                },
                text: String::new(),
            }],
        )
        .unwrap();
        assert_eq!(doc.tree.as_ref().unwrap().root_node().end_byte(), 0);
        assert!(doc.text.is_empty());
    }
    #[test]
    fn stale_and_invalid_second_edit_leave_buffer_untouched() {
        let mut doc =
            SyntaxDocument::new("é\nhi".into(), 1, Grammar::load("rust").unwrap()).unwrap();
        let edit = TextEdit {
            range: ByteRange { start: 1, end: 2 },
            text: "x".into(),
        };
        assert!(doc.change(0, 2, &[edit.clone()]).is_err());
        assert!(doc
            .change(
                1,
                2,
                &[
                    TextEdit {
                        range: ByteRange { start: 4, end: 5 },
                        text: "!".into()
                    },
                    edit
                ]
            )
            .is_err());
        assert_eq!(doc.text, "é\nhi");
        assert_eq!(doc.revision, 1);
        assert!(Grammar::load("unknown").unwrap().is_none());
    }
}

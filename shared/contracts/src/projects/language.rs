//! Revision-bound unsaved language services. All public offsets are UTF-8 bytes.
#[cfg(test)]
mod tests;
use serde::{Deserialize, Serialize};
use std::path::Path;

fn extension(path: &str) -> Option<&str> {
    Path::new(path).extension()?.to_str()
}

/// A language named unambiguously by the path's extension.
pub fn extension_language(path: &str) -> Option<&'static str> {
    match extension(path)? {
        "rs" => Some("rust"),
        "js" | "mjs" | "cjs" => Some("javascript"),
        "jsx" => Some("javascriptreact"),
        "ts" | "mts" | "cts" => Some("typescript"),
        "tsx" => Some("typescriptreact"),
        "json" => Some("json"),
        "py" | "pyi" => Some("python"),
        "go" => Some("go"),
        "c" => Some("c"),
        "C" | "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => Some("cpp"),
        // .h can be C or C++.
        _ => None,
    }
}

/// Editor grammar ID. JavaScript parses JSX, but TypeScript needs the TSX grammar.
pub fn language_id(path: &str) -> &'static str {
    match extension_language(path) {
        Some("javascriptreact") => "javascript",
        Some("typescriptreact") => "tsx",
        Some(language) => language,
        None if extension(path) == Some("h") => "c",
        None => "plaintext",
    }
}

fn canonical(language: &str) -> &str {
    match language {
        "jsx" => "javascriptreact",
        "tsx" => "typescriptreact",
        "c++" => "cpp",
        other => other,
    }
}

/// LSP language ID for the editor's captured grammar and path.
pub fn lsp_language<'a>(language: &'a str, path: &str) -> &'a str {
    match (canonical(language), extension(path)) {
        ("javascript", Some("jsx")) => "javascriptreact",
        ("typescript", Some("tsx")) => "typescriptreact",
        (language, _) => language,
    }
}

/// Whether a registration serves a captured document. Families only broaden
/// with an explicit extension allowlist; listing an unrelated extension is not enough.
pub fn server_compatible(
    server_language: &str,
    extensions: &[String],
    language: &str,
    path: &str,
) -> bool {
    fn family(language: &str) -> &str {
        match language {
            "javascript" | "javascriptreact" | "typescript" | "typescriptreact" => {
                "typescript/javascript"
            }
            "c" | "cpp" => "c/c++",
            other => other,
        }
    }
    let language = lsp_language(language, path);
    let listed = extension(path).is_some_and(|ext| extensions.iter().any(|item| item == ext));
    (canonical(server_language) == language
        || (listed && family(server_language) == family(language)))
        && (extensions.is_empty() || listed)
}

/// Safe registry projection, deliberately not a round-trippable server config.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedServerView {
    pub id: String,
    pub language_id: String,
    pub command: String,
    pub file_extensions: Vec<String>,
    pub configured_arguments: bool,
    pub configured_environment: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguageScope {
    pub runtime_id: String,
    pub project_directory_id: String,
    pub client_epoch: String,
    pub chat_id: Option<i64>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentVersion {
    pub scope: LanguageScope,
    pub document_id: String,
    pub revision: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ByteRange {
    pub start: u32,
    pub end: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextEdit {
    pub range: ByteRange,
    pub text: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenDocument {
    pub scope: LanguageScope,
    pub path: String,
    pub language: String,
    pub revision: u64,
    pub content: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeDocument {
    pub document: DocumentVersion,
    pub next_revision: u64,
    /// Ordered edits: each addresses the result of the preceding edit.
    pub edits: Vec<TextEdit>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SyntaxRequest {
    pub document: DocumentVersion,
    pub range: ByteRange,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyntaxSupport {
    TreeSitter,
    PlainText,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentOpened {
    pub document: DocumentVersion,
    pub syntax: SyntaxSupport,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyntaxSpan {
    pub range: ByteRange,
    /// Upstream query capture name, not frontend CSS or semantic intelligence.
    pub capture: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyntaxView {
    pub document: DocumentVersion,
    pub queried_range: ByteRange,
    pub support: SyntaxSupport,
    pub highlights: Vec<SyntaxSpan>,
    pub folds: Vec<ByteRange>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum LanguageOperation {
    Hover {
        offset: u32,
    },
    Completion {
        offset: u32,
    },
    Symbols,
    Formatting {
        tab_size: u8,
        insert_spaces: bool,
    },
    Definitions {
        offset: u32,
    },
    Diagnostics,
    /// Targets that may be in any project file, for the agent's code tools.
    Locate {
        target: LocateTarget,
        offset: u32,
    },
    /// Rename edits for the synchronized document only. Nothing is written.
    Rename {
        offset: u32,
        new_name: String,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LocateTarget {
    Definition,
    References,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguageRequest {
    pub document: DocumentVersion,
    /// Empty selects exactly one compatible backend-registered trusted server.
    pub server_id: String,
    pub request_id: String,
    pub operation: LanguageOperation,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionItem {
    pub label: String,
    pub detail: Option<String>,
    /// Backend-decoded plain text, never snippet syntax. Unsupported items have
    /// neither insertion nor edit and remain read-only with a detail reason.
    pub insert_text: Option<String>,
    pub edit: Option<TextEdit>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentSymbol {
    pub name: String,
    pub kind: u32,
    pub range: ByteRange,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BufferEditProposal {
    pub document: DocumentVersion,
    pub path: String,
    /// Non-overlapping ranges all address the expected original revision.
    pub edits: Vec<TextEdit>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefinitionLocation {
    pub document: DocumentVersion,
    pub path: String,
    pub range: ByteRange,
}
/// A file location. Line and known column start at 1; columns count characters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub path: String,
    pub line: u32,
    /// Unknown when authorized target text was unavailable for conversion.
    pub column: Option<u32>,
    /// The text of that line.
    pub text: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguageDiagnostic {
    pub range: ByteRange,
    pub severity: Option<u8>,
    pub message: String,
    pub source: Option<String>,
    pub code: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LanguageResult {
    Hover {
        contents: Vec<String>,
        range: Option<ByteRange>,
    },
    Completion {
        items: Vec<CompletionItem>,
        incomplete: bool,
    },
    Symbols(Vec<DocumentSymbol>),
    Definitions(Vec<DefinitionLocation>),
    Diagnostics {
        items: Vec<LanguageDiagnostic>,
        incomplete: bool,
    },
    EditProposal(Vec<BufferEditProposal>),
    Places(Vec<Place>),
    /// Each file's current text and the text after the rename.
    Rename(Vec<crate::tools::project::FileChange>),
    /// The server is still starting or analyzing; a later read may succeed.
    Pending {
        reason: String,
    },
    Unavailable {
        reason: String,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguageReply {
    pub document: DocumentVersion,
    pub request_id: String,
    pub result: LanguageResult,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValidateEdits {
    pub scope: LanguageScope,
    pub proposals: Vec<BufferEditProposal>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelLanguageRequest {
    pub document: DocumentVersion,
    pub request_id: String,
}

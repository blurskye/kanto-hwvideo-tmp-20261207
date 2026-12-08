//! Editor grammar IDs and incremental document edits shared by every client.
use kanto_contracts::projects::language::{ByteRange, TextEdit};

pub use kanto_contracts::projects::language::language_id;

/// Minimal contiguous diff between two acknowledged texts. Bounds are scalar
/// boundaries; edits address only retained UTF-8, never a saved disk snapshot.
pub fn incremental_edit(before: &str, after: &str) -> TextEdit {
    let mut start = before
        .bytes()
        .zip(after.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !before.is_char_boundary(start) || !after.is_char_boundary(start) {
        start -= 1;
    }
    let mut suffix = before.as_bytes()[start..]
        .iter()
        .rev()
        .zip(after.as_bytes()[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    while !before.is_char_boundary(before.len() - suffix)
        || !after.is_char_boundary(after.len() - suffix)
    {
        suffix -= 1;
    }
    TextEdit {
        range: ByteRange {
            start: start as u32,
            end: (before.len() - suffix) as u32,
        },
        text: after[start..after.len() - suffix].into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_id_covers_every_client_extension_and_unicode_names() {
        for (path, expected) in [
            ("main.rs", "rust"),
            ("app.js", "javascript"),
            ("app.mjs", "javascript"),
            ("app.cjs", "javascript"),
            ("view.jsx", "javascript"),
            ("lib.ts", "typescript"),
            ("lib.mts", "typescript"),
            ("lib.cts", "typescript"),
            ("view.tsx", "tsx"),
            ("data.json", "json"),
            ("tool.py", "python"),
            ("stub.pyi", "python"),
            ("main.go", "go"),
            ("main.c", "c"),
            ("main.h", "c"),
            ("main.C", "cpp"),
            ("main.cc", "cpp"),
            ("main.cpp", "cpp"),
            ("main.cxx", "cpp"),
            ("main.hh", "cpp"),
            ("main.hpp", "cpp"),
            ("main.hxx", "cpp"),
            ("src/数据.rs", "rust"),
            ("ünïcödé.jsx", "javascript"),
            ("notes.txt", "plaintext"),
            ("rs", "plaintext"),
            ("Makefile", "plaintext"),
            ("ts", "plaintext"),
        ] {
            assert_eq!(language_id(path), expected, "{path}");
        }
        for (path, expected) in [
            ("view.jsx", "javascriptreact"),
            ("view.tsx", "typescriptreact"),
        ] {
            assert_eq!(
                kanto_contracts::projects::language::lsp_language(language_id(path), path),
                expected
            );
        }
    }
}

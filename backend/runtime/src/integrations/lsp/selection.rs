//! Pure matching only: no discovery, installation or project commands.
use super::LspServerConfig;
use anyhow::{ensure, Context, Result};
use kanto_contracts::projects::language::{
    extension_language, language_id, lsp_language, server_compatible,
};

/// A language server the editor offers. The daemon looks for `command` on its own search path, and
/// registration runs it with `args`.
pub(crate) struct KnownServer {
    pub id: &'static str,
    pub language_id: &'static str,
    pub command: &'static str,
    pub args: &'static [&'static str],
    pub file_extensions: &'static [&'static str],
}

/// The servers offered. Each one serves a single language whose files share the listed extensions.
pub(crate) const KNOWN_SERVERS: &[KnownServer] = &[
    KnownServer {
        id: "rust-analyzer",
        language_id: "rust",
        command: "rust-analyzer",
        args: &[],
        file_extensions: &["rs"],
    },
    KnownServer {
        id: "gopls",
        language_id: "go",
        command: "gopls",
        args: &["serve"],
        file_extensions: &["go"],
    },
    KnownServer {
        id: "pyright",
        language_id: "python",
        command: "pyright-langserver",
        args: &["--stdio"],
        file_extensions: &["py", "pyi"],
    },
];

/// The language a file's extension names, for callers with no editor to say.
pub(crate) fn path_language(path: &str) -> Option<&'static str> {
    let language = language_id(path);
    (language != "plaintext").then(|| lsp_language(language, path))
}
pub(crate) fn document_language<'a>(language: &'a str, path: &str) -> Result<&'a str> {
    let language = lsp_language(language, path);
    ensure!(
        extension_language(path).is_none_or(|expected| expected == language),
        "Captured language conflicts with the document extension."
    );
    ensure!(
        !language.is_empty(),
        "Captured document language is unavailable."
    );
    Ok(language)
}
pub(crate) fn compatible(config: &LspServerConfig, language: &str, path: &str) -> Result<bool> {
    let language = document_language(language, path)?;
    Ok(server_compatible(
        &config.language_id,
        &config.file_extensions,
        language,
        path,
    ))
}
pub(crate) fn select(
    registry: Vec<LspServerConfig>,
    id: &str,
    language: &str,
    path: &str,
) -> Result<LspServerConfig> {
    document_language(language, path)?;
    if !id.is_empty() {
        let config = registry
            .into_iter()
            .find(|config| config.id == id)
            .context("Requested trusted LSP server is not registered.")?;
        ensure!(compatible(&config, language, path)?, "Requested trusted LSP server is incompatible with the captured document language or extension.");
        return Ok(config);
    }
    let mut matches = registry
        .into_iter()
        .filter(|config| compatible(config, language, path).unwrap_or(false));
    let config = matches.next().context("No compatible trusted LSP server is registered for this document; configure an installed server on the backend.")?;
    ensure!(
        matches.next().is_none(),
        "Multiple compatible trusted LSP servers are registered; choose an explicit server ID."
    );
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config(id: &str, language: &str, extensions: &[&str]) -> LspServerConfig {
        LspServerConfig {
            id: id.into(),
            language_id: language.into(),
            command: "/trusted/server".into(),
            args: vec![],
            env: Default::default(),
            file_extensions: extensions.iter().map(|s| (*s).into()).collect(),
        }
    }
    #[test]
    fn exact_identity_ambiguity_and_extension_conflicts_fail_closed() {
        let rust = config("rust", "rust", &["rs"]);
        assert_eq!(
            select(vec![rust.clone()], "", "rust", "main.rs")
                .unwrap()
                .id,
            "rust"
        );
        assert!(select(vec![], "", "rust", "main.rs").is_err());
        assert!(select(vec![rust.clone()], "unknown", "rust", "main.rs").is_err());
        assert!(select(vec![rust.clone()], "rust", "python", "main.py").is_err());
        assert!(select(vec![rust.clone()], "rust", "rust", "main.py").is_err());
        let second = config("second", "rust", &["rs"]);
        assert!(select(vec![rust.clone(), second.clone()], "", "rust", "main.rs").is_err());
        assert_eq!(
            select(vec![rust.clone(), second], "rust", "rust", "main.rs").unwrap(),
            rust
        );
    }
    #[test]
    fn major_families_and_generic_registrations_keep_trusted_allowlists() {
        let ts = config(
            "typescript-language-server",
            "typescript",
            &["ts", "tsx", "js", "jsx"],
        );
        for (language, path) in [
            ("javascriptreact", "a.jsx"),
            ("typescriptreact", "a.tsx"),
            ("javascript", "a.js"),
        ] {
            assert!(compatible(&ts, language, path).unwrap());
        }
        assert!(compatible(&ts, "typescript", "a.tsx").unwrap());
        assert!(compatible(&ts, "rust", "a.tsx").is_err());
        for (id, language, extension) in [
            ("rust-analyzer", "rust", "rs"),
            ("pyright", "python", "py"),
            ("gopls", "go", "go"),
            ("clangd", "cpp", "cpp"),
            ("generic", "custom", "custom"),
        ] {
            assert!(select(
                vec![config(id, language, &[extension])],
                "",
                language,
                &format!("a.{extension}")
            )
            .is_ok());
        }
        assert!(compatible(&config("clangd", "cpp", &["c", "cpp", "h"]), "c", "a.c").unwrap());
        assert!(!compatible(&config("generic", "typescript", &[]), "javascript", "a.js").unwrap());
        assert!(!compatible(&ts, "python", "a.py").unwrap());
        assert!(compatible(&config("clangd", "cpp", &["c", "C"]), "cpp", "a.C").unwrap());
        assert!(document_language("c", "a.C").is_err());
        let objc = config("objc", "objective-c", &["h"]);
        assert!(compatible(&objc, "objective-c", "a.h").unwrap());
        assert!(!compatible(&objc, "c", "a.h").unwrap());
    }

    #[test]
    fn a_path_names_its_language_by_extension() {
        for (path, language) in [
            ("src/main.rs", Some("rust")),
            ("a/b.tsx", Some("typescriptreact")),
            ("x.mjs", Some("javascript")),
            ("x.pyi", Some("python")),
            ("package.json", Some("json")),
            ("include/x.h", Some("c")),
            ("x.hpp", Some("cpp")),
            ("notes.txt", None),
            ("Makefile", None),
            ("ts", None),
        ] {
            assert_eq!(path_language(path), language, "{path}");
        }
    }
}

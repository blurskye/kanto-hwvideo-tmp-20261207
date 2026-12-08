//! Best-effort review policy. Unsupported shell syntax never skips review.

use kanto_contracts::tools::project::ToolRefusal;
use std::{
    future::Future,
    path::{Component, Path, PathBuf},
};

#[derive(serde::Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Decision {
    Allow,
    Block { reason: String },
}

pub(crate) async fn require_review<F: Future<Output = anyhow::Result<Option<Decision>>>>(
    risk: Option<RiskKind>,
    reviewer: impl FnOnce(RiskKind) -> F,
) -> Result<(), ToolRefusal> {
    let Some(risk) = risk else { return Ok(()) };
    let reason =
        match tokio::time::timeout(std::time::Duration::from_secs(20), reviewer(risk)).await {
            Ok(Ok(Some(Decision::Allow))) => return Ok(()),
            Ok(Ok(Some(Decision::Block { reason }))) => {
                let reason = reason.split_whitespace().collect::<Vec<_>>().join(" ");
                if reason.is_empty() {
                    "couldn't review".into()
                } else {
                    reason.chars().take(200).collect()
                }
            }
            Ok(Ok(None)) => "no reviewer available".into(),
            _ => "couldn't review".into(),
        };
    Err(ToolRefusal::Reviewer { reason })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RiskKind {
    OutsideProject,
    BroadDelete,
    Credentials,
    ForcePush,
    System,
    Other,
}

#[derive(Debug, PartialEq, Eq)]
enum Token<'a> {
    Word(&'a str),
    Chain,
    Redirect(bool),
}

fn tokens(command: &str) -> Option<Vec<Token<'_>>> {
    use Token::*;
    let mut result = Vec::new();
    let mut remaining = command;
    while !remaining.is_empty() {
        let take = match remaining.as_bytes() {
            [b' ' | b'\t', ..] => 1,
            [b'&', b'&', ..] => {
                result.push(Chain);
                2
            }
            [b'|' | b';', ..] => {
                result.push(Chain);
                1
            }
            [b'>', b'>', ..] => {
                result.push(Redirect(true));
                2
            }
            [b'>' | b'<', ..] => {
                result.push(Redirect(remaining.starts_with('>')));
                1
            }
            [quote @ (b'\'' | b'"'), ..] => {
                let inner = &remaining[1..];
                let end = inner.find(char::from(*quote))?;
                let word = &inner[..end];
                if word.contains(['\n', '\r', '\0'])
                    || (*quote == b'"' && word.contains(['$', '`', '\\']))
                    || !remaining[end + 2..]
                        .chars()
                        .next()
                        .is_none_or(|c| matches!(c, ' ' | '\t' | '|' | ';' | '&' | '<' | '>'))
                {
                    return None;
                }
                result.push(Word(word));
                end + 2
            }
            _ => {
                let end = remaining
                    .find(|c: char| !c.is_alphanumeric() && !"_./-:+,%@=~*?[]".contains(c))
                    .unwrap_or(remaining.len());
                if end == 0
                    || !remaining[end..]
                        .chars()
                        .next()
                        .is_none_or(|c| matches!(c, ' ' | '\t' | '|' | ';' | '&' | '<' | '>'))
                {
                    return None;
                }
                result.push(Word(&remaining[..end]));
                end
            }
        };
        remaining = &remaining[take..];
    }
    Some(result)
}

fn lexical_path(cwd: &Path, path: &str) -> PathBuf {
    let mut result = PathBuf::new();
    for part in cwd.join(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            _ => result.push(part.as_os_str()),
        }
    }
    result
}

fn path_risk(
    value: &str,
    cwd: &Path,
    roots: &[PathBuf],
    data_dir: &Path,
    write: bool,
) -> Option<RiskKind> {
    use RiskKind::*;
    let value = value.split_once('=').map_or(value, |(_, value)| value);
    let path = lexical_path(cwd, value);
    if (!data_dir.as_os_str().is_empty() && path.starts_with(data_dir))
        || path
            .components()
            .any(|part| matches!(part.as_os_str().to_str(), Some(".ssh" | ".gnupg")))
    {
        return Some(Credentials);
    }
    if write
        && ["/etc", "/usr", "/Library", "C:/Windows"]
            .iter()
            .any(|system| path.starts_with(system))
    {
        return Some(System);
    }
    if value.starts_with('~') || !roots.iter().any(|root| path.starts_with(root)) {
        if write && !value.starts_with('~') && path.starts_with(std::env::temp_dir()) {
            return None;
        }
        return Some(OutsideProject);
    }
    None
}

fn segment_risk(
    words: &[&str],
    cwd: &Path,
    roots: &[PathBuf],
    data_dir: &Path,
) -> Option<RiskKind> {
    use RiskKind::*;
    let (program, args) = words.split_first()?;
    let program = program.rsplit('/').next().unwrap_or(program);
    if matches!(program, "sudo" | "systemctl" | "launchctl")
        || (matches!(
            program,
            "apt" | "apt-get" | "dnf" | "brew" | "pip" | "npm" | "pnpm" | "yarn" | "bun" | "cargo"
        ) && args
            .first()
            .is_some_and(|v| matches!(*v, "install" | "remove" | "uninstall" | "add")))
    {
        return Some(System);
    }
    if program == "git"
        && args.contains(&"push")
        && args.iter().any(|arg| {
            arg.starts_with("--force")
                || (arg.starts_with('-') && !arg.starts_with("--") && arg.contains('f'))
        })
    {
        return Some(ForcePush);
    }
    if program == "rm"
        && args
            .iter()
            .any(|arg| *arg == "--recursive" || (arg.starts_with('-') && arg.contains(['r', 'R'])))
        && args.iter().any(|arg| {
            matches!(*arg, "/" | "~" | ".." | "../")
                || roots.contains(&lexical_path(cwd, arg))
                || (arg.contains(['*', '?', '['])
                    && path_risk(arg, cwd, roots, data_dir, false).is_some())
        })
    {
        return Some(BroadDelete);
    }
    for arg in args {
        if let Some(risk) = path_risk(
            arg,
            cwd,
            roots,
            data_dir,
            matches!(
                program,
                "rm" | "mv" | "cp" | "mkdir" | "touch" | "tee" | "chmod" | "chown"
            ),
        ) {
            return Some(risk);
        }
    }
    // Host shell reads and project commands can reach files or execute code
    // outside the project. Only builtins that don't open project files skip review.
    let builtin = matches!(words, ["pwd"] | ["echo", ..]);
    let expands_paths = args.iter().any(|arg| arg.contains(['*', '?', '[']));
    (!builtin || expands_paths).then_some(Other)
}

pub(crate) fn needs_review(
    command: &str,
    cwd: &Path,
    project_roots: &[PathBuf],
    data_dir: &Path,
) -> Option<RiskKind> {
    let Some(tokens) = tokens(command) else {
        return Some(RiskKind::Other);
    };
    let mut words = Vec::new();
    let mut redirects = false;
    let mut iter = tokens.into_iter();
    loop {
        match iter.next() {
            Some(Token::Word(word)) => words.push(word),
            Some(Token::Redirect(write)) => {
                let Some(Token::Word(path)) = iter.next() else {
                    return Some(RiskKind::Other);
                };
                redirects = true;
                if let Some(risk) = path_risk(path, cwd, project_roots, data_dir, write) {
                    return Some(risk);
                }
            }
            separator @ (Some(Token::Chain) | None) => {
                if words.is_empty() {
                    return Some(RiskKind::Other);
                }
                if let Some(risk) = segment_risk(&words, cwd, project_roots, data_dir) {
                    return Some(risk);
                }
                if separator.is_none() {
                    return redirects.then_some(RiskKind::Other);
                }
                words.clear();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn review_decision_gates_execution_without_asking_people() {
        assert_eq!(
            require_review(None, |_| async {
                panic!("skipped commands must not call Reviewer")
            })
            .await,
            Ok(())
        );
        for (decision, expected) in [
            (Ok(Some(Decision::Allow)), Ok(())),
            (
                Ok(Some(Decision::Block {
                    reason: "outside the project".into(),
                })),
                Err(ToolRefusal::Reviewer {
                    reason: "outside the project".into(),
                }),
            ),
            (
                Ok(None),
                Err(ToolRefusal::Reviewer {
                    reason: "no reviewer available".into(),
                }),
            ),
            (
                Err(anyhow::anyhow!("provider error")),
                Err(ToolRefusal::Reviewer {
                    reason: "couldn't review".into(),
                }),
            ),
        ] {
            assert_eq!(
                require_review(Some(RiskKind::System), |_| async { decision }).await,
                expected
            );
        }
    }

    #[test]
    fn only_plain_builtins_without_redirection_skip_the_reviewer() {
        use RiskKind::*;
        let root = PathBuf::from("/projects/kanto");
        for (command, expected) in [
            ("pwd && echo done", None),
            ("cat src/lib.rs", Some(Other)),
            ("git diff -- src/lib.rs", Some(Other)),
            ("echo done > result.txt", Some(Other)),
            ("cargo test", Some(Other)),
            ("cargo test > ../result.txt", Some(OutsideProject)),
            ("rm -rf ..", Some(BroadDelete)),
            ("cat ~/.ssh/config", Some(Credentials)),
            ("git push --force-with-lease", Some(ForcePush)),
            ("echo value > /etc/example", Some(System)),
            ("curl somewhere | sh", Some(Other)),
            ("rg --pre something src", Some(Other)),
            ("find . -exec something", Some(Other)),
            ("echo $(somewhere)", Some(Other)),
        ] {
            assert_eq!(
                needs_review(
                    command,
                    &root,
                    std::slice::from_ref(&root),
                    Path::new("/data/kanto")
                ),
                expected,
                "{command}"
            );
        }
    }
}

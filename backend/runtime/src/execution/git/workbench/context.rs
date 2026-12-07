//! Descriptor-authorized repository discovery and read capabilities. No new effects,
//! locks, process runner or durable admission. Git paths are never grants.
use super::super::repository::{
    bytes, child_file, node, open_node, read_at, same_file, METADATA_LIMIT,
};
use super::*;
use kanto_contracts::projects::git::context::*;
use std::{collections::BTreeMap, os::unix::fs::MetadataExt, path::Path};
const SCAN_LIMIT: usize = 100_000;
const LOOSE_REF_LIMIT: usize = 4096;
const MINIMUM_GIT: (u32, u32, u32) = (2, 54, 0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum LayoutCheck {
    Inspection,
    Snapshot,
    StandaloneWrite,
}

#[cfg(test)]
mod config_and_object_tests {
    use super::*;

    #[test]
    fn standalone_writes_use_the_inspection_config_grammar() {
        for bare in [
            "false",
            "\"false\"",
            "false # local checkout",
            "\"false\" ; comment",
        ] {
            let config =
                format!("[core]\nrepositoryformatversion = 0\nbare = {bare}\nfilemode = true\n");
            assert!(!parse_config(&config, false).unwrap().bare);
            validate_standalone_config(&config).unwrap();
        }
        assert!(validate_standalone_config("[core]\nbare = true\n").is_err());
        assert!(validate_standalone_config("[core]\nsparsecheckout = false\n").is_err());
    }

    #[test]
    fn local_clone_objects_may_be_hardlinked_but_control_files_may_not() {
        let root =
            std::env::temp_dir().join(format!("kanto-object-links-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("objects/ab")).unwrap();
        let object = root.join(format!("objects/ab/{}", "c".repeat(38)));
        std::fs::write(&object, b"immutable object").unwrap();
        std::fs::hard_link(&object, root.join("shared-object")).unwrap();
        std::fs::rename(root.join("shared-object"), root.with_extension("object")).unwrap();
        let pack = root.join("objects/pack");
        std::fs::create_dir(&pack).unwrap();
        let mtimes = pack.join(format!("pack-{}.mtimes", "c".repeat(40)));
        std::fs::write(&mtimes, b"immutable sidecar").unwrap();
        std::fs::hard_link(&mtimes, root.with_extension("mtimes")).unwrap();
        let directory = File::open(&root).unwrap();
        scan(&directory, "", &mut 0).unwrap();
        std::fs::write(root.join("config"), "[core]\nbare = false\n").unwrap();
        std::fs::hard_link(root.join("config"), root.with_extension("config")).unwrap();
        assert!(scan(&directory, "", &mut 0).is_err());
        std::fs::remove_file(root.with_extension("object")).unwrap();
        std::fs::remove_file(root.with_extension("config")).unwrap();
        std::fs::remove_file(root.with_extension("mtimes")).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
}

pub(super) async fn authorize_scope(
    resources: &RuntimeResources,
    principal: &Principal,
    scope: &GitScope,
) -> Result<()> {
    ensure!(
        !resources.handles.lifecycle.is_stopping(),
        "Runtime is stopping."
    );
    ensure!(
        principal.is_admin()
            && resources
                .store
                .identity()
                .user_role(principal.user_id())
                .await?
                .as_deref()
                == Some("admin"),
        "Git authority was revoked."
    );
    if let Some(chat) = scope.chat_id {
        let selection = crate::projects::selection::for_chat(
            &resources.store.database,
            principal.user_id(),
            chat,
        )
        .await?;
        ensure!(
            selection.directory.as_ref().map(|d| d.id.as_str())
                == Some(scope.project_directory_id.as_str()),
            "Chat project changed; Git scope is stale."
        );
    }
    Ok(())
}

impl Repository {
    pub(super) async fn open(
        projects: &Projects,
        principal: &Principal,
        root: &Path,
        lease: &File,
    ) -> Result<std::sync::Arc<Self>> {
        let repository =
            std::sync::Arc::new(Self::resolve(projects, principal, root, lease).await?);
        let facts = repository
            .safety(root, lease, LayoutCheck::Inspection)
            .await?;
        ensure!(
            (repository.layout == GitRepositoryLayout::Bare) == facts.bare,
            "Selected layout and core.bare disagree; implicit core.worktree relocation is unsupported."
        );
        Ok(repository)
    }

    async fn safety(
        self: &std::sync::Arc<Self>,
        root: &Path,
        lease: &File,
        check: LayoutCheck,
    ) -> Result<ConfigFacts> {
        let repository = self.clone();
        let root = root.to_owned();
        // try_clone retains the same open-file description and its flock. A
        // cancelled waiter cannot release these owners while the scan continues.
        let lease = lease.try_clone()?;
        tokio::task::spawn_blocking(move || repository.check_safety(&root, &lease, check))
            .await
            .context("Git metadata safety scan failed")?
    }

    pub(super) async fn recheck(
        self: &std::sync::Arc<Self>,
        root: &Path,
        lease: &File,
        standalone_write: bool,
    ) -> Result<()> {
        let check = if standalone_write {
            LayoutCheck::StandaloneWrite
        } else {
            LayoutCheck::Inspection
        };
        self.safety(root, lease, check).await.map(|_| ())
    }
    fn check_safety(&self, root: &Path, lease: &File, check: LayoutCheck) -> Result<ConfigFacts> {
        let standalone_write = check == LayoutCheck::StandaloneWrite;
        self.revalidate_links(root, lease)?;
        let mut count = 0;
        scan(&self.common.file, "", &mut count)?;
        if !same_file(&self.common.file, &self.git.file)?
            && !self.git.path.starts_with(&self.common.path)
        {
            scan(&self.git.file, "", &mut count)?;
        }
        for path in [
            "objects/info/alternates",
            "objects/info/http-alternates",
            "info/grafts",
        ] {
            ensure!(
                read_at(&self.common.file, path)?.is_none(),
                "Alternate objects/grafts require separately authorized semantics; no Git command started."
            );
        }
        let config = read_at(&self.common.file, "config")?.context("Git config missing")?;
        let mut facts =
            parse_config_policy(std::str::from_utf8(&config)?, false, standalone_write)?;
        if self.layout == GitRepositoryLayout::LinkedWorktree && !facts.worktree_config {
            facts.bare = false;
        }
        let private = read_at(&self.git.file, "config.worktree")?;
        if standalone_write {
            ensure!(
                self.layout == GitRepositoryLayout::Ordinary,
                "Bare/linked/relocated metadata is read-only for standalone mutations."
            );
            ensure!(
                !self.has_linked_worktrees()?,
                "Mutations with linked worktrees require the shared-repository lease; standalone writes remain disabled."
            );
            ensure!(
                private.is_none(),
                "Standalone mutations do not support per-worktree configuration."
            );
            ensure!(
                !self.promisor_packs()?,
                "Standalone mutations do not support partial repositories."
            );
        }
        if let Some(config) = private {
            ensure!(
                !standalone_write,
                "Standalone mutations do not support per-worktree configuration."
            );
            ensure!(
                facts.worktree_config,
                "config.worktree exists without its extension; explicit configuration review required."
            );
            let overlay = parse_config(std::str::from_utf8(&config)?, true)?;
            if let Some(value) = overlay.bare_override {
                facts.bare = value;
            }
            if let Some(value) = overlay.sparse_override {
                facts.sparse = value;
            }
            if let Some(value) = overlay.cone_override {
                facts.cone = Some(value);
            }
            if let Some(value) = overlay.index_override {
                facts.sparse_index = value;
            }
        }
        ensure!(
            (self.layout == GitRepositoryLayout::Bare) == facts.bare,
            "core.bare changed; reopen the repository."
        );
        if check != LayoutCheck::Inspection {
            self.check_snapshot_config(&facts)?;
        }
        self.revalidate_links(root, lease)?;
        Ok(facts)
    }
    fn has_linked_worktrees(&self) -> Result<bool> {
        let Some(file) = node(&self.common.file, std::ffi::OsStr::new("worktrees"))? else {
            return Ok(false);
        };
        ensure!(
            file.metadata()?.is_dir(),
            "worktrees metadata is not a directory."
        );
        let mut entries = std::fs::read_dir(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
        Ok(entries.next().transpose()?.is_some())
    }
    fn promisor_packs(&self) -> Result<bool> {
        let objects = node(&self.common.file, std::ffi::OsStr::new("objects"))?
            .context("Object directory disappeared")?;
        let Some(pack) = node(&objects, std::ffi::OsStr::new("pack"))? else {
            return Ok(false);
        };
        ensure!(
            pack.metadata()?.is_dir(),
            "Object pack location is not a directory."
        );
        for entry in std::fs::read_dir(format!("/proc/self/fd/{}", pack.as_raw_fd()))? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(name) = name.to_str().filter(|name| name.ends_with(".promisor")) {
                let id = name
                    .strip_prefix("pack-")
                    .and_then(|name| name.strip_suffix(".promisor"))
                    .context("Malformed promisor pack marker")?;
                valid_oid(id)?;
                for suffix in ["pack", "idx"] {
                    ensure!(
                        child_file(&pack, &format!("pack-{id}.{suffix}"))?.is_some(),
                        "Incomplete promisor pack metadata; completeness cannot be inferred."
                    );
                }
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn check_snapshot_config(&self, facts: &ConfigFacts) -> Result<()> {
        ensure!(
            !facts.sparse && !facts.sparse_index,
            "Sparse saved/index snapshots need a sparse-aware inventory; use Context/History. Missing paths are not deletions."
        );
        ensure!(
            facts.promisor.is_empty() && !self.promisor_packs()?,
            "Partial repository snapshots need missing-object-aware reads; use Context/History. No lazy fetch is allowed."
        );
        Ok(())
    }
    fn metadata_root(&self, path: &str) -> &File {
        if common_path(path) {
            &self.common.file
        } else {
            &self.git.file
        }
    }
}
/// Explicit routing for the supported files; do not treat all refs as shared.
fn common_path(path: &str) -> bool {
    matches!(path, "config" | "packed-refs" | "shallow")
        || ["objects/", "hooks/", "worktrees/", "common/"]
            .iter()
            .any(|prefix| path.starts_with(prefix))
        || (path.starts_with("info/") && path != "info/sparse-checkout")
        || (path.starts_with("refs/")
            && !["refs/bisect/", "refs/worktree/", "refs/rewritten/"]
                .iter()
                .any(|prefix| path.starts_with(prefix)))
        || path.starts_with("logs/refs/")
}
fn scan(root: &File, prefix: &str, count: &mut usize) -> Result<()> {
    // /proc names an already-authorized open directory; entries are opened
    // descriptor-relative with NOFOLLOW. No entry.path() follows a repo alias.
    for entry in std::fs::read_dir(format!("/proc/self/fd/{}", root.as_raw_fd()))? {
        let entry = entry?;
        *count += 1;
        ensure!(
            *count <= SCAN_LIMIT,
            "Git metadata safety scan exceeds 100000 entries; no omitted entries treated as safe."
        );
        let name = entry.file_name();
        let name_text = name.to_str().context("Git metadata names must be UTF-8")?;
        let path = if prefix.is_empty() {
            name_text.to_owned()
        } else {
            format!("{prefix}/{name_text}")
        };
        ensure!(
            path.len() <= 4096 && path.split('/').count() <= 64,
            "Git metadata nesting exceeds its bound."
        );
        let file = open_node(root, &name, immutable_object(&path))?
            .context("Git metadata changed during safety scan")?;
        if file.metadata()?.is_dir() {
            scan(&file, &path, count)?;
        } else if path.starts_with("refs/heads/") || path.starts_with("refs/tags/") {
            ensure!(
                !bytes(file, 4096)?.starts_with(b"ref:"),
                "Indirect local branch/tag refs are unsupported; do not resolve aliases as direct operation targets."
            );
        }
    }
    Ok(())
}

fn immutable_object(path: &str) -> bool {
    let hex = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_hexdigit());
    let Some(path) = path.strip_prefix("objects/") else {
        return false;
    };
    if let Some((directory, name)) = path.split_once('/') {
        if directory.len() == 2 && hex(directory) {
            return matches!(name.len(), 38 | 62) && hex(name);
        }
        if directory == "pack" {
            if let Some((name, extension)) = name.rsplit_once('.') {
                return name
                    .strip_prefix("pack-")
                    .is_some_and(|id| matches!(id.len(), 40 | 64) && hex(id))
                    && matches!(extension, "pack" | "idx" | "rev" | "bitmap" | "mtimes");
            }
        }
    }
    false
}

#[derive(Default)]
struct ConfigFacts {
    bare: bool,
    format: Option<GitObjectFormat>,
    worktree_config: bool,
    sparse: bool,
    cone: Option<bool>,
    sparse_index: bool,
    promisor: BTreeSet<String>,
    bare_override: Option<bool>,
    sparse_override: Option<bool>,
    cone_override: Option<bool>,
    index_override: Option<bool>,
}
fn boolean(value: &str) -> Result<bool> {
    if value.eq_ignore_ascii_case("true") {
        Ok(true)
    } else if value.eq_ignore_ascii_case("false") {
        Ok(false)
    } else {
        bail!("Only explicit true/false config values are supported by the inspected protocol.")
    }
}
fn config_section(line: &str) -> Result<(String, Option<String>)> {
    let body = line
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .context("Unsupported Git config section syntax")?;
    if let Some((section, name)) = body.split_once(' ') {
        let name = name
            .trim()
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .context("Unsupported config subsection")?;
        ensure!(
            !name.is_empty()
                && name.len() <= 240
                && !name
                    .chars()
                    .any(|c| c.is_control() || c == '"' || c == '\\'),
            "Unsupported config subsection name."
        );
        Ok((section.to_ascii_lowercase(), Some(name.into())))
    } else {
        Ok((body.to_ascii_lowercase(), None))
    }
}
fn config_value(value: &str) -> Result<String> {
    // A deliberately small syntax subset, not an alternative Git config engine.
    // Refuse escapes/continuations rather than authorize one parse and run another.
    ensure!(
        !value.contains('\\') && !value.contains('\0'),
        "Escaped/multiline config requires explicit support."
    );
    let value = value.trim();
    if let Some(value) = value.strip_prefix('"') {
        let (value, tail) = value.split_once('"').context("Unclosed config quote")?;
        ensure!(
            tail.trim().is_empty() || tail.trim().starts_with(['#', ';']),
            "Unsupported quoted config suffix."
        );
        Ok(value.into())
    } else {
        ensure!(
            !value.contains('"'),
            "Mixed quoted config values are unsupported."
        );
        Ok(value
            .split(['#', ';'])
            .next()
            .unwrap_or_default()
            .trim()
            .into())
    }
}
#[cfg(test)]
pub(super) fn validate_standalone_config(config: &str) -> Result<()> {
    parse_config_policy(config, false, true).map(|_| ())
}
fn parse_config(config: &str, private: bool) -> Result<ConfigFacts> {
    parse_config_policy(config, private, false)
}
fn parse_config_policy(config: &str, private: bool, standalone: bool) -> Result<ConfigFacts> {
    ensure!(
        config.len() <= 64 * 1024,
        "Git configuration exceeds 64 KiB."
    );
    let mut section = (String::new(), None);
    let mut values = BTreeMap::new();
    for line in config.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if line.starts_with('[') {
            section = config_section(line)?;
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .context("Git configuration must use explicit values")?;
        let key = key.trim().to_ascii_lowercase();
        let value = config_value(value)?;
        let allowed = match (section.0.as_str(), section.1.as_deref(), key.as_str()) {
            ("core", None, "bare" | "sparsecheckout" | "sparsecheckoutcone")
            | ("index", None, "sparse") => {
                boolean(&value)?;
                true
            }
            ("core", None, "repositoryformatversion") if !private => value == "0" || value == "1",
            (
                "core",
                None,
                "filemode" | "ignorecase" | "logallrefupdates" | "precomposeunicode" | "symlinks",
            ) if !private => {
                boolean(&value)?;
                true
            }
            ("core", None, "autocrlf") if !private => !boolean(&value)?,
            ("user", None, "name" | "email") if !private => true,
            ("extensions", None, "objectformat") if !private => {
                value == "sha1" || value == "sha256"
            }
            ("extensions", None, "refstorage") if !private => value == "files",
            ("extensions", None, "worktreeconfig") if !private => {
                boolean(&value)?;
                true
            }
            ("extensions", None, "partialclone") if !private => {
                !value.is_empty() && value.len() <= 240 && !value.chars().any(char::is_control)
            }
            ("remote", Some(_), "url" | "fetch" | "pushurl" | "partialclonefilter") if !private => {
                true
            }
            ("remote", Some(_), "promisor") if !private => {
                boolean(&value)?;
                true
            }
            ("branch", Some(_), "remote" | "merge") if !private => true,
            _ => false,
        };
        ensure!(
            allowed,
            "Git config {}.{} requires unsupported behavior/trust; no command started.",
            section.0,
            key
        );
        if standalone {
            let writable = match (section.0.as_str(), section.1.as_deref(), key.as_str()) {
                ("core", None, "bare") => !boolean(&value)?,
                (
                    "core",
                    None,
                    "repositoryformatversion"
                    | "filemode"
                    | "ignorecase"
                    | "logallrefupdates"
                    | "precomposeunicode"
                    | "symlinks"
                    | "autocrlf",
                )
                | ("user", None, "name" | "email")
                | ("extensions", None, "objectformat")
                | ("remote", Some(_), "url" | "fetch" | "pushurl")
                | ("branch", Some(_), "remote" | "merge") => true,
                _ => false,
            };
            ensure!(
                writable,
                "Git configuration requires unsupported behavior; no command started."
            );
        }
        values.insert((section.clone(), key), value);
    }
    let mut facts = ConfigFacts::default();
    for ((section, key), value) in values {
        match (section.0.as_str(), key.as_str()) {
            ("core", "bare") => {
                facts.bare = boolean(&value)?;
                facts.bare_override = Some(facts.bare);
            }
            // Validated only: saved-file modes come from the file itself, not this setting.
            ("core", "filemode") => {
                boolean(&value)?;
            }
            ("core", "sparsecheckout") => {
                facts.sparse = boolean(&value)?;
                facts.sparse_override = Some(facts.sparse);
            }
            ("core", "sparsecheckoutcone") => {
                facts.cone = Some(boolean(&value)?);
                facts.cone_override = facts.cone;
            }
            ("index", "sparse") => {
                facts.sparse_index = boolean(&value)?;
                facts.index_override = Some(facts.sparse_index);
            }
            ("extensions", "objectformat") => {
                facts.format = Some(if value == "sha256" {
                    GitObjectFormat::Sha256
                } else {
                    GitObjectFormat::Sha1
                })
            }
            ("extensions", "worktreeconfig") => facts.worktree_config = boolean(&value)?,
            ("extensions", "partialclone") => {
                facts.promisor.insert(value);
            }
            ("remote", "promisor") if boolean(&value)? => {
                facts
                    .promisor
                    .insert(section.1.context("Missing remote name")?);
            }
            _ => {}
        }
    }
    Ok(facts)
}

pub(super) fn version_policy(output: &str) -> GitVersionPolicy {
    let version = output
        .strip_suffix('\n')
        .filter(|line| !line.contains(['\n', '\r']))
        .and_then(|line| line.strip_prefix("git version "))
        .and_then(|version| {
            let mut parts = version.split('.');
            let major = parts.next()?.parse::<u32>().ok()?;
            let minor = parts.next()?.parse::<u32>().ok()?;
            let patch = parts
                .next()?
                .split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse::<u32>()
                .ok()?;
            Some((major, minor, patch))
        });
    if version.is_some_and(|version| version >= MINIMUM_GIT) {
        GitVersionPolicy::Git254OrNewer
    } else {
        GitVersionPolicy::Unsupported {
            observed: output.trim_end_matches('\n').into(),
            supported: "Git 2.54.0 or newer".into(),
        }
    }
}
fn parse_bool(output: &str) -> Result<bool> {
    match output {
        "true\n" => Ok(true),
        "false\n" => Ok(false),
        _ => bail!("Invalid Git boolean probe output."),
    }
}
fn parse_format(output: &str) -> Result<GitObjectFormat> {
    match output {
        "sha1\n" => Ok(GitObjectFormat::Sha1),
        "sha256\n" => Ok(GitObjectFormat::Sha256),
        _ => bail!("Unsupported Git object format."),
    }
}
fn probe_path(output: &str, expected: &Path) -> Result<()> {
    let observed = output
        .strip_suffix('\n')
        .context("Incomplete Git path probe")?;
    ensure!(
        Path::new(observed) == expected,
        "Git path resolution disagrees with authorized metadata; no path is adopted from Git output."
    );
    Ok(())
}
impl<'a, A, F> Workbench<'a, A>
where
    A: Fn() -> F + Send + Sync + 'static,
    F: Future<Output = Result<()>> + Send,
{
    pub(super) fn git_dir(&self) -> &Path {
        &self.repository.git.path
    }
    pub(super) fn common_dir(&self) -> &Path {
        &self.repository.common.path
    }
    pub(super) async fn exclude_worktrees(&self) -> Result<()> {
        self.authorize().await?;
        let metadata = self.directory.subdirectory(".git", false)?;
        ensure!(
            same_file(&metadata.protection_root()?, &self.repository.common.file)?,
            "Git metadata moved before the ignore rule could be saved."
        );
        crate::projects::effect::mutate_with_lease(
            self.resources.handles.lifecycle.clone(),
            None,
            metadata,
            self.lease.try_clone()?,
            self.effect_authority(),
            Directory::exclude_worktrees,
        )
        .await
    }
    pub(super) fn is_bare(&self) -> bool {
        self.repository.layout == GitRepositoryLayout::Bare
    }
    pub(super) fn metadata_identity(&self) -> Result<String> {
        let git = self.repository.git.file.metadata()?;
        let common = self.repository.common.file.metadata()?;
        Ok(hash(&serde_json::to_vec(&(
            self.principal.user_id(),
            &self.scope.runtime_id,
            git.dev(),
            git.ino(),
            common.dev(),
            common.ino(),
            self.git_dir(),
            self.common_dir(),
        ))?))
    }
    pub(super) fn metadata_file(&self, path: &str) -> Result<Option<File>> {
        ensure!(
            !path.is_empty()
                && path
                    .split('/')
                    .all(|s| !s.is_empty() && s != "." && s != ".."),
            "Metadata name must be relative and canonical."
        );
        child_file(self.repository.metadata_root(path), path)
    }
    pub(super) fn metadata_bytes(&self, path: &str) -> Result<Option<Vec<u8>>> {
        self.metadata_file(path)?
            .map(|file| bytes(file, METADATA_LIMIT))
            .transpose()
    }
    pub(super) async fn metadata_safety(&self) -> Result<()> {
        if self.standalone_write {
            // This already performs the same safety scan at this boundary.
            self.require_standalone_mutation().await?;
        } else {
            self.repository
                .recheck(&self.root, &self.lease, false)
                .await?;
        }
        // Authority may change while the blocking scan is queued or running.
        self.authorize().await
    }
    pub(super) fn active_context_operations(&self) -> Result<Vec<String>> {
        let mut result = Vec::new();
        for name in [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-merge",
            "rebase-apply",
            "sequencer",
            "BISECT_START",
        ] {
            if node(&self.repository.git.file, std::ffi::OsStr::new(name))?.is_some() {
                result.push(name.into());
            }
        }
        Ok(result)
    }
    async fn promisor_packs(&self) -> Result<bool> {
        let repository = self.repository.clone();
        let lease = self.lease.try_clone()?;
        tokio::task::spawn_blocking(move || {
            let _lease = lease;
            repository.promisor_packs()
        })
        .await
        .context("Git promisor pack scan failed")?
    }
    pub(super) fn require_supported_git(&self) -> Result<()> {
        ensure!(
            version_policy(&self.git_version) == GitVersionPolicy::Git254OrNewer,
            "Repository commands require Git 2.54.0 or newer; observed {}.",
            self.git_version.trim_end()
        );
        Ok(())
    }
    pub(super) async fn require_snapshot_layout(&self) -> Result<()> {
        self.require_supported_git()?;
        ensure!(
            !self.is_bare(),
            "Bare repository has no saved/index snapshot. Open Context or History instead."
        );
        self.repository
            .safety(&self.root, &self.lease, LayoutCheck::Snapshot)
            .await?;
        Ok(())
    }
    /// Retain the standalone writer's restrictions independently of read support.
    pub(super) async fn require_standalone_mutation(&self) -> Result<()> {
        self.require_snapshot_layout().await?;
        self.repository.recheck(&self.root, &self.lease, true).await
    }
    fn identity(&self, file: &File, path: &Path) -> Result<GitMetadataIdentity> {
        let meta = file.metadata()?;
        Ok(GitMetadataIdentity {
            id: hash(&serde_json::to_vec(&(
                self.principal.user_id(),
                &self.scope.runtime_id,
                meta.dev(),
                meta.ino(),
                path,
            ))?),
            display_path: path
                .to_str()
                .context("Repository display path must be UTF-8")?
                .into(),
        })
    }
    /// Extend existing graph guards with private config and descriptor identity.
    pub(super) fn context_guard_bytes(&self) -> Result<Vec<u8>> {
        let (gitfile, commondir) = self.repository.metadata_pointers();
        Ok(serde_json::to_vec(&(
            self.metadata_identity()?,
            self.metadata_bytes("config.worktree")?,
            gitfile,
            commondir,
        ))?)
    }
    pub(super) async fn repository_context(&self) -> Result<GitRepositoryContext> {
        self.authorize().await?;
        let before = self.context_observation().await?;
        let config = self
            .repository
            .safety(&self.root, &self.lease, LayoutCheck::Inspection)
            .await?;
        let version_policy = version_policy(&self.git_version);
        let mut head = GitHeadState::Unavailable;
        let mut facts = None;
        let mut local_branches = None;
        if version_policy == GitVersionPolicy::Git254OrNewer {
            // Probe each supported fact; outputs never acquire filesystem authority.
            for (args, path) in [
                (
                    vec!["rev-parse", "--path-format=absolute", "--git-dir"],
                    self.git_dir().to_owned(),
                ),
                (
                    vec!["rev-parse", "--path-format=absolute", "--git-common-dir"],
                    self.common_dir().to_owned(),
                ),
                (
                    vec!["rev-parse", "--path-format=absolute", "--git-path", "index"],
                    self.git_dir().join("index"),
                ),
                (
                    vec![
                        "rev-parse",
                        "--path-format=absolute",
                        "--git-path",
                        "objects",
                    ],
                    self.common_dir().join("objects"),
                ),
            ] {
                probe_path(&self.fixed(&args).await?, &path)?;
            }
            ensure!(
                parse_bool(&self.fixed(&["rev-parse", "--is-bare-repository"]).await?)?
                    == self.is_bare(),
                "Git bare flag differs from authorized layout."
            );
            if !self.is_bare() {
                probe_path(
                    &self.fixed(&["rev-parse", "--show-toplevel"]).await?,
                    &self.root,
                )?;
            }
            let format = parse_format(
                &self
                    .fixed(&["rev-parse", "--show-object-format=storage"])
                    .await?,
            )?;
            ensure!(
                config.format.unwrap_or(GitObjectFormat::Sha1) == format,
                "Git object format disagrees with inspected configuration."
            );
            ensure!(
                self.fixed(&["rev-parse", "--show-ref-format"]).await? == "files\n",
                "Only the inspected files reference backend is supported."
            );
            let shallow = parse_bool(
                &self
                    .fixed(&["rev-parse", "--is-shallow-repository"])
                    .await?,
            )?;
            let raw_shallow = self.metadata_bytes("shallow")?;
            let shallow_ids = super::history::parse_shallow(raw_shallow.as_deref())?;
            ensure!(
                shallow == raw_shallow.is_some(),
                "Git shallow observation changed."
            );
            let refs = self.refs().await?;
            let head_bytes = self.metadata_bytes("HEAD")?.context("HEAD missing")?;
            let (reference, oid) = super::history::resolve_history_head(
                std::str::from_utf8(&head_bytes)?,
                &refs,
                self.metadata_bytes("packed-refs")?.as_deref(),
            )?;
            if let Some(oid) = &oid {
                ensure!(
                    oid.len()
                        == if format == GitObjectFormat::Sha1 {
                            40
                        } else {
                            64
                        },
                    "HEAD object format mismatch."
                );
                self.require_commit(oid).await?;
            }
            ensure!(
                shallow_ids.iter().all(|oid| oid.len()
                    == if format == GitObjectFormat::Sha1 {
                        40
                    } else {
                        64
                    }),
                "Shallow object format mismatch."
            );
            head = match (reference, oid) {
                (Some(reference), Some(object_id)) => GitHeadState::Attached {
                    reference,
                    object_id,
                },
                (None, Some(object_id)) => GitHeadState::Detached { object_id },
                (Some(reference), None) => {
                    ensure!(
                        self.metadata_file(&reference)?.is_none(),
                        "Broken HEAD reference is not an unborn branch."
                    );
                    GitHeadState::Unborn { reference }
                }
                _ => bail!("Missing HEAD identity."),
            };
            local_branches = Some(
                refs.into_iter()
                    .filter(|reference| reference.name.starts_with("refs/heads/"))
                    .collect::<Vec<_>>(),
            );
            facts = Some(GitRepositoryFacts {
                object_format: format,
                shallow,
                promisor_remotes: config.promisor.iter().cloned().collect(),
                promisor_packs: self.promisor_packs().await?,
                sparse_checkout: config.sparse,
                sparse_cone: config.cone,
                sparse_index: config.sparse_index,
                worktree_config: config.worktree_config,
                has_linked_worktrees: self.repository.has_linked_worktrees()?,
            });
        }
        self.authorize().await?;
        self.metadata_safety().await?;
        ensure!(
            before == self.context_observation().await?,
            "Repository context changed while inspecting; refresh rather than combine identities."
        );
        let worktree = (!self.is_bare())
            .then(|| self.identity(&self.lease, &self.root))
            .transpose()?;
        let git_directory = self.identity(&self.repository.git.file, self.git_dir())?;
        let common_directory = self.identity(&self.repository.common.file, self.common_dir())?;
        // Index identity represents the per-worktree SLOT, not a falsely permanent
        // inode: Git publishes a new index inode through its own lock protocol.
        let index = GitMetadataIdentity {
            id: hash(format!("{}\0index", git_directory.id).as_bytes()),
            display_path: format!("{}/index", git_directory.display_path),
        };
        let active_operations = self.active_context_operations()?;
        let capabilities = capabilities(
            self.repository.layout,
            &version_policy,
            facts.as_ref(),
            self.require_standalone_mutation().await.is_ok(),
            !active_operations.is_empty(),
        );
        let mut result = GitRepositoryContext { scope: self.scope.clone(), state: String::new(), layout: self.repository.layout,
            worktree, git_directory, common_directory, index, installed_git: self.git_version.trim_end_matches('\n').into(), version_policy,
            head, local_branches: None, facts, active_operations, capabilities,
            notices: vec!["Read eligibility is not mutation authority. No file inventory or cleanliness is implied; external writers do not obey Kanto's cooperative lease.".into(),
                "System/global config, hooks, signing, fsmonitor, replacement objects and lazy fetch are disabled. Includes, aliases, filters, core.worktree, alternates, grafts and symlink/hardlink metadata remain unsupported.".into(),
                "Metadata inspection is bounded to 100000 entries and 2 MiB per file; missing/oversized data is never treated as clean. Repository commands require Git 2.54.0 or newer.".into()] };
        result.state = hash(&serde_json::to_vec(&(
            "kanto-git-context-v1",
            self.principal.user_id(),
            &before,
            &result,
        ))?);
        let context_size = serde_json::to_vec(&result)?.len();
        ensure!(
            context_size <= EVIDENCE_LIMIT,
            "Context response exceeds its exact bound."
        );
        // The branch picker is optional; HEAD and capabilities still fit without it.
        // The context's observation already binds the complete reference set.
        if let Some(branches) = local_branches {
            let branch_size = serde_json::to_vec(&branches)?.len();
            if context_size - "null".len() + branch_size <= EVIDENCE_LIMIT {
                result.local_branches = Some(branches);
            }
        }
        self.authorize().await?;
        self.metadata_safety().await?;
        ensure!(
            before == self.context_observation().await?,
            "Repository context changed before disclosure."
        );
        self.authorize().await?;
        Ok(result)
    }
    async fn context_observation(&self) -> Result<[u8; 32]> {
        let repository = self.repository.clone();
        let lease = self.lease.try_clone()?;
        let operations = self.active_context_operations()?;
        let guard = self.context_guard_bytes()?;
        tokio::task::spawn_blocking(move || {
            let _lease = lease;
            let mut digest = Sha256::new();
            hash_observation_field(&mut digest, &guard);
            for path in [
                "HEAD",
                "config",
                "config.worktree",
                "packed-refs",
                "shallow",
                "info/sparse-checkout",
            ] {
                match read_at(repository.metadata_root(path), path)? {
                    Some(bytes) => {
                        digest.update([1]);
                        hash_observation_field(&mut digest, &bytes);
                    }
                    None => digest.update([0]),
                }
            }
            hash_observation_field(&mut digest, &serde_json::to_vec(&operations)?);
            digest.update([
                u8::from(repository.has_linked_worktrees()?),
                u8::from(repository.promisor_packs()?),
            ]);
            // Loose refs can change without an update to HEAD or packed-refs.
            if let Some(refs) = node(&repository.common.file, std::ffi::OsStr::new("refs"))? {
                hash_refs(refs, "refs", &mut digest, &mut 0, &mut 0)?;
            }
            Ok(digest.finalize().into())
        })
        .await
        .context("Git reference observation failed")?
    }
}

fn hash_observation_field(digest: &mut Sha256, bytes: &[u8]) {
    digest.update((bytes.len() as u64).to_le_bytes());
    digest.update(bytes);
}

fn hash_refs(
    file: File,
    path: &str,
    digest: &mut Sha256,
    refs: &mut usize,
    entries: &mut usize,
) -> Result<()> {
    ensure!(
        path.len() <= 4096 && path.split('/').count() <= 64,
        "Context ref observation exceeds its bound."
    );
    if file.metadata()?.is_file() {
        *refs += 1;
        ensure!(
            *refs <= LOOSE_REF_LIMIT,
            "Context ref observation exceeds its bound."
        );
        hash_observation_field(digest, path.as_bytes());
        hash_observation_field(digest, &bytes(file, 4096)?);
    } else {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(format!("/proc/self/fd/{}", file.as_raw_fd()))? {
            *entries += 1;
            ensure!(
                *entries <= SCAN_LIMIT,
                "Context ref observation exceeds its bound."
            );
            names.push(entry?.file_name());
        }
        names.sort_unstable();
        for name in names {
            let child = node(&file, &name)?.context("Ref changed during observation.")?;
            let name = name.to_str().context("Ref name must be UTF-8")?;
            hash_refs(child, &format!("{path}/{name}"), digest, refs, entries)?;
        }
    }
    Ok(())
}
fn capabilities(
    layout: GitRepositoryLayout,
    version: &GitVersionPolicy,
    facts: Option<&GitRepositoryFacts>,
    standalone: bool,
    active: bool,
) -> Vec<GitCapabilityState> {
    use GitCapability as C;
    use GitUnavailableReason as R;
    let unavailable = |reason, remedy: &str| GitAvailability::Unavailable {
        reason,
        remedy: remedy.into(),
    };
    let available = |limits: &str| GitAvailability::Available {
        limits: limits.into(),
    };
    [C::Context, C::LocalHistory, C::SavedIndexSnapshot, C::StandaloneMutations, C::SparseConfiguration, C::FetchMissingObjects, C::Init].into_iter().map(|capability| {
        let availability = if capability == C::Context { available("Descriptor-authorized identity read only; refresh on metadata changes.") }
        else if *version != GitVersionPolicy::Git254OrNewer { unavailable(R::UnsupportedGitVersion, "Repository commands require Git 2.54.0 or newer.") }
        else { match capability {
            C::LocalHistory => available("Local objects only, exact bounded graph pages. Missing/corrupt/oversized objects fail explicitly; no lazy fetch."),
            C::SavedIndexSnapshot if layout == GitRepositoryLayout::Bare => unavailable(R::NoWorkingTree, "Bare repositories have no saved worktree. Use local History."),
            C::SavedIndexSnapshot if facts.is_some_and(|f| f.sparse_checkout || f.sparse_index) => unavailable(R::SparseSnapshotUnsupported, "Use Context/History; sparse-aware file inventory is not yet implemented."),
            C::SavedIndexSnapshot if facts.is_some_and(|f| !f.promisor_remotes.is_empty() || f.promisor_packs) => unavailable(R::PartialSnapshotUnsupported, "Use local History. Missing-object-aware file reads are required; no fetch just to render."),
            C::SavedIndexSnapshot => available("Exact bounded snapshot: 256 paths, 128 KiB/file, 192 KiB evidence; no clipped inventory."),
            C::StandaloneMutations if layout == GitRepositoryLayout::Bare => unavailable(R::NoWorkingTree, "Bare writes require a separate admitted operation; not enabled by read eligibility."),
            C::StandaloneMutations if layout == GitRepositoryLayout::LinkedWorktree || facts.is_some_and(|f| f.has_linked_worktrees) => unavailable(R::RequiresSharedRepositoryLease, "Shared-repository mutation admission/lease is required. Worktree lock is not a concurrency lease."),
            C::StandaloneMutations if layout == GitRepositoryLayout::Relocated => unavailable(R::RelocatedMetadataReadOnly, "Relocated metadata is read-only in the standalone writer."),
            C::StandaloneMutations if active => unavailable(R::ActiveOperation, "Inspect the actual active operation; unrelated writes may not continue it."),
            C::StandaloneMutations if standalone => available("Eligibility only. Every preview revalidates complete exact sources, attributes, conflicts, and authority; no buffer save."),
            C::StandaloneMutations => unavailable(R::ConfigurationReadOnly, "Sparse/partial/per-worktree or extended configuration needs its own mutation support. No config rewrite is performed."),
            _ => unavailable(R::NotImplemented, "This workflow remains required but is not implemented by repository inspection."),
        }};
        GitCapabilityState { capability, availability }
    }).collect()
}

#[cfg(test)]
mod tests;

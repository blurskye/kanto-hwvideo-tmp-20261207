//! Owner-only review of an existing bot copy. Each file is read by reviewed relative path.
use kanto_contracts::bots::{
    BotChangeFile, BotChangeFileRequest, BotChangeReview, BotChangeTarget,
};

pub(super) fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && !path.contains('\0')
        && path
            .split('/')
            .all(|part| !matches!(part, "" | "." | "..") && !part.eq_ignore_ascii_case(".git"))
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::{
        bots::{copies, grants},
        execution::git::workbench,
        identity::caller::AuthenticatedCaller,
        projects::{files::CopyEntry, Directory, Projects},
    };
    use anyhow::{ensure, Context, Result};
    use kanto_contracts::bots::BotChangeFileSide as Side;
    use std::path::{Path, PathBuf};
    use tokio::{io::AsyncReadExt, time};

    use crate::bots::changes::{
        ensure_idle, merge_base, plain_tally_with_paths, revision, worktree_tally_at,
        ChangeUnavailable, Tally, READ_GIT_OPTIONS,
    };

    const PATH_LIMIT: usize = 128;
    const TEXT_LIMIT: usize = 64 * 1024;
    const REVIEW_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

    struct Opened {
        root: PathBuf,
        directory: Directory,
        copy: PathBuf,
        checkout: Directory,
        base: Option<String>,
    }

    impl Opened {
        async fn open(caller: &AuthenticatedCaller, target: &BotChangeTarget) -> Result<Self> {
            caller.verify().await?;
            let database = &caller.resources().store.database;
            let principal = caller.principal();
            let user = principal.user_id();
            let projects = Projects::new(database.clone());
            let bot = crate::storage::db::queries::bots::by_id(database, user, &target.bot_id)
                .await?
                .ok_or(ChangeUnavailable("This bot is not available."))?;
            let (project, made) =
                grants::find_grant(&projects, principal, &bot, &target.project_id).await?;
            ensure!(
                !made,
                ChangeUnavailable("This bot has no copy of that project.")
            );
            ensure_idle(database, &bot, &project).await?;
            let (path, device, inode) =
                crate::storage::db::queries::bots::copy_of(database, &bot.id, &project.id)
                    .await?
                    .context("This bot has not made its copy yet.")?;
            let checkout = Directory::open(&path, &device, &inode)?;
            let copy = PathBuf::from(path);
            let directory = projects.open_frozen(user, &project.id).await?;
            let root = projects.frozen_root(user, &project.id).await?;
            let base = if copies::is_worktree(&copy) {
                workbench::verify_bot_review_worktree(
                    &projects,
                    principal,
                    (&root, &directory),
                    (&copy, &checkout),
                )
                .await?;
                Some(merge_base(&copy, &root).await?)
            } else {
                None
            };
            Ok(Self {
                root,
                directory,
                copy,
                checkout,
                base,
            })
        }

        async fn scan(
            &self,
            caller: &AuthenticatedCaller,
            target: &BotChangeTarget,
        ) -> Result<Tally> {
            if let Some(base) = &self.base {
                worktree_tally_at(&self.copy, base, PATH_LIMIT).await
            } else {
                let projects = Projects::new(caller.resources().store.database.clone());
                plain_tally_with_paths(
                    &projects,
                    caller.principal().user_id(),
                    &target.project_id,
                    &self.copy,
                    &self.root,
                    PATH_LIMIT,
                )
                .await
            }
            .map(|tally| tally.unwrap_or_else(|| Tally::with_path_limit(PATH_LIMIT)))
        }

        async fn verify(
            &self,
            caller: &AuthenticatedCaller,
            target: &BotChangeTarget,
        ) -> Result<()> {
            let now = Self::open(caller, target).await?;
            ensure!(
                now.root == self.root
                    && now.copy == self.copy
                    && now.base == self.base
                    && self.directory.same_directory(&now.directory)?
                    && self.checkout.same_directory(&now.checkout)?,
                ChangeUnavailable("The project or copy changed. Review it again.")
            );
            Ok(())
        }
    }

    fn require_target(target: &BotChangeTarget) -> Result<()> {
        ensure!(
            [&target.bot_id, &target.project_id]
                .into_iter()
                .all(|id| !id.is_empty() && id.len() <= 256),
            ChangeUnavailable("Choose a bot copy to review."),
        );
        Ok(())
    }

    pub async fn review(
        caller: &AuthenticatedCaller,
        target: BotChangeTarget,
    ) -> Result<BotChangeReview> {
        require_target(&target)?;
        let _copy = copies::try_lock_copy(&target.project_id, &target.bot_id).ok_or(
            ChangeUnavailable("The copy is busy. Try again when it is idle."),
        )?;
        time::timeout(REVIEW_TIMEOUT, async {
            let opened = Opened::open(caller, &target).await?;
            let tally = opened.scan(caller, &target).await?;
            opened.verify(caller, &target).await?;
            Ok(BotChangeReview {
                revision: revision(tally.revision, &target.bot_id, &target.project_id)?,
                files: tally.files,
                truncated: tally.files as usize > tally.paths.len(),
                paths: tally.paths,
            })
        })
        .await?
    }

    pub async fn review_file(
        caller: &AuthenticatedCaller,
        request: BotChangeFileRequest,
    ) -> Result<BotChangeFile> {
        let BotChangeFileRequest {
            target,
            revision: expected,
            path,
        } = request;
        require_target(&target)?;
        ensure!(
            valid_path(&path)
                && expected.len() == 64
                && expected.bytes().all(|byte| byte.is_ascii_hexdigit()),
            ChangeUnavailable("Choose a file from the copy review.")
        );
        let _copy = copies::try_lock_copy(&target.project_id, &target.bot_id).ok_or(
            ChangeUnavailable("The copy is busy. Try again when it is idle."),
        )?;
        time::timeout(REVIEW_TIMEOUT, async {
            let opened = Opened::open(caller, &target).await?;
            let tally = opened.scan(caller, &target).await?;
            ensure!(
                revision(tally.revision, &target.bot_id, &target.project_id)? == expected,
                ChangeUnavailable("The copy changed. Review it again.")
            );
            ensure!(
                tally.paths.iter().any(|name| name == &path),
                ChangeUnavailable("This file is not in the copy review.")
            );
            let relative = Path::new(&path);
            let data = tokio::fs::canonicalize(&caller.resources().data_dir).await?;
            ensure!(
                !opened.root.join(relative).starts_with(&data),
                ChangeUnavailable("This path is not available in the copy review.")
            );
            let after = file_side(opened.checkout.copy_entry(relative, None)?).await?;
            let before = if let Some(base) = &opened.base {
                git_side(&opened.root, base, &path).await?
            } else {
                let directory = Projects::new(caller.resources().store.database.clone())
                    .open_frozen(caller.principal().user_id(), &target.project_id)
                    .await?;
                ensure!(
                    opened.directory.same_directory(&directory)?,
                    "Project directory changed."
                );
                let live = copies::protected_source(&opened.root, directory, data).await?;
                file_side(live.0.copy_entry(relative, Some(&live.1))?).await?
            };
            opened.verify(caller, &target).await?;
            Ok(BotChangeFile {
                path,
                before,
                after,
            })
        })
        .await?
    }

    async fn file_side(entry: Option<CopyEntry>) -> Result<Side> {
        match entry {
            None => Ok(Side::Missing),
            Some(CopyEntry::File(file)) => {
                let mut contents = Vec::new();
                tokio::fs::File::from_std(file)
                    .take(TEXT_LIMIT as u64 + 1)
                    .read_to_end(&mut contents)
                    .await?;
                Ok(text_side(contents))
            }
            Some(_) => Ok(Side::Unavailable),
        }
    }

    async fn git_side(root: &Path, base: &str, path: &str) -> Result<Side> {
        let mut args = READ_GIT_OPTIONS.to_vec();
        args.extend([
            "--no-replace-objects",
            "--literal-pathspecs",
            "ls-tree",
            "-r",
            "-z",
            base,
            "--",
            path,
        ]);
        let entry = copies::git_bytes(root, &args).await?;
        if entry.is_empty() {
            return Ok(Side::Missing);
        }
        let mut fields = entry
            .strip_suffix(&[0])
            .context("Invalid Git tree record.")?
            .splitn(2, |byte| *byte == b'\t');
        let entry = fields.next().context("Invalid Git tree record.")?;
        ensure!(
            fields.next() == Some(path.as_bytes()),
            "Git tree record did not name the reviewed path."
        );
        let mut meta = std::str::from_utf8(entry)?.split_whitespace();
        if !matches!(meta.next(), Some("100644" | "100755")) || meta.next() != Some("blob") {
            return Ok(Side::Unavailable);
        }
        let blob = meta.next().context("Git blob identity is missing.")?;
        ensure!(
            matches!(blob.len(), 40 | 64) && blob.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid Git blob identity."
        );
        let mut args = READ_GIT_OPTIONS.to_vec();
        args.extend(["--no-replace-objects", "cat-file", "-s", blob]);
        let size: usize = copies::git(root, &args).await?.trim().parse()?;
        if size > TEXT_LIMIT {
            return Ok(Side::Unavailable);
        }
        let mut args = READ_GIT_OPTIONS.to_vec();
        args.extend(["--no-replace-objects", "cat-file", "blob", blob]);
        Ok(text_side(copies::git_bytes(root, &args).await?))
    }

    fn text_side(bytes: Vec<u8>) -> Side {
        if bytes.len() > TEXT_LIMIT || bytes.contains(&0) {
            return Side::Unavailable;
        }
        String::from_utf8(bytes).map_or(Side::Unavailable, Side::Text)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[tokio::test]
        async fn plain_copy_review_returns_both_sides_and_rejects_a_stale_revision() {
            use crate::bots::projects_tests::{Fixture, OWNER};
            use kanto_contracts::bots::{BotProjects, ProjectGrant};

            let f = Fixture::new().await;
            let folder = f.folder("review", false);
            let project = f.register(&folder).await;
            let bot = f
                .save_bot(BotProjects::chosen(vec![ProjectGrant::new(
                    project.id.clone(),
                )]))
                .await;
            let directory = Projects::new(f.database.clone())
                .open_frozen(OWNER, &project.id)
                .await
                .unwrap();
            let copy = copies::create(&f.data_dir(), &bot, &project, directory)
                .await
                .unwrap();
            let (device, inode) = Directory::at(&copy).unwrap().file_identity().unwrap();
            crate::storage::db::queries::bots::save_copy(
                &f.database,
                OWNER,
                &bot.id,
                &project.id,
                (
                    copy.to_str().unwrap(),
                    &device.to_string(),
                    &inode.to_string(),
                ),
            )
            .await
            .unwrap();
            std::fs::write(copy.join("README.md"), "edited\n").unwrap();
            std::fs::remove_file(copy.join("src/main.rs")).unwrap();
            std::fs::write(copy.join("new.txt"), "").unwrap();
            let session = f
                .resources
                .store
                .identity()
                .issue_session(OWNER, crate::storage::unix_timestamp().unwrap() as i64)
                .await
                .unwrap();
            let caller = AuthenticatedCaller::from_session(f.resources.clone(), session.token)
                .await
                .unwrap();
            let target = BotChangeTarget {
                bot_id: bot.id,
                project_id: project.id,
            };
            let listing = review(&caller, target.clone()).await.unwrap();
            assert_eq!(listing.files, 3);
            assert!(!listing.truncated);
            for (path, before, after) in [
                (
                    "README.md",
                    Side::Text("hello\n".into()),
                    Side::Text("edited\n".into()),
                ),
                (
                    "src/main.rs",
                    Side::Text("fn main() {}\n".into()),
                    Side::Missing,
                ),
                ("new.txt", Side::Missing, Side::Text(String::new())),
            ] {
                let result = review_file(
                    &caller,
                    BotChangeFileRequest {
                        target: target.clone(),
                        revision: listing.revision.clone(),
                        path: path.into(),
                    },
                )
                .await
                .unwrap();
                assert_eq!((result.before, result.after), (before, after));
            }
            std::fs::write(copy.join("README.md"), "further edit\nmore\n").unwrap();
            assert!(review_file(
                &caller,
                BotChangeFileRequest {
                    target,
                    revision: listing.revision,
                    path: "README.md".into(),
                }
            )
            .await
            .is_err());
        }

        #[test]
        fn review_paths_and_binary_sides_are_not_arbitrary_host_reads() {
            for path in ["/etc/passwd", "../note", "a//b", "a/.GiT/config"] {
                assert!(!valid_path(path), "{path}");
            }
            assert!(valid_path("src/[example].rs"));
            assert_eq!(text_side(vec![]), Side::Text(String::new()));
            assert_eq!(text_side(vec![0]), Side::Unavailable);
            assert_eq!(text_side(vec![b'a'; TEXT_LIMIT + 1]), Side::Unavailable);
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::{review, review_file};

#[cfg(not(target_os = "linux"))]
pub async fn review(
    _caller: &crate::identity::caller::AuthenticatedCaller,
    _target: BotChangeTarget,
) -> anyhow::Result<BotChangeReview> {
    anyhow::bail!("Bot copy review is not available on this platform.")
}

#[cfg(not(target_os = "linux"))]
pub async fn review_file(
    _caller: &crate::identity::caller::AuthenticatedCaller,
    _request: BotChangeFileRequest,
) -> anyhow::Result<BotChangeFile> {
    anyhow::bail!("Bot copy review is not available on this platform.")
}

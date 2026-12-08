use super::Directory;
use anyhow::{ensure, Context, Result};
use globset::{GlobBuilder, GlobMatcher};
use regex::RegexBuilder;
use rustix::fs::{self, FileType, Mode, OFlags};
use std::{
    ffi::{CString, OsStr},
    fs::File,
    io::Read,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

const MAX_WALK_FILES: usize = 20_000;
const SEARCH_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);
const MAX_SEARCH_BYTES: u64 = 32 * 1024 * 1024;
const MAX_SEARCH_FILE_BYTES: u64 = 1024 * 1024;
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_WALK_DEPTH: usize = 64;
const MAX_EXCERPT_CHARS: usize = 500;

impl Directory {
    pub fn find_files(
        &self,
        request: &kanto_contracts::tools::project::FindFiles,
    ) -> Result<String> {
        ensure!(
            !request.pattern.is_empty() && request.pattern.len() <= 1024,
            "pattern must be 1–1024 bytes."
        );
        ensure!(
            (1..=2000).contains(&request.max_results),
            "max_results must be 1–2000."
        );
        let depth = match request.max_depth {
            Some(0) => anyhow::bail!("max_depth must be at least 1."),
            Some(depth) if depth <= MAX_WALK_DEPTH as u32 => Some(depth as usize),
            _ => None,
        };
        let matcher = glob(&request.pattern)?;
        let (root, base) = self.search_root(&request.path, None)?;
        let mut walk = Walk::new(depth);
        let mut output_bytes = 0;
        let mut matches = Vec::new();
        let mut visit = |path: &Path, file: Option<&File>| {
            if let Some(file) = file {
                self.guard_file(file)?;
            }
            if glob_matches(&matcher, relative_to_base(path, &base)) {
                let mut path = path.to_string_lossy().into_owned();
                if file.is_none() {
                    path.push('/');
                }
                if output_bytes + path.len() + 1 > MAX_OUTPUT_BYTES {
                    return Ok(true);
                }
                output_bytes += path.len() + 1;
                matches.push(path);
            }
            Ok(matches.len() >= request.max_results as usize)
        };
        let stopped = match root {
            SearchRoot::Directory(dir) => walk.files(self, &dir, &base, 0, None, &mut visit)?,
            SearchRoot::File(file) => visit(&base, Some(&file))?,
            SearchRoot::ExcludedFile => false,
        };
        let mut output = if matches.is_empty() {
            format!(
                "No files matched {:?} under {}.",
                request.pattern, request.path
            )
        } else {
            matches.join("\n")
        };
        if stopped || walk.incomplete {
            output.push_str("\n[Search incomplete; unsafe/non-UTF-8 names, unreadable entries or scan limits may omit results. Narrow path or pattern.]");
        }
        Ok(output)
    }

    pub fn search_files(
        &self,
        request: &kanto_contracts::tools::project::SearchFiles,
    ) -> Result<String> {
        ensure!(
            !request.pattern.is_empty() && request.pattern.len() <= 1024,
            "pattern must be 1–1024 bytes."
        );
        ensure!(
            (1..=1000).contains(&request.max_results),
            "max_results must be 1–1000."
        );
        ensure!(
            request
                .include
                .as_ref()
                .is_none_or(|pattern| pattern.len() <= 1024),
            "include must not exceed 1024 bytes."
        );
        let expression = RegexBuilder::new(&request.pattern)
            .case_insensitive(request.case_insensitive)
            .size_limit(1024 * 1024)
            .build()
            .context("Invalid search regex")?;
        let include = request.include.as_deref().map(glob).transpose()?;
        let (root, base) = self.search_root(&request.path, include.as_ref())?;
        let mut walk = Walk::new(None);
        let explicit_file = matches!(&root, SearchRoot::File(_));
        let included = |path: &Path| {
            include
                .as_ref()
                .is_none_or(|matcher| glob_matches(matcher, relative_to_base(path, &base)))
        };
        let mut skipped_large = false;
        let mut skipped_binary = false;
        let mut scanned = 0_u64;
        let mut output_bytes = 0;
        let mut matches = Vec::new();
        let mut visit = |path: &Path, file: Option<&File>| {
            let Some(file) = file else {
                return Ok(false);
            };
            self.guard_file(file)?;
            let bytes = file.metadata()?.len();
            if bytes > MAX_SEARCH_FILE_BYTES {
                ensure!(!explicit_file, "File exceeds the 1 MiB search limit. Search a smaller file or use file_read pages.");
                skipped_large = true;
                return Ok(false);
            }
            if scanned.saturating_add(bytes) > MAX_SEARCH_BYTES {
                return Ok(true);
            }
            scanned += bytes;
            let mut content = Vec::with_capacity(bytes as usize);
            file.try_clone()?.take(bytes).read_to_end(&mut content)?;
            let Some(content) = std::str::from_utf8(&content)
                .ok()
                .filter(|text| !text.as_bytes().contains(&0))
            else {
                ensure!(
                    !explicit_file,
                    "File is not UTF-8 text or contains NUL bytes."
                );
                skipped_binary = true;
                return Ok(false);
            };
            for (index, line) in content.lines().enumerate() {
                if let Some(hit) = expression.find(line) {
                    let excerpt = excerpt(line, hit.range());
                    let matched = format!("{}:{}:{excerpt}", path.display(), index + 1);
                    if output_bytes + matched.len() + 1 > MAX_OUTPUT_BYTES {
                        return Ok(true);
                    }
                    output_bytes += matched.len() + 1;
                    matches.push(matched);
                    if matches.len() >= request.max_results as usize {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        };
        let stopped = match root {
            SearchRoot::Directory(dir) => {
                walk.files(self, &dir, &base, 0, Some(&included), &mut visit)?
            }
            SearchRoot::File(file) => visit(&base, Some(&file))?,
            SearchRoot::ExcludedFile => false,
        };
        let mut output = if matches.is_empty() {
            format!(
                "No matches for {:?} under {}.",
                request.pattern, request.path
            )
        } else {
            matches.join("\n")
        };
        if skipped_large {
            output.push_str("\n[Search incomplete: files exceeding the 1 MiB search limit were skipped. Use file_read pages to inspect them.]");
        }
        if skipped_binary {
            output.push_str("\n[Search incomplete: binary or non-UTF-8 files were skipped.]");
        }
        if stopped || walk.incomplete {
            output.push_str(
                "\n[Search incomplete; unsafe/non-UTF-8 names, unreadable entries or scan limits may omit results. Narrow path, include, or pattern.]",
            );
        }
        Ok(output)
    }

    fn search_root(
        &self,
        path: &str,
        include: Option<&GlobMatcher>,
    ) -> Result<(SearchRoot, PathBuf)> {
        let parts = Self::parts(path)?;
        let base = parts.iter().collect::<PathBuf>();
        let Some((&name, parents)) = parts.split_last() else {
            return Ok((SearchRoot::Directory(self.directory(&parts, None)?), base));
        };
        let parent = self.directory(parents, None)?;
        let stat = fs::statat(&parent, name, fs::AtFlags::SYMLINK_NOFOLLOW)?;
        let root = match FileType::from_raw_mode(stat.st_mode) {
            FileType::Directory => {
                self.guard_directory(&parent)?;
                let dir = File::from(fs::openat(
                    &parent,
                    name,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )?);
                self.guard_directory(&dir)?;
                SearchRoot::Directory(dir)
            }
            FileType::RegularFile => {
                if include.is_some_and(|matcher| !glob_matches(matcher, &base)) {
                    self.guard_entry(&parent, name)?;
                    SearchRoot::ExcludedFile
                } else {
                    SearchRoot::File(self.open_read_at(&parent, name)?)
                }
            }
            _ => anyhow::bail!("Only regular files or directories can be searched."),
        };
        Ok((root, base))
    }
}

enum SearchRoot {
    Directory(File),
    File(File),
    ExcludedFile,
}

fn relative_to_base<'a>(path: &'a Path, base: &Path) -> &'a Path {
    path.strip_prefix(base)
        .ok()
        .filter(|relative| !relative.as_os_str().is_empty())
        .unwrap_or(path)
}

fn glob_matches(matcher: &GlobMatcher, path: &Path) -> bool {
    matcher.is_match(path) || path.file_name().is_some_and(|name| matcher.is_match(name))
}

fn glob(pattern: &str) -> Result<GlobMatcher> {
    Ok(GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .context("Invalid glob pattern")?
        .compile_matcher())
}

fn excerpt(line: &str, hit: std::ops::Range<usize>) -> &str {
    let prefix_end = line
        .char_indices()
        .nth(MAX_EXCERPT_CHARS)
        .map_or(line.len(), |(index, _)| index);
    if hit.end <= prefix_end {
        return &line[..prefix_end];
    }
    let hit_chars = line[hit.clone()].chars().take(MAX_EXCERPT_CHARS).count();
    let before = if hit_chars == 0 {
        MAX_EXCERPT_CHARS
    } else {
        (MAX_EXCERPT_CHARS - hit_chars) / 2
    };
    let start = if before == 0 {
        hit.start
    } else {
        line[..hit.start]
            .char_indices()
            .rev()
            .nth(before - 1)
            .map_or(0, |(index, _)| index)
    };
    let end = line[start..]
        .char_indices()
        .nth(MAX_EXCERPT_CHARS)
        .map_or(line.len(), |(index, _)| start + index);
    &line[start..end]
}

struct Walk {
    depth: Option<usize>,
    seen: usize,
    deadline: std::time::Instant,
    incomplete: bool,
}

impl Walk {
    fn new(depth: Option<usize>) -> Self {
        Self {
            depth,
            seen: 0,
            deadline: std::time::Instant::now() + SEARCH_DEADLINE,
            incomplete: false,
        }
    }

    fn entries(&mut self, directory: &Directory, dir: &File) -> Result<Vec<(CString, FileType)>> {
        directory.guard_directory(dir)?;
        let mut entries = Vec::new();
        for entry in fs::Dir::read_from(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            if name.to_bytes() == b"." || name.to_bytes() == b".." {
                continue;
            }
            if self.seen >= MAX_WALK_FILES || std::time::Instant::now() >= self.deadline {
                self.incomplete = true;
                break;
            }
            self.seen += 1;
            let kind = if entry.file_type() == FileType::Unknown {
                let stat = fs::statat(dir, name, fs::AtFlags::SYMLINK_NOFOLLOW)?;
                FileType::from_raw_mode(stat.st_mode)
            } else {
                entry.file_type()
            };
            entries.push((name.to_owned(), kind));
        }
        entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        Ok(entries)
    }

    /// With a file filter, visit only matching regular files. Otherwise visit
    /// files and directories (with no file handle for directories).
    fn files(
        &mut self,
        directory: &Directory,
        dir: &File,
        base: &Path,
        depth: usize,
        include: Option<&dyn Fn(&Path) -> bool>,
        visit: &mut impl FnMut(&Path, Option<&File>) -> Result<bool>,
    ) -> Result<bool> {
        for (name, kind) in self.entries(directory, dir)? {
            if std::time::Instant::now() >= self.deadline {
                return Ok(true);
            }
            let Ok(display) = name.to_str() else {
                self.incomplete = true;
                continue;
            };
            let path = base.join(display);
            if include.is_some_and(|include| kind == FileType::RegularFile && !include(&path)) {
                continue;
            }
            if !kanto_contracts::projects::file_tree::valid_name(display)
                || Directory::parts(path.to_str().unwrap()).is_err()
            {
                self.incomplete = true;
                continue;
            }
            directory.guard_entry(dir, OsStr::from_bytes(name.as_bytes()))?;
            if kind == FileType::Directory {
                if matches!(
                    display,
                    ".git"
                        | ".venv"
                        | "node_modules"
                        | "target"
                        | "__pycache__"
                        | ".cache"
                        | ".next"
                ) {
                    continue;
                }
                if include.is_none() && visit(&path, None)? {
                    return Ok(true);
                }
                if self.depth.is_some_and(|limit| depth + 1 >= limit) {
                    continue;
                }
                if depth + 1 >= MAX_WALK_DEPTH || self.seen >= MAX_WALK_FILES {
                    self.incomplete = true;
                    continue;
                }
                let Ok(child) = fs::openat(
                    dir,
                    name.as_c_str(),
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                ) else {
                    self.incomplete = true;
                    continue;
                };
                if self.files(
                    directory,
                    &File::from(child),
                    &path,
                    depth + 1,
                    include,
                    visit,
                )? {
                    return Ok(true);
                }
            } else if kind == FileType::RegularFile {
                let file = match directory.open_read_at(dir, OsStr::from_bytes(name.as_bytes())) {
                    Ok(file) => file,
                    Err(_) if directory.1.is_none() => {
                        self.incomplete = true;
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                if visit(&path, Some(&file))? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_searches_report_byte_cutoffs_and_explicit_oversize() {
        let root =
            std::env::temp_dir().join(format!("kanto-search-empty-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let directory = Directory::at(&root).unwrap();
        let request = kanto_contracts::tools::project::SearchFiles {
            path: ".".into(),
            pattern: "needle".into(),
            include: None,
            case_insensitive: false,
            max_results: 100,
        };
        for i in 0..33 {
            std::fs::write(
                root.join(format!("{i:02}.txt")),
                vec![b'x'; MAX_SEARCH_FILE_BYTES as usize],
            )
            .unwrap();
        }
        std::fs::write(root.join("99.txt"), b"needle").unwrap();
        let result = directory.search_files(&request).unwrap();
        assert!(
            result.contains("No matches") && result.contains("Search incomplete"),
            "{result}"
        );
        std::fs::write(
            root.join("big.txt"),
            vec![b'x'; MAX_SEARCH_FILE_BYTES as usize + 1],
        )
        .unwrap();
        let error = directory
            .search_files(&kanto_contracts::tools::project::SearchFiles {
                path: "big.txt".into(),
                ..request.clone()
            })
            .unwrap_err();
        assert!(error.to_string().contains("1 MiB search limit"));
        let result = directory
            .search_files(&kanto_contracts::tools::project::SearchFiles {
                include: Some("big.txt".into()),
                ..request
            })
            .unwrap();
        assert!(result.contains("Search incomplete"), "{result}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unrepresentable_names_never_alias_actionable_paths() {
        use std::os::unix::ffi::OsStringExt;
        let root =
            std::env::temp_dir().join(format!("kanto-search-names-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        if let Err(error) = std::fs::write(
            root.join(std::ffi::OsString::from_vec(b"bad\xff.rs".to_vec())),
            "invalid needle",
        ) {
            // Some mounted builder filesystems reject raw byte names outright.
            assert_eq!(error.raw_os_error(), Some(84), "{error}");
            std::fs::remove_dir_all(root).unwrap();
            eprintln!("Filesystem rejects non-UTF-8 names; collision scenario unavailable.");
            return;
        }
        std::fs::write(root.join("bad�.rs"), "valid haystack").unwrap();
        let directory = Directory::at(&root).unwrap();
        let request = kanto_contracts::tools::project::SearchFiles {
            path: ".".into(),
            pattern: "needle".into(),
            include: None,
            max_results: 10,
            case_insensitive: false,
        };
        let output = directory.search_files(&request).unwrap();
        assert!(
            output.contains("Search incomplete") && output.contains("non-UTF-8"),
            "{output}"
        );
        assert!(!output.contains("bad�.rs:"), "{output}");
        let output = directory
            .search_files(&kanto_contracts::tools::project::SearchFiles {
                pattern: "haystack".into(),
                ..request
            })
            .unwrap();
        assert!(output.contains("bad�.rs:1:valid haystack"), "{output}");
        let output = directory
            .find_files(&kanto_contracts::tools::project::FindFiles {
                path: ".".into(),
                pattern: "*".into(),
                max_results: 10,
                max_depth: None,
            })
            .unwrap();
        assert_eq!(output.matches("bad�.rs").count(), 1, "{output}");
        assert!(output.contains("Search incomplete"));
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        let output = directory
            .find_files(&kanto_contracts::tools::project::FindFiles {
                path: ".".into(),
                pattern: "missing".into(),
                max_results: 1,
                max_depth: Some(1),
            })
            .unwrap();
        assert!(output.contains("Search incomplete"), "{output}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn enumeration_bounds_wide_directories_and_directory_only_trees() {
        let root =
            std::env::temp_dir().join(format!("kanto-search-budget-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("a/b/c")).unwrap();
        std::fs::create_dir(root.join("d")).unwrap();
        std::fs::create_dir(root.join("e")).unwrap();
        let directory = Directory::at(&root).unwrap();
        let mut walk = Walk::new(None);
        walk.seen = MAX_WALK_FILES - 2;
        assert_eq!(walk.entries(&directory, &directory.0).unwrap().len(), 2);
        assert!(walk.incomplete);
        assert_eq!(walk.seen, MAX_WALK_FILES);

        let mut walk = Walk::new(None);
        walk.seen = MAX_WALK_FILES - 4;
        let mut visited = Vec::new();
        walk.files(
            &directory,
            &directory.0,
            Path::new(""),
            0,
            None,
            &mut |path, _| {
                visited.push(path.to_owned());
                Ok(false)
            },
        )
        .unwrap();
        assert!(visited.iter().any(|path| path == Path::new("a/b")));
        assert!(!visited.iter().any(|path| path == Path::new("a/b/c")));
        assert!(walk.incomplete);
        assert_eq!(walk.seen, MAX_WALK_FILES);

        let mut walk = Walk::new(None);
        walk.deadline = std::time::Instant::now();
        assert!(walk.entries(&directory, &directory.0).unwrap().is_empty());
        assert!(walk.incomplete);
        assert_eq!(walk.seen, 0);
        std::fs::remove_dir_all(root).unwrap();
    }
}

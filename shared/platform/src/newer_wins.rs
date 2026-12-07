//! Newer wins, the Steam runtime's rule: a library that both our programs and the
//! system's GPU driver load into one process ships in `lib/newer-wins/`, named by
//! its soname, and every start uses whichever copy is newer, ours or the system's. A
//! process holds one copy of each library: a driver built against a newer libstdc++ or
//! libdrm fails on an older one, and our programs fail on an older system copy.
//!
//! The system's copy is the one the loader would take without us: the first entry of
//! this machine in /etc/ld.so.cache, else the loader's trusted folders in its order, else
//! NixOS's driver folder. Newer means it has more: a copy whose defined dynamic symbols
//! (`name@version`) include all of the other's is at least as new. When neither
//! includes the other, the numbers after `.so.` in the real file names decide, and
//! a tie stays with the system's copy, the one its driver was built with. A library the
//! system lacks is ours. Libraries of one source package go together (GROUPS): the
//! system's copies only when the system's wins for each of them.
//!
//! A choice is used as a folder of links, one per soname to the copy chosen, first on
//! LD_LIBRARY_PATH (`Choice::link`). No RUNPATH names `lib/newer-wins/`, so a
//! program started without the folder gets the system's copies.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs::File;
use std::io::Read as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, FileExt as _};
use std::path::{Path, PathBuf};

/// Libraries from one source package, used from the same side: libva-drm must match
/// libva, and libxcb-shm and libxcb-render must match libxcb.
const GROUPS: &[&[&str]] = &[
    &["libstdc++.so.6", "libgcc_s.so.1"],
    &["libva.so.2", "libva-drm.so.2"],
    &[
        "libwayland-client.so.0",
        "libwayland-cursor.so.0",
        "libwayland-egl.so.1",
    ],
    &["libxcb.so.1", "libxcb-render.so.0", "libxcb-shm.so.0"],
    &["libX11.so.6", "libX11-xcb.so.1"],
    &["libbsd.so.0", "libmd.so.0"],
    &["libgcrypt.so.20", "libgpg-error.so.0"],
];

const LD_SO_CACHE: &str = "/etc/ld.so.cache";
/// The cache's largest believable size.
const MAX_CACHE: u64 = 64 * 1024 * 1024;
/// A symbol or string table's largest believable size.
const MAX_SECTION: u64 = 64 * 1024 * 1024;
/// NixOS has no cache entries for the driver's libraries; its own copies are here.
const NIXOS_DRIVERS: &str = "/run/opengl-driver/lib";

/// This machine's ELF number, its cache entries' flags (FLAG_ELF_LIBC6 with the
/// machine's 64-bit flag) and the loader's trusted folders in its order.
#[cfg(target_arch = "x86_64")]
pub(crate) const MACHINE: u16 = 62;
#[cfg(target_arch = "x86_64")]
const CACHE_FLAGS: i32 = 0x0303;
#[cfg(target_arch = "x86_64")]
const TRUSTED: &[&str] = &[
    "/lib/x86_64-linux-gnu",
    "/usr/lib/x86_64-linux-gnu",
    "/lib64",
    "/usr/lib64",
    "/lib",
    "/usr/lib",
];
#[cfg(target_arch = "aarch64")]
pub(crate) const MACHINE: u16 = 183;
#[cfg(target_arch = "aarch64")]
const CACHE_FLAGS: i32 = 0x0a03;
#[cfg(target_arch = "aarch64")]
const TRUSTED: &[&str] = &[
    "/lib/aarch64-linux-gnu",
    "/usr/lib/aarch64-linux-gnu",
    "/lib64",
    "/usr/lib64",
    "/lib",
    "/usr/lib",
];
/// Kanto packages only these two; elsewhere no system copy is ever found.
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
pub(crate) const MACHINE: u16 = u16::MAX;
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
const CACHE_FLAGS: i32 = -1;
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
const TRUSTED: &[&str] = &[];

/// Set in a program `restart_with_newer` started again, with LD_LIBRARY_PATH as it was.
const RESTARTED: &str = "KANTO_NEWER_WINS_RESTARTED";
const LIBRARY_PATH_BEFORE: &str = "KANTO_NEWER_WINS_LIBRARY_PATH";

/// Whose copy of a library is used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Used {
    Ours,
    System,
}

/// What is used for one soname, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub soname: String,
    pub used: Used,
    /// Our copy, in the package's `lib/newer-wins/`.
    pub ours: PathBuf,
    /// The system's copy, where the loader would find it.
    pub system: Option<PathBuf>,
    pub why: &'static str,
    /// Our copy is a library for this machine.
    usable: bool,
}

impl Decision {
    /// The copy to link, if any: none when ours is unusable and the system has none.
    pub fn file(&self) -> Option<&Path> {
        match self.used {
            Used::Ours => Some(&self.ours),
            Used::System => self.system.as_deref(),
        }
    }

    /// Ours is used over a copy the system has, which is worth a line in the log.
    pub fn replaces_system(&self) -> bool {
        self.used == Used::Ours && self.system.is_some()
    }
}

impl std::fmt::Display for Decision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let side = match self.used {
            Used::Ours => "ours",
            Used::System => "the system's",
        };
        write!(
            f,
            "{}: {side}, {} (ours {}",
            self.soname,
            self.why,
            self.ours.display()
        )?;
        match &self.system {
            Some(system) => write!(f, ", the system's {})", system.display()),
            None => write!(f, ", the system has none)"),
        }
    }
}

/// The decisions for one package folder, by soname.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    pub decisions: Vec<Decision>,
}

impl Choice {
    /// Makes `folder`, private and new, with one link per soname to the copy chosen.
    pub fn link(&self, folder: &Path) -> std::io::Result<()> {
        std::fs::DirBuilder::new().mode(0o700).create(folder)?;
        for decision in &self.decisions {
            if let Some(file) = decision.file() {
                std::os::unix::fs::symlink(file, folder.join(&decision.soname))?;
            }
        }
        Ok(())
    }

    /// Whether any of our copies is used; when none is, the loader finds the same copies
    /// without the links.
    pub fn uses_ours(&self) -> bool {
        self.decisions
            .iter()
            .any(|decision| decision.used == Used::Ours)
    }
}

/// The choice for each library in `folder` (a package's `lib/newer-wins/`); a copy
/// inside `package` is never taken for the system's. No folder, no decisions.
pub fn choose(folder: &Path, package: &Path) -> Choice {
    choose_in(folder, package, &System::load())
}

fn choose_in(folder: &Path, package: &Path, system: &System) -> Choice {
    let package = std::fs::canonicalize(package).unwrap_or_else(|_| package.to_owned());
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Choice::default();
    };
    let mut decisions: Vec<Decision> = entries
        .flatten()
        .filter_map(|entry| {
            let soname = entry.file_name().into_string().ok()?;
            Some(decide(soname, entry.path(), system, &package))
        })
        .collect();
    decisions.sort_by(|a, b| a.soname.cmp(&b.soname));
    for group in GROUPS {
        let member = |decision: &Decision| group.contains(&decision.soname.as_str());
        if !decisions
            .iter()
            .any(|decision| member(decision) && decision.used == Used::Ours)
        {
            continue;
        }
        for decision in &mut decisions {
            if member(decision) && decision.usable && decision.used == Used::System {
                decision.used = Used::Ours;
                decision.why = "with the rest of its group";
            }
        }
    }
    Choice { decisions }
}

fn decide(soname: String, ours: PathBuf, system: &System, package: &Path) -> Decision {
    let mine = Library::read(&ours);
    let found = system.copy(&soname, package);
    let (used, why) = match (&mine, &found) {
        (None, _) => (Used::System, "ours is not a library for this machine"),
        (Some(_), None) => (Used::Ours, "the system has none"),
        (Some(mine), Some((_, theirs))) => compare(mine, theirs),
    };
    Decision {
        soname,
        used,
        ours,
        system: found.map(|(path, _)| path),
        why,
        usable: mine.is_some(),
    }
}

fn compare(ours: &Library, system: &Library) -> (Used, &'static str) {
    if let (Some(ours), Some(system)) = (&ours.symbols, &system.symbols) {
        if ours.is_subset(system) {
            return (Used::System, "the system's has every symbol ours has");
        }
        if system.is_subset(ours) {
            return (
                Used::Ours,
                "ours has every symbol the system's has, and more",
            );
        }
    }
    match (&ours.version, &system.version) {
        (Some(ours), Some(system)) if ours > system => (Used::Ours, "by file version"),
        (Some(_), Some(_)) => (Used::System, "by file version"),
        _ => (Used::System, "the versions cannot be told apart"),
    }
}

/// Where the loader looks for the system's libraries.
pub(crate) struct System {
    /// The cache's entries for this machine, soname and path, in its order.
    pub(crate) cache: Vec<(String, PathBuf)>,
    /// Then these folders, in order.
    pub(crate) folders: Vec<PathBuf>,
}

impl System {
    pub(crate) fn load() -> Self {
        let mut bytes = Vec::new();
        let cache = File::open(LD_SO_CACHE)
            .and_then(|file| file.take(MAX_CACHE).read_to_end(&mut bytes))
            .map(|_| parse_cache(&bytes, CACHE_FLAGS))
            .unwrap_or_default();
        let folders = TRUSTED
            .iter()
            .chain(&[NIXOS_DRIVERS])
            .map(PathBuf::from)
            .collect();
        Self { cache, folders }
    }

    /// The system's copy of `soname`: the loader's first candidate that is a library for
    /// this machine and not inside `package`.
    pub(crate) fn copy(&self, soname: &str, package: &Path) -> Option<(PathBuf, Library)> {
        let cached = self
            .cache
            .iter()
            .filter(|(key, _)| key == soname)
            .map(|(_, path)| path.clone());
        let trusted = self.folders.iter().map(|folder| folder.join(soname));
        cached.chain(trusted).find_map(|path| {
            let real = std::fs::canonicalize(&path).ok()?;
            if real.starts_with(package) {
                return None;
            }
            Some((path, Library::read(&real)?))
        })
    }
}

/// The entries of an ld.so.cache for `flags`, in order. glibc 2.32 and later write the
/// new format alone; older ones put the old format first (`ldconfig -c compat`).
/// String offsets count from the start of the new format's header.
fn parse_cache(bytes: &[u8], flags: i32) -> Vec<(String, PathBuf)> {
    const OLD: &[u8] = b"ld.so-1.7.0";
    const NEW: &[u8] = b"glibc-ld.so.cache1.1";
    const HEADER: usize = 48;
    const ENTRY: usize = 24;
    let start = if bytes.starts_with(OLD) {
        // The old header (magic, padding, count) and its 12-byte entries, then the new
        // format at the next 8-byte boundary.
        let Some(end) = u32_at(bytes, 12)
            .and_then(|count| (count as usize).checked_mul(12))
            .and_then(|size| size.checked_add(16 + 7))
        else {
            return Vec::new();
        };
        end & !7
    } else {
        0
    };
    let Some(cache) = bytes.get(start..).filter(|cache| cache.starts_with(NEW)) else {
        return Vec::new();
    };
    let count = u32_at(cache, 20).unwrap_or(0) as usize;
    let mut entries = Vec::new();
    for index in 0..count {
        let at = HEADER + index * ENTRY;
        let (Some(entry_flags), Some(key), Some(value)) = (
            u32_at(cache, at),
            u32_at(cache, at + 4),
            u32_at(cache, at + 8),
        ) else {
            break;
        };
        if entry_flags as i32 != flags {
            continue;
        }
        if let (Some(key), Some(value)) =
            (text_at(cache, key as usize), text_at(cache, value as usize))
        {
            entries.push((key.to_owned(), PathBuf::from(value)));
        }
    }
    entries
}

/// What decides between two copies of a library.
pub(crate) struct Library {
    /// `name@version` of every defined global or weak function and object (`name@`
    /// unversioned); None when the file's symbol table cannot be read.
    symbols: Option<HashSet<String>>,
    /// The numbers after `.so.` in the real file name.
    version: Option<Vec<u64>>,
}

impl Library {
    /// None unless `path` is a 64-bit little-endian ELF file for this machine.
    fn read(path: &Path) -> Option<Self> {
        let file = File::open(path).ok()?;
        let mut header = [0u8; 64];
        file.read_exact_at(&mut header, 0).ok()?;
        if &header[..4] != b"\x7fELF" || header[4] != 2 || header[5] != 1 {
            return None;
        }
        if u16_at(&header, 18)? != MACHINE {
            return None;
        }
        let real = std::fs::canonicalize(path).ok()?;
        Some(Self {
            symbols: defined_symbols(&file, &header),
            version: real
                .file_name()
                .and_then(|name| file_version(&name.to_string_lossy())),
        })
    }
}

/// The numbers after `.so.` in a library's file name: 2.4.0 for libdrm.so.2.4.0.
fn file_version(name: &str) -> Option<Vec<u64>> {
    let (_, numbers) = name.split_once(".so.")?;
    numbers
        .split('.')
        .map(|number| number.parse().ok())
        .collect()
}

/// One section header's fields that matter here.
struct Section {
    kind: u32,
    offset: u64,
    size: u64,
    link: u32,
    info: u32,
}

const DYNAMIC_SYMBOLS: u32 = 11;
const SYMBOL_VERSIONS: u32 = 0x6fff_ffff;
const VERSION_DEFINITIONS: u32 = 0x6fff_fffd;

/// The defined dynamic symbols of an ELF file with `header`, from its section headers.
fn defined_symbols(file: &File, header: &[u8; 64]) -> Option<HashSet<String>> {
    let table = u64_at(header, 40)?;
    let count = u64::from(u16_at(header, 60)?);
    if table == 0 || u16_at(header, 58)? != 64 || count == 0 {
        return None;
    }
    let raw = read_at(file, table, count * 64)?;
    let sections: Vec<Section> = raw
        .chunks_exact(64)
        .map(|section| {
            Some(Section {
                kind: u32_at(section, 4)?,
                offset: u64_at(section, 24)?,
                size: u64_at(section, 32)?,
                link: u32_at(section, 40)?,
                info: u32_at(section, 44)?,
            })
        })
        .collect::<Option<_>>()?;
    let read = |section: &Section| read_at(file, section.offset, section.size);
    let symbols_section = sections.iter().find(|s| s.kind == DYNAMIC_SYMBOLS)?;
    let symbols = read(symbols_section)?;
    let strings = read(sections.get(symbols_section.link as usize)?)?;
    let versions = sections
        .iter()
        .find(|s| s.kind == SYMBOL_VERSIONS)
        .and_then(read)
        .unwrap_or_default();
    let names = sections
        .iter()
        .find(|s| s.kind == VERSION_DEFINITIONS)
        .and_then(|section| {
            let strings = read(sections.get(section.link as usize)?)?;
            Some(version_names(&read(section)?, section.info, &strings))
        })
        .unwrap_or_default();
    let mut defined = HashSet::new();
    for (index, symbol) in symbols.chunks_exact(24).enumerate().skip(1) {
        let info = symbol[4];
        let (binding, kind) = (info >> 4, info & 0xf);
        // Defined (not SHN_UNDEF), global or weak, function or object.
        if u16_at(symbol, 6)? == 0 || !matches!(binding, 1 | 2) || !matches!(kind, 1 | 2) {
            continue;
        }
        let name = text_at(&strings, u32_at(symbol, 0)? as usize)?;
        let version = u16_at(&versions, index * 2)
            .map(|version| version & 0x7fff)
            .filter(|version| *version > 1)
            .and_then(|version| names.get(&version))
            .map_or("", String::as_str);
        defined.insert(format!("{name}@{version}"));
    }
    Some(defined)
}

/// Each version definition's index and name (its first auxiliary entry).
fn version_names(definitions: &[u8], count: u32, strings: &[u8]) -> HashMap<u16, String> {
    let mut names = HashMap::new();
    let mut at = 0usize;
    for _ in 0..count.min(0xffff) {
        let (Some(index), Some(aux), Some(next)) = (
            u16_at(definitions, at + 4),
            u32_at(definitions, at + 12),
            u32_at(definitions, at + 16),
        ) else {
            break;
        };
        if let Some(name) =
            u32_at(definitions, at + aux as usize).and_then(|name| text_at(strings, name as usize))
        {
            names.insert(index, name.to_owned());
        }
        if next == 0 {
            break;
        }
        at += next as usize;
    }
    names
}

fn read_at(file: &File, offset: u64, size: u64) -> Option<Vec<u8>> {
    if size > MAX_SECTION {
        return None;
    }
    let mut data = vec![0; size as usize];
    file.read_exact_at(&mut data, offset).ok()?;
    Some(data)
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        data.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn u64_at(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        data.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

/// The text that starts at `at` and ends at the next zero byte.
fn text_at(data: &[u8], at: usize) -> Option<&str> {
    let rest = data.get(at..)?;
    let end = rest.iter().position(|byte| *byte == 0)?;
    std::str::from_utf8(&rest[..end]).ok()
}

/// For a packaged program with `lib/newer-wins/` beside it: when ours wins for any of
/// those libraries, starts the program again with links to the chosen copies first on
/// LD_LIBRARY_PATH. Call it first in `main`, before any thread starts. It returns when
/// nothing needs changing, in the restarted program (with LD_LIBRARY_PATH put back as it
/// was, so what the program starts gets the system's libraries), and when the restart
/// failed, in which case the system's copies are used and `restart_failed` says why.
pub fn restart_with_newer() -> Restart {
    let Some(package) = std::env::current_exe()
        .ok()
        .and_then(|program| Some(program.parent()?.to_owned()))
    else {
        return Restart::default();
    };
    let choice = choose(&package.join("lib/newer-wins"), &package);
    if std::env::var_os(RESTARTED).is_some() {
        match std::env::var_os(LIBRARY_PATH_BEFORE) {
            Some(before) => std::env::set_var("LD_LIBRARY_PATH", before),
            None => std::env::remove_var("LD_LIBRARY_PATH"),
        }
        std::env::remove_var(LIBRARY_PATH_BEFORE);
        std::env::remove_var(RESTARTED);
        return Restart {
            choice,
            restart_failed: None,
        };
    }
    if !choice.uses_ours() {
        return Restart {
            choice,
            restart_failed: None,
        };
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|folder| folder.is_absolute() && folder.is_dir());
    let links = match place_links(&choice, runtime.as_deref()) {
        Ok(links) => links,
        Err(error) => {
            return Restart {
                choice,
                restart_failed: Some(format!("the library links could not be made: {error}")),
            }
        }
    };
    let before = std::env::var_os("LD_LIBRARY_PATH");
    let Ok(path) = std::env::join_paths(
        std::iter::once(links).chain(before.iter().flat_map(std::env::split_paths)),
    ) else {
        return Restart {
            choice,
            restart_failed: Some("a library folder's path cannot be on LD_LIBRARY_PATH".into()),
        };
    };
    let error = restart(path, before);
    Restart {
        choice,
        restart_failed: Some(error.to_string()),
    }
}

/// The links for `choice` in the user's runtime folder, named by what they point to, so
/// every start with the same choice shares one folder and none pile up. It is made under
/// another name and renamed into place whole. Without a runtime folder, a private one of
/// this start's own in the temporary folder.
fn place_links(choice: &Choice, runtime: Option<&Path>) -> std::io::Result<PathBuf> {
    let Some(runtime) = runtime else {
        let folder = std::env::temp_dir().join(format!(
            "kanto-newer-wins-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        choice.link(&folder)?;
        return Ok(folder);
    };
    // FNV-1a over each soname and its target.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for decision in &choice.decisions {
        let Some(file) = decision.file() else {
            continue;
        };
        for byte in decision
            .soname
            .as_bytes()
            .iter()
            .chain(&[0])
            .chain(file.as_os_str().as_bytes())
            .chain(&[0])
        {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    let folder = runtime.join(format!("kanto-newer-wins-{hash:016x}"));
    if folder.is_dir() {
        return Ok(folder);
    }
    let staging = runtime.join(format!(
        ".kanto-newer-wins-{hash:016x}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&staging);
    choice.link(&staging)?;
    match std::fs::rename(&staging, &folder) {
        Ok(()) => Ok(folder),
        // Another start put the same links in place first.
        Err(_) if folder.is_dir() => {
            let _ = std::fs::remove_dir_all(&staging);
            Ok(folder)
        }
        Err(error) => {
            let _ = std::fs::remove_dir_all(&staging);
            Err(error)
        }
    }
}

/// Starts this program again in place with `path` as its library path; returns only
/// on failure.
fn restart(path: OsString, before: Option<OsString>) -> std::io::Error {
    use std::os::unix::process::CommandExt as _;
    let program = match std::env::current_exe() {
        Ok(program) => program,
        Err(error) => return error,
    };
    let mut arguments = std::env::args_os();
    let mut command = std::process::Command::new(program);
    if let Some(name) = arguments.next() {
        command.arg0(name);
    }
    command
        .args(arguments)
        .env("LD_LIBRARY_PATH", path)
        .env(RESTARTED, "");
    match before {
        Some(before) => command.env(LIBRARY_PATH_BEFORE, before),
        None => command.env_remove(LIBRARY_PATH_BEFORE),
    };
    command.exec()
}

/// What `restart_with_newer` chose, for the program's log once logging is up.
#[derive(Debug, Default)]
pub struct Restart {
    pub choice: Choice,
    pub restart_failed: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const OTHER_MACHINE: u16 = if MACHINE == 62 { 183 } else { 62 };

    fn add(strings: &mut Vec<u8>, text: &str) -> u32 {
        let at = strings.len() as u32;
        strings.extend(text.as_bytes());
        strings.push(0);
        at
    }

    fn place(file: &mut Vec<u8>, data: &[u8]) -> (u64, u64) {
        while file.len() % 8 != 0 {
            file.push(0);
        }
        let at = file.len() as u64;
        file.extend(data);
        (at, data.len() as u64)
    }

    fn section(kind: u32, (at, size): (u64, u64), link: u32, info: u32) -> Vec<u8> {
        let mut header = vec![0u8; 64];
        header[4..8].copy_from_slice(&kind.to_le_bytes());
        header[24..32].copy_from_slice(&at.to_le_bytes());
        header[32..40].copy_from_slice(&size.to_le_bytes());
        header[40..44].copy_from_slice(&link.to_le_bytes());
        header[44..48].copy_from_slice(&info.to_le_bytes());
        header
    }

    /// A minimal shared library: the ELF header, .dynstr, .dynsym, .gnu.version and
    /// .gnu.version_d, then the section headers. Each of `symbols` (`name@version`,
    /// `name@` unversioned) is a defined global function; an undefined symbol and a
    /// local one never count.
    fn library(machine: u16, symbols: &[&str]) -> Vec<u8> {
        let mut strings = vec![0u8];
        let mut versions: Vec<&str> = Vec::new();
        let mut table = vec![0u8; 24];
        let mut indexes = vec![0u8; 2];
        let mut entries: Vec<(&str, u8, u16, u16)> = Vec::new();
        for text in symbols {
            let (name, version) = text.split_once('@').unwrap();
            let index = if version.is_empty() {
                1
            } else {
                let at = match versions.iter().position(|known| *known == version) {
                    Some(at) => at,
                    None => {
                        versions.push(version);
                        versions.len() - 1
                    }
                };
                at as u16 + 2
            };
            entries.push((name, 0x12, 7, index));
        }
        entries.push(("elsewhere", 0x12, 0, 1));
        entries.push(("private", 0x01, 7, 1));
        for (name, info, section_index, version) in entries {
            let mut entry = vec![0u8; 24];
            entry[..4].copy_from_slice(&add(&mut strings, name).to_le_bytes());
            entry[4] = info;
            entry[6..8].copy_from_slice(&section_index.to_le_bytes());
            table.extend(entry);
            indexes.extend(version.to_le_bytes());
        }
        let names: Vec<u32> = std::iter::once("libself.so.1")
            .chain(versions.iter().copied())
            .map(|name| add(&mut strings, name))
            .collect();
        let mut definitions = Vec::new();
        for (index, name) in names.iter().enumerate() {
            let last = index + 1 == names.len();
            definitions.extend(1u16.to_le_bytes());
            definitions.extend(u16::from(index == 0).to_le_bytes());
            definitions.extend((index as u16 + 1).to_le_bytes());
            definitions.extend(1u16.to_le_bytes());
            definitions.extend(0u32.to_le_bytes());
            definitions.extend(20u32.to_le_bytes());
            definitions.extend((if last { 0u32 } else { 28 }).to_le_bytes());
            definitions.extend(name.to_le_bytes());
            definitions.extend(0u32.to_le_bytes());
        }
        let mut file = vec![0u8; 64];
        file[..4].copy_from_slice(b"\x7fELF");
        file[4] = 2;
        file[5] = 1;
        file[16] = 3;
        file[18..20].copy_from_slice(&machine.to_le_bytes());
        let strings_at = place(&mut file, &strings);
        let table_at = place(&mut file, &table);
        let indexes_at = place(&mut file, &indexes);
        let definitions_at = place(&mut file, &definitions);
        let sections_at = place(&mut file, &[]).0;
        file[40..48].copy_from_slice(&sections_at.to_le_bytes());
        file[58..60].copy_from_slice(&64u16.to_le_bytes());
        file[60..62].copy_from_slice(&5u16.to_le_bytes());
        file.extend(section(0, (0, 0), 0, 0));
        file.extend(section(3, strings_at, 0, 0));
        file.extend(section(DYNAMIC_SYMBOLS, table_at, 1, 1));
        file.extend(section(SYMBOL_VERSIONS, indexes_at, 2, 0));
        file.extend(section(
            VERSION_DEFINITIONS,
            definitions_at,
            1,
            names.len() as u32,
        ));
        file
    }

    /// An ld.so.cache with `entries` (flags, soname, path): the new format alone, or
    /// after an old-format part of `old` entries.
    fn cache(entries: &[(i32, &str, &str)], old: Option<u32>) -> Vec<u8> {
        let mut new = b"glibc-ld.so.cache1.1".to_vec();
        new.extend((entries.len() as u32).to_le_bytes());
        new.resize(48, 0);
        let strings_at = 48 + entries.len() * 24;
        let mut strings = Vec::new();
        for (flags, key, value) in entries {
            let key_at = (strings_at + add(&mut strings, key) as usize) as u32;
            let value_at = (strings_at + add(&mut strings, value) as usize) as u32;
            new.extend(flags.to_le_bytes());
            new.extend(key_at.to_le_bytes());
            new.extend(value_at.to_le_bytes());
            new.extend([0u8; 12]);
        }
        new.extend(strings);
        let Some(count) = old else {
            return new;
        };
        let mut file = b"ld.so-1.7.0\0".to_vec();
        file.extend(count.to_le_bytes());
        file.resize(16 + count as usize * 12, 0);
        place(&mut file, &new);
        file
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "kanto-newer-wins-{name}-{}-{:x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn set(symbols: &[&str]) -> Option<HashSet<String>> {
        Some(symbols.iter().map(|symbol| symbol.to_string()).collect())
    }

    #[test]
    fn file_versions_are_the_numbers_after_so() {
        assert_eq!(file_version("libdrm.so.2.4.0"), Some(vec![2, 4, 0]));
        assert_eq!(file_version("libffi.so.7"), Some(vec![7]));
        assert_eq!(file_version("libfoo.so"), None);
        assert_eq!(file_version("libfoo.so.1.0a"), None);
        assert!(file_version("libffi.so.7") < file_version("libffi.so.7.1.0"));
    }

    #[test]
    fn defined_symbols_are_read_with_their_versions() {
        let dir = scratch("elf");
        let path = dir.join("libva.so.2");
        let symbols = [
            "vaInitialize@VA_API_0.32.0",
            "vaExport@VA_API_1.0.0",
            "plain@",
        ];
        std::fs::write(&path, library(MACHINE, &symbols)).unwrap();
        let read = Library::read(&path).unwrap();
        assert_eq!(read.symbols, set(&symbols));
        assert_eq!(read.version, Some(vec![2]));
        // Another machine's library, a script or a cut-off file is no library here.
        std::fs::write(&path, library(OTHER_MACHINE, &["a@"])).unwrap();
        assert!(Library::read(&path).is_none());
        std::fs::write(&path, b"#!/bin/sh\n").unwrap();
        assert!(Library::read(&path).is_none());
        let mut cut = library(MACHINE, &["a@"]);
        cut.truncate(cut.len() - 10);
        std::fs::write(&path, cut).unwrap();
        assert!(Library::read(&path).unwrap().symbols.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_cache_lists_this_machines_entries_in_order() {
        let entries = [
            (
                CACHE_FLAGS,
                "libdrm.so.2",
                "/usr/lib/x86_64-linux-gnu/libdrm.so.2",
            ),
            (0x0003, "libdrm.so.2", "/usr/lib32/libdrm.so.2"),
            (CACHE_FLAGS, "libz.so.1", "/lib/libz.so.1"),
        ];
        let expected = vec![
            ("libdrm.so.2".to_owned(), PathBuf::from(entries[0].2)),
            ("libz.so.1".to_owned(), PathBuf::from(entries[2].2)),
        ];
        assert_eq!(parse_cache(&cache(&entries, None), CACHE_FLAGS), expected);
        // glibc 2.31's ldconfig writes the old format first.
        assert_eq!(
            parse_cache(&cache(&entries, Some(3)), CACHE_FLAGS),
            expected
        );
        assert_eq!(
            parse_cache(&cache(&entries, Some(4)), CACHE_FLAGS),
            expected
        );
        assert!(parse_cache(b"not a cache", CACHE_FLAGS).is_empty());
        let mut cut = cache(&entries, None);
        cut.truncate(60);
        assert!(parse_cache(&cut, CACHE_FLAGS).is_empty());
    }

    #[test]
    fn the_copy_with_more_symbols_wins_and_file_names_break_ties() {
        let library = |symbols: &[&str], version: &[u64]| Library {
            symbols: set(symbols),
            version: Some(version.to_vec()),
        };
        let old = library(&["a@V1"], &[2]);
        let new = library(&["a@V1", "b@V2"], &[2, 4, 0]);
        assert_eq!(compare(&new, &old).0, Used::Ours);
        assert_eq!(compare(&old, &new).0, Used::System);
        // As new is the system's.
        assert_eq!(compare(&new, &new).0, Used::System);
        // Neither has all of the other's: the file names decide, a tie is the system's.
        let apart = library(&["a@V1", "c@V3"], &[2, 5]);
        assert_eq!(compare(&apart, &new), (Used::Ours, "by file version"));
        assert_eq!(compare(&new, &apart), (Used::System, "by file version"));
        let unknown = Library {
            symbols: None,
            version: None,
        };
        assert_eq!(
            compare(&unknown, &old),
            (Used::System, "the versions cannot be told apart")
        );
    }

    #[test]
    fn each_library_is_taken_from_where_it_is_newer() {
        let package = scratch("package");
        let folder = package.join("lib/newer-wins");
        std::fs::create_dir_all(&folder).unwrap();
        let cached = scratch("cached");
        let trusted = scratch("trusted");
        let ship = |soname: &str, symbols: &[&str]| {
            std::fs::write(folder.join(soname), library(MACHINE, symbols)).unwrap();
        };
        let install = |dir: &Path, real: &str, soname: &str, machine: u16, symbols: &[&str]| {
            std::fs::write(dir.join(real), library(machine, symbols)).unwrap();
            std::os::unix::fs::symlink(real, dir.join(soname)).unwrap();
        };
        ship("libdrm.so.2", &["drmOpen@", "drmNew@"]);
        install(
            &cached,
            "libdrm.so.2.4.0",
            "libdrm.so.2",
            MACHINE,
            &["drmOpen@"],
        );
        ship("libexpat.so.1", &["XML_Parse@"]);
        install(
            &trusted,
            "libexpat.so.1.9.2",
            "libexpat.so.1",
            MACHINE,
            &["XML_Parse@", "XML_New@"],
        );
        // One of a group is newer here, so both are ours.
        ship("libva.so.2", &["vaInitialize@VA_API_0.32.0"]);
        ship(
            "libva-drm.so.2",
            &["vaGetDisplayDRM@VA_API_0.32.0", "vaNew@VA_API_1.0.0"],
        );
        install(
            &trusted,
            "libva.so.2.2000.0",
            "libva.so.2",
            MACHINE,
            &["vaInitialize@VA_API_0.32.0", "vaOld@VA_API_0.32.0"],
        );
        install(
            &trusted,
            "libva-drm.so.2.2000.0",
            "libva-drm.so.2",
            MACHINE,
            &["vaGetDisplayDRM@VA_API_0.32.0"],
        );
        // The system lacks it.
        ship("libz.so.1", &["inflate@ZLIB_1.2.0"]);
        // The cache's first copy is another machine's, the second is the package's own.
        ship("libffi.so.7", &["ffi_call@LIBFFI_BASE_7.0"]);
        install(
            &cached,
            "libffi.so.6.0.4",
            "libffi-other.so.7",
            OTHER_MACHINE,
            &[],
        );
        install(
            &trusted,
            "libffi.so.7.1.0",
            "libffi.so.7",
            MACHINE,
            &["ffi_call@LIBFFI_BASE_7.0"],
        );
        // Not a library: never linked.
        std::fs::write(folder.join("notes.so.1"), b"text").unwrap();
        let system = System {
            cache: vec![
                ("libdrm.so.2".into(), cached.join("libdrm.so.2")),
                ("libffi.so.7".into(), cached.join("libffi-other.so.7")),
                ("libffi.so.7".into(), folder.join("libffi.so.7")),
            ],
            folders: vec![trusted.clone(), cached.clone()],
        };
        let choice = choose_in(&folder, &package, &system);
        let used: Vec<(&str, Used, &str)> = choice
            .decisions
            .iter()
            .map(|decision| (decision.soname.as_str(), decision.used, decision.why))
            .collect();
        let more = "ours has every symbol the system's has, and more";
        let fewer = "the system's has every symbol ours has";
        assert_eq!(
            used,
            [
                ("libdrm.so.2", Used::Ours, more),
                ("libexpat.so.1", Used::System, fewer),
                ("libffi.so.7", Used::System, fewer),
                ("libva-drm.so.2", Used::Ours, more),
                ("libva.so.2", Used::Ours, "with the rest of its group"),
                ("libz.so.1", Used::Ours, "the system has none"),
                (
                    "notes.so.1",
                    Used::System,
                    "ours is not a library for this machine"
                ),
            ]
        );
        assert_eq!(
            choice.decisions[2].system,
            Some(trusted.join("libffi.so.7"))
        );
        assert!(choice.decisions[0].replaces_system());
        assert!(!choice.decisions[5].replaces_system());
        assert_eq!(
            choice.decisions[1].to_string(),
            format!(
                "libexpat.so.1: the system's, {fewer} (ours {}, the system's {})",
                folder.join("libexpat.so.1").display(),
                trusted.join("libexpat.so.1").display()
            )
        );
        // The links: one per soname, none for a library that is in neither place.
        let links = package.join("links");
        choice.link(&links).unwrap();
        let target = |soname: &str| std::fs::read_link(links.join(soname)).ok();
        assert_eq!(target("libdrm.so.2"), Some(folder.join("libdrm.so.2")));
        assert_eq!(target("libexpat.so.1"), Some(trusted.join("libexpat.so.1")));
        assert_eq!(target("notes.so.1"), None);
        assert!(
            choice.link(&links).is_err(),
            "the links folder is always new"
        );
        // A development build has no package folder.
        assert_eq!(
            choose_in(&package.join("missing"), &package, &system),
            Choice::default()
        );
        for dir in [package, cached, trusted] {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn starts_with_the_same_choice_share_one_links_folder() {
        let runtime = scratch("runtime");
        let choice = Choice {
            decisions: vec![Decision {
                soname: "libdrm.so.2".into(),
                used: Used::Ours,
                ours: PathBuf::from("/package/lib/newer-wins/libdrm.so.2"),
                system: None,
                why: "the system has none",
                usable: true,
            }],
        };
        let first = place_links(&choice, Some(&runtime)).unwrap();
        assert_eq!(place_links(&choice, Some(&runtime)).unwrap(), first);
        assert_eq!(
            std::fs::read_link(first.join("libdrm.so.2")).unwrap(),
            PathBuf::from("/package/lib/newer-wins/libdrm.so.2")
        );
        let mut other = choice.clone();
        other.decisions[0].ours = PathBuf::from("/elsewhere/libdrm.so.2");
        assert_ne!(place_links(&other, Some(&runtime)).unwrap(), first);
        // Nothing is left under a staging name.
        let names: Vec<String> = std::fs::read_dir(&runtime)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|name| !name.starts_with('.')), "{names:?}");
        std::fs::remove_dir_all(&runtime).unwrap();
    }
}

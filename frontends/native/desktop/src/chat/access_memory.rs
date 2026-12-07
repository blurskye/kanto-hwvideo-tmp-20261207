//! The access last picked in each project, and in Chat (no project): a new chat there starts with
//! it, else the "New chats start with" default. The server keeps the picks; each machine's copy
//! lives here once read, and a pick changes it before the server hears of it.
use kanto_contracts::{projects::RememberedAccess, runs::access::AccessScope};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
};

#[derive(Default)]
struct Memory {
    /// Chat's level: chats with no project.
    chat: Option<AccessScope>,
    /// Each project's level, by its directory id.
    projects: BTreeMap<String, AccessScope>,
    /// Read, or being read.
    asked: bool,
    /// The read came back, or failed: a first send no longer waits for it.
    settled: bool,
    /// Picks the server hasn't answered yet: a read that crosses one keeps what is here.
    writes: usize,
}

/// Set when a machine's copy is read: every open chat with nothing in it yet follows it.
pub(crate) struct Loaded;

impl gpui::Global for Loaded {}

/// Tells every open chat the copy was read.
pub(crate) fn announce(cx: &mut gpui::App) {
    cx.set_global(Loaded);
}

thread_local! {
    static MEMORY: RefCell<HashMap<String, Memory>> = RefCell::new(HashMap::new());
}

fn with<T>(machine: &str, change: impl FnOnce(&mut Memory) -> T) -> T {
    MEMORY.with(|memory| change(memory.borrow_mut().entry(machine.to_owned()).or_default()))
}

/// The level a new chat in this project (None: Chat) starts with.
pub(crate) fn access_for(machine: &str, project: Option<&str>) -> AccessScope {
    with(machine, |memory| match project {
        None => memory.chat,
        Some(id) => memory.projects.get(id).copied(),
    })
    .unwrap_or_else(|| crate::settings::prefs::current().access)
}

/// Whether to read the server's copy: never asked on this machine yet, or `again` as the
/// project list loads anew.
pub(crate) fn ask(machine: &str, again: bool) -> bool {
    with(machine, |memory| {
        let ask = again || !memory.asked;
        memory.asked = true;
        ask
    })
}

/// The server's copy, or None when the read failed (asked again next time; until then the
/// "New chats start with" default stands in).
pub(crate) fn loaded(machine: &str, access: Option<RememberedAccess>) {
    with(machine, |memory| {
        memory.settled = true;
        match access {
            Some(access) if memory.writes == 0 => {
                memory.chat = access.chat;
                memory.projects = access.projects;
            }
            Some(_) => {}
            None => memory.asked = false,
        }
    })
}

/// Whether this machine's read came back or failed.
pub(crate) fn settled(machine: &str) -> bool {
    with(machine, |memory| memory.settled)
}

/// The user picked a level here: new chats in this project start with it from now on.
pub(crate) fn pick(machine: &str, project: Option<&str>, scope: AccessScope) {
    with(machine, |memory| {
        match project {
            None => memory.chat = Some(scope),
            Some(id) => {
                memory.projects.insert(id.to_owned(), scope);
            }
        }
        memory.writes += 1;
    })
}

/// The server answered a pick. A failed write is quiet: the pick holds here until the next read.
pub(crate) fn written(machine: &str) {
    with(machine, |memory| {
        memory.writes = memory.writes.saturating_sub(1)
    })
}

/// A removed project forgets its level.
pub(crate) fn forget(machine: &str, project: &str) {
    with(machine, |memory| {
        memory.projects.remove(project);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_project_and_chat_keep_their_own_pick() {
        let machine = "local:remembers";
        let default = crate::settings::prefs::current().access;
        assert_eq!(access_for(machine, None), default);
        assert_eq!(access_for(machine, Some("kanto")), default);
        pick(machine, Some("kanto"), AccessScope::FullAccess);
        pick(machine, None, AccessScope::ReadOnly);
        assert_eq!(access_for(machine, Some("kanto")), AccessScope::FullAccess);
        assert_eq!(access_for(machine, None), AccessScope::ReadOnly);
        assert_eq!(access_for(machine, Some("other")), default);
        assert_eq!(access_for("local:elsewhere", Some("kanto")), default);
        forget(machine, "kanto");
        assert_eq!(access_for(machine, Some("kanto")), default);
    }

    #[test]
    fn a_read_that_crosses_a_pick_keeps_the_pick() {
        let machine = "local:crossing";
        assert!(ask(machine, false));
        assert!(!ask(machine, false));
        pick(machine, Some("kanto"), AccessScope::AutoReview);
        loaded(
            machine,
            Some(RememberedAccess {
                chat: None,
                projects: BTreeMap::new(),
            }),
        );
        assert_eq!(access_for(machine, Some("kanto")), AccessScope::AutoReview);
        written(machine);
        loaded(
            machine,
            Some(RememberedAccess {
                chat: Some(AccessScope::FullAccess),
                projects: BTreeMap::from([("kanto".to_owned(), AccessScope::ReadOnly)]),
            }),
        );
        assert_eq!(access_for(machine, None), AccessScope::FullAccess);
        assert_eq!(access_for(machine, Some("kanto")), AccessScope::ReadOnly);
        // A failed read is asked again.
        loaded(machine, None);
        assert!(ask(machine, false));
        assert!(settled(machine));
        assert!(!settled("local:never-read"));
    }
}

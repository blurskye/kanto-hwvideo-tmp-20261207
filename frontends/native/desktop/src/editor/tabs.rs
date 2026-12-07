//! Which tab a request uses: the tab already showing it, a closed one that can come back, or a new
//! one. The rules are pure, so they are tested apart from the views that show the tabs.

/// Where a request lands among the tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// An open tab already shows it. Focus that one.
    Focus(usize),
    /// A closed tab shows it. Bring that one back.
    Restore(usize),
    /// Nothing shows it. Add a tab.
    Add,
}

/// The placement for an editor request for `project`. `open` and `closed` list the project each
/// editor tab shows, in tab order. Chat tabs give `None`.
pub fn editor_placement(
    open: &[Option<&str>],
    closed: &[Option<&str>],
    project: &str,
) -> Placement {
    if let Some(index) = open.iter().position(|tab| *tab == Some(project)) {
        return Placement::Focus(index);
    }
    match closed.iter().position(|tab| *tab == Some(project)) {
        Some(index) => Placement::Restore(index),
        None => Placement::Add,
    }
}

/// An open file: its project and its path inside the project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileKey {
    pub project: String,
    pub path: String,
}

/// One open file. Its number tells apart two opens of the same file, so an answer for a tab that was
/// closed and opened again never reaches the new tab.
struct Open<T> {
    key: FileKey,
    number: u64,
    state: T,
}

/// The open files of one editor, each with the state it keeps, and the active one.
pub struct FileTabs<T> {
    files: Vec<Open<T>>,
    active: Option<usize>,
    next_number: u64,
}

impl<T> Default for FileTabs<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> FileTabs<T> {
    pub fn new() -> Self {
        Self {
            files: Vec::new(),
            active: None,
            next_number: 0,
        }
    }

    pub fn active(&self) -> Option<usize> {
        self.active
    }

    pub fn get(&self, index: usize) -> Option<(&FileKey, &T)> {
        self.files.get(index).map(|open| (&open.key, &open.state))
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        self.files.get_mut(index).map(|open| &mut open.state)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&FileKey, &T)> {
        self.files.iter().map(|open| (&open.key, &open.state))
    }

    pub fn position(&self, key: &FileKey) -> Option<usize> {
        self.files.iter().position(|open| open.key == *key)
    }

    /// The position of the open with `key` and `number`, while that open is still in the tabs.
    pub fn position_of(&self, key: &FileKey, number: u64) -> Option<usize> {
        self.files
            .iter()
            .position(|open| open.key == *key && open.number == number)
    }

    /// The number of the open at `index`.
    pub fn number(&self, index: usize) -> Option<u64> {
        self.files.get(index).map(|open| open.number)
    }

    /// The index of the open with `number`, while it is still in the tabs.
    pub fn index_of(&self, number: u64) -> Option<usize> {
        self.files.iter().position(|open| open.number == number)
    }

    /// Focus the file's tab, or open the file with the state `make` builds. Returns its index.
    /// `make` runs only when the file is not open yet.
    pub fn open_or_focus(&mut self, key: FileKey, make: impl FnOnce() -> T) -> usize {
        let index = match self.position(&key) {
            Some(index) => index,
            None => {
                let number = self.next_number;
                self.next_number += 1;
                self.files.push(Open {
                    key,
                    number,
                    state: make(),
                });
                self.files.len() - 1
            }
        };
        self.active = Some(index);
        index
    }

    pub fn activate(&mut self, index: usize) {
        if index < self.files.len() {
            self.active = Some(index);
        }
    }

    /// Remove a file's tab and return its state. The active tab stays on the same file. When the
    /// active file closes, the one that now sits at its place takes over, or the last one.
    pub fn close(&mut self, index: usize) -> Option<(FileKey, T)> {
        if index >= self.files.len() {
            return None;
        }
        let removed = self.files.remove(index);
        self.active = match self.active {
            _ if self.files.is_empty() => None,
            Some(active) if active > index => Some(active - 1),
            Some(active) if active == index => Some(index.min(self.files.len() - 1)),
            other => other,
        };
        Some((removed.key, removed.state))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(project: &str, path: &str) -> FileKey {
        FileKey {
            project: project.to_owned(),
            path: path.to_owned(),
        }
    }

    #[test]
    fn a_link_focuses_the_open_editor_for_its_project() {
        let open = [None, Some("proj-a"), Some("proj-b")];
        assert_eq!(editor_placement(&open, &[], "proj-b"), Placement::Focus(2));
    }

    #[test]
    fn a_link_brings_back_a_closed_editor_before_it_adds_one() {
        let open = [None];
        let closed = [Some("proj-a"), None, Some("proj-b")];
        assert_eq!(
            editor_placement(&open, &closed, "proj-b"),
            Placement::Restore(2)
        );
        assert_eq!(editor_placement(&open, &closed, "proj-c"), Placement::Add);
        assert_eq!(editor_placement(&[], &[], "proj-a"), Placement::Add);
    }

    #[test]
    fn an_open_editor_wins_over_a_closed_one_for_the_same_project() {
        let placement = editor_placement(&[Some("p")], &[Some("p")], "p");
        assert_eq!(placement, Placement::Focus(0));
    }

    #[test]
    fn a_chat_tab_is_never_taken_for_an_editor() {
        assert_eq!(editor_placement(&[None, None], &[None], ""), Placement::Add);
    }

    #[test]
    fn opening_a_file_twice_focuses_its_tab_and_builds_it_once() {
        let mut tabs: FileTabs<u32> = FileTabs::new();
        let mut builds = 0;
        let first = tabs.open_or_focus(key("p", "a.rs"), || {
            builds += 1;
            1
        });
        let second = tabs.open_or_focus(key("p", "a.rs"), || {
            builds += 1;
            2
        });
        assert_eq!((first, second, builds), (0, 0, 1));
        assert_eq!(tabs.files.len(), 1);
        assert_eq!(tabs.get(0).map(|(_, value)| *value), Some(1));
    }

    #[test]
    fn the_same_path_in_another_project_is_another_file() {
        let mut tabs: FileTabs<&str> = FileTabs::new();
        tabs.open_or_focus(key("p", "a.rs"), || "p");
        let other = tabs.open_or_focus(key("q", "a.rs"), || "q");
        assert_eq!(other, 1);
        assert_eq!(tabs.active(), Some(1));
        assert_eq!(tabs.files.len(), 2);
    }

    #[test]
    fn opening_a_file_makes_its_tab_active() {
        let mut tabs: FileTabs<()> = FileTabs::new();
        tabs.open_or_focus(key("p", "a"), || ());
        tabs.open_or_focus(key("p", "b"), || ());
        assert_eq!(tabs.active(), Some(1));
        tabs.open_or_focus(key("p", "a"), || ());
        assert_eq!(tabs.active(), Some(0));
    }

    #[test]
    fn closing_keeps_the_active_file_or_moves_to_its_neighbour() {
        let mut tabs: FileTabs<&str> = FileTabs::new();
        for name in ["a", "b", "c"] {
            tabs.open_or_focus(key("p", name), || name);
        }
        tabs.activate(1);
        // A tab before the active one shifts the active index.
        tabs.close(0);
        assert_eq!(tabs.get(tabs.active().unwrap()).unwrap().0.path, "b");
        // Closing the active tab moves to the tab that now sits in its place.
        tabs.close(0);
        assert_eq!(tabs.get(tabs.active().unwrap()).unwrap().0.path, "c");
        // The last tab takes over when it is the one closed.
        tabs.close(0);
        assert_eq!(tabs.active(), None);
        assert!(tabs.files.is_empty());
    }

    #[test]
    fn closing_an_unknown_tab_does_nothing() {
        let mut tabs: FileTabs<()> = FileTabs::new();
        tabs.open_or_focus(key("p", "a"), || ());
        assert!(tabs.close(4).is_none());
        assert_eq!(tabs.files.len(), 1);
        assert_eq!(tabs.active(), Some(0));
    }

    #[test]
    fn a_closed_and_reopened_file_gets_a_new_number() {
        let mut tabs: FileTabs<()> = FileTabs::new();
        let index = tabs.open_or_focus(key("p", "a"), || ());
        let first = tabs.number(index).unwrap();
        tabs.close(index);
        let index = tabs.open_or_focus(key("p", "a"), || ());
        let second = tabs.number(index).unwrap();
        assert_ne!(first, second);
        assert_eq!(tabs.position_of(&key("p", "a"), first), None);
        assert_eq!(tabs.position_of(&key("p", "a"), second), Some(0));
    }

    #[test]
    fn closing_the_last_tab_while_it_is_active_focuses_the_one_before_it() {
        let mut tabs: FileTabs<&str> = FileTabs::new();
        for name in ["a", "b", "c"] {
            tabs.open_or_focus(key("p", name), || name);
        }
        assert_eq!(tabs.active(), Some(2));
        tabs.close(2);
        assert_eq!(tabs.active(), Some(1));
        assert_eq!(tabs.get(1).unwrap().0.path, "b");
    }
}

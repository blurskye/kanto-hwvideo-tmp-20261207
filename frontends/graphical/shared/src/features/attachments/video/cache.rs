//! Root-owned LRU of authenticated media pages, retained across preview dismissal.
use super::*;
use std::{cell::RefCell, collections::VecDeque, sync::Arc};
const PAGES: usize = 128; // 32 MiB decoder/cache budget, not a file-size limit.
type Page = (super::super::library::Scope, String, u64, u64, Arc<Vec<u8>>);
#[derive(Clone, Default)]
pub(in crate::features::attachments) struct Cache(Rc<RefCell<VecDeque<Page>>>);
impl PartialEq for Cache {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
impl Cache {
    pub fn get(
        &self,
        scope: &super::super::library::Scope,
        id: &str,
        total: u64,
        offset: u64,
    ) -> Option<Arc<Vec<u8>>> {
        let mut pages = self.0.borrow_mut();
        let index = pages
            .iter()
            .position(|p| &p.0 == scope && p.1 == id && p.2 == total && p.3 == offset)?;
        let page = pages.remove(index)?;
        let bytes = page.4.clone();
        pages.push_back(page);
        Some(bytes)
    }
    pub fn insert(
        &self,
        scope: super::super::library::Scope,
        id: String,
        total: u64,
        offset: u64,
        bytes: Arc<Vec<u8>>,
    ) {
        if bytes.len() > ATTACHMENT_CHUNK_BYTES {
            return;
        }
        let mut pages = self.0.borrow_mut();
        pages.retain(|p| !(p.0 == scope && p.1 == id && p.2 == total && p.3 == offset));
        pages.push_back((scope, id, total, offset, bytes));
        while pages.len() > PAGES {
            pages.pop_front();
        }
    }
    pub fn remove(&self, id: &str) {
        self.0.borrow_mut().retain(|p| p.1 != id);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replay_retains_pages_but_scope_size_retirement_and_budget_are_enforced() {
        let mut state = AppState::default();
        state.projects.selected_id = Some("project".into());
        let scope = super::super::super::library::scope(&state).unwrap();
        let cache = Cache::default();
        let bytes = Arc::new(vec![7; 8]);
        cache.insert(scope.clone(), "a".into(), 8, 0, bytes.clone());
        assert!(Arc::ptr_eq(
            &cache.clone().get(&scope, "a", 8, 0).unwrap(),
            &bytes
        ));
        assert!(cache.get(&scope, "a", 9, 0).is_none());
        state.projects.selected_id = Some("other".into());
        let other = super::super::super::library::scope(&state).unwrap();
        assert!(cache.get(&other, "a", 8, 0).is_none());
        cache.remove("a");
        assert!(cache.get(&scope, "a", 8, 0).is_none());
        for offset in 0..=PAGES as u64 {
            cache.insert(scope.clone(), "a".into(), 1000, offset, bytes.clone());
        }
        assert!(cache.get(&scope, "a", 1000, 0).is_none());
        assert!(cache.get(&scope, "a", 1000, 1).is_some());
        cache.insert(scope.clone(), "a".into(), 1000, 999, bytes);
        assert!(cache.get(&scope, "a", 1000, 1).is_some());
        assert_eq!(cache.0.borrow().len(), PAGES);
    }
}

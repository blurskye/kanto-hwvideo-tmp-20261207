//! Retained navigation data; it contains no feature drafts or runtime selection.
//! The phone moves between sections, the wide layout between pages that stack
//! them; both are kept so a resize lands on the same place.
use super::catalog::{DesktopPage, SettingsTab};

#[derive(Clone, PartialEq)]
pub(crate) struct Navigation {
    pub(crate) selected: SettingsTab,
    pub(crate) visited: Vec<SettingsTab>,
    pub(crate) page: DesktopPage,
    pub(crate) pages: Vec<DesktopPage>,
    /// The list item open as its own page (`settings/<page>/<id>`). The phone
    /// keeps one only for sections that open items.
    pub(crate) item: Option<String>,
    pub(crate) section_open: bool,
    pub(crate) unknown_route: bool,
}
impl Navigation {
    pub(crate) fn new(slug: &str, section_route: bool) -> Self {
        let tab = SettingsTab::parse(slug);
        let page = DesktopPage::parse(slug);
        let selected = tab.unwrap_or(SettingsTab::App);
        let page_or_section = page.or_else(|| DesktopPage::holding(selected));
        Self {
            selected,
            visited: tab.into_iter().collect(),
            page: page_or_section.unwrap_or(DesktopPage::General),
            pages: page.into_iter().collect(),
            item: None,
            section_open: section_route,
            unknown_route: tab.is_none(),
        }
    }
    pub(crate) fn select(&mut self, tab: SettingsTab) {
        self.selected = tab;
        self.item = None;
        if !self.visited.contains(&tab) {
            self.visited.push(tab);
        }
        if let Some(page) = DesktopPage::holding(tab) {
            self.page = page;
        }
        self.section_open = true;
        self.unknown_route = false;
    }
    pub(crate) fn open_page(&mut self, page: DesktopPage) {
        self.page = page;
        if !self.pages.contains(&page) {
            self.pages.push(page);
        }
        if let Some(first) = page.sections().first() {
            self.selected = *first;
        }
        self.item = None;
        self.section_open = true;
        self.unknown_route = false;
    }
    pub(crate) fn route(
        &mut self,
        slug: &str,
        section_route: bool,
        compact: bool,
        item: Option<String>,
    ) {
        if compact {
            self.item = None;
            if !section_route {
                // Outgoing page/draft/scroll remain owned during the return animation.
                self.section_open = false;
                self.unknown_route = false;
                return;
            }
            match SettingsTab::parse(slug) {
                Some(tab) => {
                    self.select(tab);
                    self.item = item.filter(|_| tab.opens_items());
                }
                None => self.unknown_route = true,
            }
            self.section_open = section_route;
            return;
        }
        match DesktopPage::parse(slug) {
            Some(page) => {
                self.open_page(page);
                self.item = item;
            }
            None => {
                self.unknown_route = true;
                self.item = None;
            }
        }
        self.section_open = section_route;
    }
    pub(crate) fn back(&mut self) {
        self.section_open = false;
        self.unknown_route = false;
    }
    pub(crate) fn panel_active(&self, tab: SettingsTab, active: bool, compact: bool) -> bool {
        active && !self.unknown_route && self.selected == tab && (!compact || self.section_open)
    }
}

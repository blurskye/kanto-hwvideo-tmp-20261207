//! The Add provider dialog picks a company, then shows its connection method and region.

use super::ProvidersPage;
use crate::icons;
use crate::settings::layout::{
    ghost_button, input_box, outline_button, primary_button, primary_button_off,
};
use crate::theme::{px, Theme, ROW};
use gpui::{div, prelude::*, svg, ClickEvent, Context, Div, FontWeight, Stateful};
use kanto_contracts::providers::inventory::find_provider;
use kanto_contracts::providers::metadata::{AuthType, ConnectionMethod, Provider};
use kanto_frontend_shared::presentation::connection_methods::{
    default_region, region_choices, supported_methods, ConfirmedMethods,
};
use kanto_frontend_shared::presentation::{
    connection_methods::{connectable_providers, method_kind, support_tag, MethodKind},
    provider_accounts as rules,
};

/// What the person has picked so far.
#[derive(Default)]
pub(super) struct AddFlow {
    selection: Option<(&'static Provider, &'static ConnectionMethod)>,
    region: Option<&'static str>,
}

/// A finished choice: what to connect, and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Choice {
    pub provider: &'static Provider,
    pub method: &'static ConnectionMethod,
    pub region: &'static str,
}

/// What the dialog asks next.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    Provider,
    /// An Unofficial method, with the warning to show before it is used.
    Confirm(Choice, &'static str),
    Region(&'static ConnectionMethod),
    Ready(Choice),
}

impl AddFlow {
    /// Accepts the company with its first supported method selected.
    pub fn pick_provider(&mut self, id: &str) -> bool {
        let Some(provider) = find_provider(id) else {
            return false;
        };
        let Some(first) = supported_methods(provider).next() else {
            return false;
        };
        self.selection = Some((provider, first));
        self.region = None;
        true
    }

    /// Picks one of the company's methods.
    pub fn pick_method(&mut self, id: &str) -> bool {
        let Some((provider, _)) = self.selection else {
            return false;
        };
        let Some(found) = supported_methods(provider).find(|method| method.id == id) else {
            return false;
        };
        self.selection = Some((provider, found));
        self.region = None;
        true
    }

    /// Picks one of the method's regions.
    pub fn pick_region(&mut self, id: &str) -> bool {
        let Some(found) = self
            .selection
            .and_then(|(_, method)| region_choices(method).iter().find(|region| region.id == id))
        else {
            return false;
        };
        self.region = Some(found.id);
        true
    }

    /// The next thing to ask, given the Unofficial methods already confirmed.
    pub fn step(&self, confirmed: &ConfirmedMethods) -> Step {
        let Some((provider, method)) = self.selection else {
            return Step::Provider;
        };
        let choice = Choice {
            provider,
            method,
            region: self.region.unwrap_or_else(|| default_region(method)),
        };
        if let Some(warning) = confirmed.needs_confirm(provider.id, method.id) {
            return Step::Confirm(choice, warning);
        }
        if self.region.is_none() && !region_choices(method).is_empty() {
            return Step::Region(method);
        }
        Step::Ready(choice)
    }
}

fn matching_providers(query: &str) -> Vec<&'static Provider> {
    let query = query.trim().to_lowercase();
    let mut providers = connectable_providers();
    providers.retain(|provider| provider.label.to_lowercase().contains(&query));
    providers.sort_by_key(|provider| (provider.id != "claude", provider.label.to_lowercase()));
    providers
}

impl ProvidersPage {
    pub(super) fn open_provider_picker(&mut self, cx: &mut Context<Self>) {
        self.adding = Some(AddFlow::default());
        self.pending_provider = None;
        self.provider_search
            .update(cx, |input, cx| input.set_text("", cx));
        self.add_name.update(cx, |input, cx| input.set_text("", cx));
        self.key_entry = None;
        cx.notify();
    }

    pub(super) fn accept_provider(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.pending_provider else {
            return;
        };
        self.add_pick(cx, |flow| flow.pick_provider(id));
    }

    pub(super) fn add_pick(
        &mut self,
        cx: &mut Context<Self>,
        pick: impl FnOnce(&mut AddFlow) -> bool,
    ) {
        if self.key_busy
            || self
                .key_entry
                .as_ref()
                .is_some_and(|entry| entry.submission.is_some())
            || !self.adding.as_mut().is_some_and(pick)
        {
            return;
        }
        match self.adding.as_ref().map(|flow| flow.step(&self.confirmed)) {
            Some(Step::Ready(choice)) if method_kind(choice.method) == MethodKind::Key => {
                if let Some(entry) = self.key_entry.as_mut().filter(|entry| {
                    entry.provider == choice.provider.id && entry.method.id == choice.method.id
                }) {
                    entry.region = choice.region;
                } else {
                    self.start_key_entry(choice, cx);
                }
            }
            _ => self.key_entry = None,
        }
        cx.notify();
    }

    fn add_confirm(&mut self, cx: &mut Context<Self>) {
        if let Some(Step::Confirm(choice, _)) =
            self.adding.as_ref().map(|flow| flow.step(&self.confirmed))
        {
            self.confirmed.confirm(choice.provider.id, choice.method.id);
            self.add_pick(cx, |_| true);
            if matches!(self.adding.as_ref().map(|flow| flow.step(&self.confirmed)), Some(Step::Ready(ready)) if method_kind(ready.method) == MethodKind::SignIn)
            {
                self.start_new_sign_in(choice, cx);
            }
        }
    }

    pub(super) fn start_new_sign_in(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let name = self.add_name.read(cx).text().trim();
        let name = (!name.is_empty()).then(|| name.to_owned());
        self.start_sign_in(
            choice.provider.id,
            choice.method.id.to_owned(),
            None,
            name,
            cx,
        );
    }

    pub(super) fn add_panel(
        &self,
        flow: &AddFlow,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> (Div, Div) {
        let mut panel = div().flex().flex_col().gap(px(10.));
        let mut footer = div().flex().justify_end().items_center().gap(px(8.));
        let cancel = if self.key_busy {
            primary_button_off("add-cancel", "Cancel", theme).into_any_element()
        } else {
            outline_button("add-cancel", "Cancel", theme)
                .focus_hover()
                .min_w(px(64.))
                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.close_dialog(cx)))
                .into_any_element()
        };
        footer = footer.child(cancel);
        let Some((provider, selected_method)) = flow.selection else {
            let providers = matching_providers(self.provider_search.read(cx).text());
            let can_add = providers
                .iter()
                .any(|provider| Some(provider.id) == self.pending_provider);
            let mut list = div()
                .id("add-provider-list")
                .max_h(px(ROW * 12.))
                .overflow_y_scroll();
            if providers.is_empty() {
                list = list.child(field_label("No matching providers", theme));
            }
            for provider in providers {
                let id = provider.id;
                let picked = self.pending_provider == Some(id);
                let group = gpui::SharedString::from(format!("add-provider-{id}"));
                let row = picker_row(group.clone(), picked, theme)
                    .group(group.clone())
                    .gap(px(10.))
                    .pl(px(2.))
                    .child(provider_mark(id, theme))
                    .child(div().flex_1().child(provider.label))
                    .child(if picked {
                        radio_dot(true, theme).into_any_element()
                    } else {
                        div()
                            .opacity(0.)
                            .group_hover(group, |s| s.opacity(1.))
                            .child(icons::icon(icons::KIT_RIGHT, px(14.), theme.muted))
                            .into_any_element()
                    })
                    .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                        page.pending_provider = Some(id);
                        cx.notify();
                    }));
                list = list.child(row);
            }
            panel = panel
                .gap(px(8.))
                .child(input_box(self.provider_search.clone(), theme))
                .child(list);
            let add = if can_add {
                primary_button("add-next", "Add", theme)
                    .focus_hover()
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.accept_provider(cx)))
                    .into_any_element()
            } else {
                primary_button_off("add-next", "Add", theme).into_any_element()
            };
            return (panel, footer.child(add));
        };

        panel = panel.child(
            div()
                .mt(-px(4.))
                .h(px(ROW))
                .pl(px(2.))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(provider_mark(provider.id, theme))
                .child(
                    div()
                        .flex_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(provider.label),
                )
                .when(!self.key_busy, |row| {
                    row.child(
                        ghost_button("add-change", "Change", theme)
                            .focus_hover()
                            .min_h(px(24.))
                            .h(px(24.))
                            .px(px(8.))
                            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                                page.open_provider_picker(cx)
                            })),
                    )
                }),
        );
        let choosing = !self.key_busy
            && self
                .key_entry
                .as_ref()
                .is_none_or(|entry| entry.submission.is_none());
        let methods: Vec<_> = supported_methods(provider).collect();
        if methods.len() > 1 {
            let mut radios = radio_group(theme);
            for method in methods {
                let id = method.id;
                let picked = selected_method.id == id;
                let title = if id == "claude_code" {
                    "Claude Code"
                } else {
                    method.label
                };
                radios = radios.child(
                    picker_row(
                        gpui::SharedString::from(format!("add-method-{id}")),
                        picked,
                        theme,
                    )
                    .text_size(px(12.))
                    .child(radio_dot(picked, theme))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.muted)
                            .child(method.hint),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(11.))
                            .text_color(theme.muted)
                            .child(support_tag(method)),
                    )
                    .when(choosing, |row| {
                        row.on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            if !picked {
                                page.add_pick(cx, |flow| flow.pick_method(id));
                            }
                        }))
                    }),
                );
            }
            panel = panel.child(field("Connect with", radios, theme));
        }
        let step = flow.step(&self.confirmed);
        if let Step::Confirm(_, warning) = step {
            panel = panel.child(field_label(warning, theme).text_color(theme.secondary));
        }
        if !matches!(step, Step::Confirm(..)) && !region_choices(selected_method).is_empty() {
            let mut regions = radio_group(theme);
            for region in region_choices(selected_method) {
                let id = region.id;
                let picked = flow.region == Some(id);
                regions = regions.child(
                    picker_row(
                        gpui::SharedString::from(format!("add-region-{id}")),
                        picked,
                        theme,
                    )
                    .child(radio_dot(picked, theme))
                    .child(region.label)
                    .when(choosing, |row| {
                        row.on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            if !picked {
                                page.add_pick(cx, |flow| flow.pick_region(id));
                            }
                        }))
                    }),
                );
            }
            panel = panel.child(field("Region", regions, theme));
        }
        if self.key_entry.is_some() || method_kind(selected_method) == MethodKind::SignIn {
            panel = panel.child(field(
                "Name",
                input_box(self.add_name.clone(), theme),
                theme,
            ));
        }
        if matches!(step, Step::Confirm(..)) {
            footer = footer.child(
                primary_button("add-confirm", "Continue", theme)
                    .focus_hover()
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.add_confirm(cx))),
            );
            return (panel, footer);
        }
        if let Some(entry) = self.key_entry.as_ref() {
            let (placeholder, setup_url) = match entry.method.auth {
                AuthType::ApiKey {
                    placeholder,
                    key_url,
                } => (placeholder, key_url),
                _ => ("", None),
            };
            let setup_url = entry
                .method
                .region(entry.region)
                .and_then(|region| region.key_url)
                .or(setup_url);
            let json_hint = placeholder.contains("JSON:").then_some(placeholder);
            let title = if json_hint.is_some() {
                "Credential"
            } else {
                "API key"
            };
            panel = panel
                .child(field(title, input_box(entry.key.clone(), theme), theme))
                .children(json_hint.map(|hint| field_label(hint, theme)))
                .children(setup_url.map(|url| {
                    ghost_button("credential-setup", "Open setup page", theme)
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(url)))
                }));
            let checking = entry.submission.is_some();
            let action = if checking {
                "Check connection"
            } else {
                "Connect"
            };
            let ready = checking
                || rules::new_connection_ready(
                    entry.label.read(cx).text().trim(),
                    entry.key.read(cx).text(),
                    provider.requires_credential,
                );
            footer = footer.child(if ready && !self.key_busy {
                primary_button("connect-key", action, theme)
                    .focus_hover()
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.connect_key(cx)))
                    .into_any_element()
            } else {
                primary_button_off("connect-key", action, theme).into_any_element()
            });
        } else if let Step::Ready(choice) = step {
            if method_kind(choice.method) == MethodKind::SignIn {
                footer = footer.child(
                    primary_button("add-sign-in", "Sign in", theme)
                        .focus_hover()
                        .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.start_new_sign_in(choice, cx);
                        })),
                );
            }
        }
        (panel, footer)
    }
}

fn picker_row(id: gpui::SharedString, picked: bool, theme: Theme) -> Stateful<Div> {
    div()
        .id(id)
        .tab_index(0)
        .focus(move |style| style.border_color(theme.secondary))
        .flex()
        .items_center()
        .h(px(ROW))
        .px(px(8.))
        .gap(px(8.))
        .rounded(px(4.))
        .border_1()
        .border_color(if picked {
            theme.line_strong
        } else {
            gpui::transparent_black()
        })
        .when(picked, |s| s.bg(theme.raised))
        .cursor_pointer()
        .hover(move |s| s.bg(if picked { theme.raised } else { theme.hover }))
        .active(move |s| s.bg(theme.selected))
}

fn radio_group(theme: Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .p(px(2.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.line)
        .bg(theme.input)
}

fn radio_dot(picked: bool, theme: Theme) -> Div {
    div()
        .size(px(12.))
        .flex_none()
        .rounded_full()
        .border(if picked { px(4.) } else { px(1.) })
        .border_color(if picked {
            theme.text
        } else {
            theme.line_strong
        })
}

fn field(title: &str, input: impl IntoElement, theme: Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(field_label(title, theme))
        .child(input)
}

fn field_label(title: &str, theme: Theme) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(theme.secondary)
        .child(title.to_owned())
}

fn provider_mark(id: &str, theme: Theme) -> impl IntoElement {
    svg()
        .path(format!("providers/{id}.svg"))
        .w(px(16.))
        .h(px(16.))
        .flex_none()
        .text_color(theme.text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready(flow: &AddFlow, confirmed: &ConfirmedMethods) -> Choice {
        match flow.step(confirmed) {
            Step::Ready(choice) => choice,
            other => panic!("expected a finished choice, got {other:?}"),
        }
    }

    #[test]
    fn accepting_a_company_selects_its_first_method_and_allows_switching() {
        let confirmed = ConfirmedMethods::default();
        let mut flow = AddFlow::default();
        assert_eq!(flow.step(&confirmed), Step::Provider);
        assert!(flow.pick_provider("claude"));
        assert_eq!(ready(&flow, &confirmed).method.id, "claude_code");
        assert!(!flow.pick_method("not_a_method"));
        assert!(flow.pick_method("api_key"));
        let choice = ready(&flow, &confirmed);
        assert_eq!(
            (choice.provider.id, choice.method.id),
            ("claude", "api_key")
        );
        assert_eq!(choice.region, "");
    }

    #[test]
    fn accepting_a_company_with_one_method_selects_it() {
        let confirmed = ConfirmedMethods::default();
        let mut flow = AddFlow::default();
        assert!(flow.pick_provider("deepseek"));
        let choice = ready(&flow, &confirmed);
        assert_eq!(choice.provider.id, "deepseek");
        assert_eq!(choice.method.id, choice.provider.default_method().id);
        assert!(!flow.pick_provider("unlisted"));
        assert_eq!(ready(&flow, &confirmed).provider.id, "deepseek");
    }

    #[test]
    fn an_unofficial_method_asks_once_before_anything_else() {
        let mut confirmed = ConfirmedMethods::default();
        let mut flow = AddFlow::default();
        flow.pick_provider("claude");
        flow.pick_method("direct");
        let Step::Confirm(choice, warning) = flow.step(&confirmed) else {
            panic!("an Unofficial method must be confirmed");
        };
        assert!(!warning.is_empty());
        confirmed.confirm(choice.provider.id, choice.method.id);
        assert_eq!(ready(&flow, &confirmed).method.id, "direct");
        // An Official method of the same company never asks.
        flow.pick_method("api_key");
        assert_eq!(
            ready(&flow, &ConfirmedMethods::default()).method.id,
            "api_key"
        );
        // Switching back later does not ask again.
        flow.pick_method("direct");
        assert_eq!(ready(&flow, &confirmed).method.id, "direct");
        // A company whose only method is Unofficial asks too.
        let mut flow = AddFlow::default();
        flow.pick_provider("github_copilot");
        assert!(matches!(
            flow.step(&ConfirmedMethods::default()),
            Step::Confirm(..)
        ));
    }

    #[test]
    fn a_method_with_regions_asks_for_one_after_the_warning() {
        // Z.AI's coding plan is Unofficial, so the warning comes first.
        let mut confirmed = ConfirmedMethods::default();
        let mut flow = AddFlow::default();
        flow.pick_provider("zai");
        flow.pick_method("coding_plan");
        assert!(matches!(flow.step(&confirmed), Step::Confirm(..)));
        confirmed.confirm("zai", "coding_plan");
        let Step::Region(method) = flow.step(&confirmed) else {
            panic!("a region is needed");
        };
        assert!(!flow.pick_region("nowhere"));
        let second = method.regions[1].id;
        assert!(flow.pick_region(second));
        assert_eq!(ready(&flow, &confirmed).region, second);
        assert!(flow.pick_region(method.regions[0].id));
        assert_eq!(ready(&flow, &confirmed).region, method.regions[0].id);
    }
}

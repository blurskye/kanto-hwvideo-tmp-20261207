//! The agent | model + effort pill and its two panels, as the mock's RuntimePicker. The pill is
//! split in two: its agent half opens the Agent panel (search and the agents), its model half the
//! Model panel (the provider strip, search and the models, an Effort column on the right when the
//! model has levels, and the speeds along the bottom). There is no category menu. While a panel is
//! open the pill slides the provider in before the model's name.

#[cfg(test)]
mod tests;

use super::{input::TextInput, Choice, Composer, ComposerEvent, Menu, ModelChoice, RuntimeView};
use crate::single_line::SingleLine;
use crate::{
    dropdown::{self, Placement, MENU_ROW_RADIUS},
    icons,
    theme::{px, Theme, ROW, TEXT_BASE, TEXT_SMALL},
};
use gpui::{
    div, prelude::*, AnyElement, App, Bounds, ClickEvent, Context, Div, Entity, Focusable,
    FontWeight, MouseButton, MouseDownEvent, Pixels, SharedString, Size, TextRun, Window,
};
use kanto_contracts::providers::SpeedVariant;
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModelCatalogStatus {
    #[default]
    Idle,
    Loading,
    Ready,
    Incomplete,
}

#[derive(Clone, Copy)]
pub(super) enum VisibleChoice<'a> {
    /// The first model row of a picker that can keep the chat's model, such as "Chat's model".
    Inherit(&'a str),
    Model(&'a ModelChoice),
    Other(&'a Choice),
}

impl VisibleChoice<'_> {
    pub(super) fn key(&self) -> String {
        match self {
            Self::Inherit(_) => String::new(),
            Self::Model(model) => model.key(),
            Self::Other(choice) => choice.id.clone(),
        }
    }

    pub(super) fn event(&self, category: Category) -> Option<ComposerEvent> {
        match self {
            Self::Inherit(_) => Some(ComposerEvent::InheritModel),
            Self::Model(model) => model.selection.clone().map(ComposerEvent::Model),
            Self::Other(choice) if category == Category::Agent => {
                Some(ComposerEvent::Agent(choice.id.clone()))
            }
            Self::Other(choice) => Some(ComposerEvent::Effort(choice.id.clone())),
        }
    }
}

/// How far the panel travels as it pops (the mock's runtime-menu-enter and out:pop({ y: 3 })).
pub(super) const RUNTIME_RISE: f32 = 3.;
/// The mock's .runtime-panel: 360 by 392 for agents and for models.
pub(super) const PANEL_WIDTH: f32 = 360.;
pub(super) const PANEL_HEIGHT: f32 = 392.;
/// With the effort column (.runtime-panel.with-side) the panel is 568 wide.
pub(super) const PANEL_WIDTH_WITH_EFFORT: f32 = 568.;
/// The effort column (.runtime-side).
pub(super) const EFFORT_WIDTH: f32 = 208.;
/// What the panel keeps clear of the window's edges when the window is small.
const EDGE_ROOM: f32 = 24.;
/// The model list's placeholder while the catalog loads; it shows as the spinner.
const LOADING_MODELS: &str = "Loading models";

/// What a shortcut or the chat opens. Agent and Model are the two panels; Effort opens the Model
/// panel with the keyboard in its effort column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Agent,
    Model,
    Effort,
}

/// Only the model panel slides "Provider/" into the pill and lets the pill take the room left;
/// the agent panel leaves the pill as it is.
pub(super) fn reveals_provider(open: Option<Category>) -> bool {
    open.is_some_and(|category| category.panel() == Category::Model)
}

impl Category {
    /// The panel this category is shown in.
    pub(super) fn panel(self) -> Category {
        match self {
            Self::Agent => Self::Agent,
            Self::Model | Self::Effort => Self::Model,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Agent => "Agent",
            Self::Model => "Model",
            Self::Effort => "Effort",
        }
    }

    /// The search field's placeholder, as the mock writes it.
    pub(super) fn placeholder(self) -> &'static str {
        match self.panel() {
            Self::Agent => "Search agents…",
            _ => "Search models…",
        }
    }
}

/// A model's speeds as the panel's foot offers them: Standard, then Fast. A model with one speed
/// (or none) has no foot.
pub(super) fn speed_options(speeds: &[SpeedVariant]) -> Vec<SpeedVariant> {
    let options: Vec<_> = [SpeedVariant::Normal, SpeedVariant::Fast]
        .into_iter()
        .filter(|option| speeds.contains(option))
        .collect();
    if options.len() > 1 {
        options
    } else {
        Vec::new()
    }
}

/// The word a speed button says.
pub(super) fn speed_label(speed: SpeedVariant) -> &'static str {
    match speed {
        SpeedVariant::Fast => "Fast",
        SpeedVariant::Default | SpeedVariant::Normal => "Standard",
    }
}

/// A readable name for a model id the catalog has no name for: "claude-haiku-5-5" reads
/// "Claude Haiku 5.5". Version numbers join with dots, a date stamp is left out, and the
/// lettered families keep their capitals.
pub(super) fn readable_model(id: &str) -> String {
    let id = id.rsplit('/').next().unwrap_or(id);
    let mut words: Vec<String> = Vec::new();
    let mut last_number = false;
    for token in id.split(['-', '_', ' ']).filter(|token| !token.is_empty()) {
        let number = token.chars().all(|char| char.is_ascii_digit());
        if number && token.len() >= 8 {
            continue;
        }
        if number && last_number {
            if let Some(word) = words.last_mut() {
                word.push('.');
                word.push_str(token);
                continue;
            }
        }
        last_number = number;
        let word = match token.to_ascii_lowercase().as_str() {
            "gpt" | "glm" | "oss" => token.to_ascii_uppercase(),
            _ => {
                let mut chars = token.chars();
                chars.next().map_or_else(String::new, |first| {
                    first.to_uppercase().chain(chars).collect()
                })
            }
        };
        words.push(word);
    }
    words.join(" ")
}

/// The pill's agent, model and effort labels; a part with nothing worth saying is None. model
/// is the name the pill shows for the model (see Composer::model_label).
pub(super) fn pill_parts(view: &RuntimeView, model: Option<String>) -> [Option<String>; 3] {
    [
        view.agent
            .as_ref()
            .map(|agent| agent.label.clone())
            .filter(|label| !label.is_empty()),
        model.filter(|label| !label.is_empty()),
        view.effort
            .as_ref()
            .filter(|effort| !matches!(effort.label.as_str(), "Default" | "Unavailable"))
            .map(|effort| effort.label.clone()),
    ]
}

type BoundsCell = Rc<Cell<Option<Bounds<Pixels>>>>;

impl Composer {
    /// The pill, and while a panel is open, the panel above it (below it in Settings).
    pub(super) fn runtime_control(
        &self,
        squeeze: super::Squeeze,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = match self.menu {
            Some(Menu::Runtime(panel)) => Some(panel),
            _ => None,
        };
        let pill = self.pill(squeeze, open, theme, window, cx);
        let motion = self.menu_motion(|menu| matches!(menu, Menu::Runtime(_)), RUNTIME_RISE);
        let menu = motion.and_then(|_| match self.shown_menu() {
            Some(Menu::Runtime(panel)) => {
                Some(self.runtime_panel(panel, theme, window.viewport_size(), cx))
            }
            _ => None,
        });
        // The open panel's backdrop takes presses on the pill too: a press on the open half closes
        // its panel, a press on the other half switches to that panel.
        let (agent, model) = (self.agent_bounds.clone(), self.model_bounds.clone());
        let dismiss = cx.listener(move |this, event: &MouseDownEvent, window, cx| {
            let on = |cell: &BoundsCell| {
                event.button == MouseButton::Left
                    && cell
                        .get()
                        .is_some_and(|bounds| bounds.contains(&event.position))
            };
            if on(&agent) {
                this.toggle_panel(Category::Agent, window, cx);
            } else if on(&model) {
                this.toggle_panel(Category::Model, window, cx);
            } else {
                this.close_menu(window, cx);
            }
        });
        if self.in_dialog {
            // Opened in place under the pill, pushing the rows below it down.
            return div()
                .flex()
                .flex_col()
                .items_end()
                .gap(px(6.))
                .child(pill)
                .when_some(menu, |root, menu| {
                    root.child(menu).on_mouse_down_out(dismiss)
                })
                .into_any_element();
        }
        // In Settings the panel opens below its row, as the mock's field picker does with room.
        let placement = if self.field {
            Placement::Below { end: true }
        } else {
            Placement::Above { end: true }
        };
        dropdown::floating_with(pill, menu, motion, placement, px(6.), dismiss)
    }

    /// The pill: agent | provider/model | effort on the raised fill, the effort muted. It is two
    /// buttons that look like one: the agent half and the model half. A part that has no value is
    /// left out with its separator; in a narrow toolbar the agent is left out and the model's name
    /// may end in "…".
    fn pill(
        &self,
        squeeze: super::Squeeze,
        open: Option<Category>,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let [agent, model, effort] = self.pill_parts();
        let agent = agent.filter(|_| !self.agentless && !squeeze.agent_hidden);
        if agent.is_none() {
            // A half that isn't drawn can't be pressed through the backdrop.
            self.agent_bounds.set(None);
        }
        let provider = self.provider_prefix();
        let fill = if open.is_some() {
            theme.selected
        } else {
            theme.raised
        };
        let hover = if open.is_some() {
            theme.selected
        } else {
            theme.hover
        };
        let half = |id: &'static str, cell: &BoundsCell| {
            crate::motion::feedback(
                div().id(id).debug_selector(move || id.into()),
                gpui::transparent_black(),
                gpui::transparent_black(),
                gpui::transparent_black(),
                theme.motion,
            )
            .focus_outline(theme.accent)
            .focus_outline_style(2., -2., 15.)
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(5.))
            .min_w_0()
            .h_full()
            .rounded_full()
            .cursor_pointer()
            .child(dropdown::measure(cell.clone()))
        };
        let agent_half = agent.map(|label| {
            // The agent keeps its name; a pill short of room cuts the model's name instead.
            half("composer-runtime-agent", &self.agent_bounds)
                .flex_none()
                .pl(px(10.))
                .tooltip(crate::tooltip::text("Agent"))
                .child(div().min_w_0().single_line().child(label))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.toggle_panel(Category::Agent, window, cx)
                }))
        });
        let title = [
            model.as_ref().map(|label| format!("{provider}{label}")),
            effort.clone(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        // The provider slides in over 220ms while a panel is open (the mock's .runtime-provider,
        // a grid column going 0fr to 1fr); the pill's width follows it.
        let reveal = (!provider.is_empty() && self.provider_mix > 0.).then(|| {
            let run = TextRun {
                len: provider.len(),
                font: window.text_style().font(),
                color: theme.secondary,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let width = window
                .text_system()
                .shape_line(provider.clone().into(), px(TEXT_BASE), &[run], None)
                .width;
            div()
                .flex_none()
                .w(width * self.provider_mix)
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(theme.secondary)
                .child(provider.clone())
        });
        let model_text = model.map(|label| {
            div()
                .flex()
                .flex_row()
                .min_w_0()
                .overflow_hidden()
                .children(reveal)
                .child(div().min_w_0().single_line().child(label))
        });
        let has_model = model_text.is_some();
        let model_half = half("composer-runtime-model", &self.model_bounds)
            .pr(px(10.))
            .when(agent_half.is_none(), |half| half.pl(px(10.)))
            .when(!title.is_empty(), |half| {
                half.tooltip(crate::tooltip::text(title))
            })
            .children(model_text)
            .when_some(effort, |half, effort| {
                half.when(has_model, |half| {
                    half.child(div().flex_none().text_color(theme.muted).child("|"))
                })
                .child(div().flex_none().text_color(theme.muted).child(effort))
            })
            .child(div().flex_none().flex().child(icons::icon(
                icons::CHEVRON_DOWN,
                px(12.),
                theme.muted,
            )))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.toggle_panel(Category::Model, window, cx)
            }));
        let has_agent = agent_half.is_some();
        crate::motion::feedback(
            div().id("composer-runtime-pill"),
            fill,
            hover,
            hover,
            theme.motion,
        )
        .flex()
        .flex_row()
        .min_w_0()
        .items_center()
        .gap(px(5.))
        .h(px(30.))
        .rounded_full()
        .text_size(px(TEXT_BASE))
        .line_height(px(18.))
        .text_color(theme.text)
        .whitespace_nowrap()
        // Closed, or with the agent panel open: its squeezed width. The model panel: the room
        // left, measured with the pill closed.
        .when_some(
            if reveals_provider(open) {
                squeeze.runtime_max
            } else {
                squeeze.runtime_cap()
            },
            |pill, width| pill.max_w(width),
        )
        .children(agent_half)
        .when(has_agent, |pill| {
            pill.child(div().flex_none().text_color(theme.muted).child("|"))
        })
        .child(model_half)
        .into_any_element()
    }

    /// The pill's agent, model and effort labels, the model by its display name.
    pub(super) fn pill_parts(&self) -> [Option<String>; 3] {
        pill_parts(&self.state.runtime, self.model_label())
    }

    /// The chosen model's display name: the catalog's, else the one the chat gave, and when
    /// neither is more than the bare id, a readable label made from the id. Never the raw id.
    pub(super) fn model_label(&self) -> Option<String> {
        let chosen = self.state.runtime.model.as_ref()?;
        let named = |label: &str| !label.is_empty() && label != chosen.id && !label.ends_with('/');
        self.runtime_model()
            .map(|model| model.label.as_str())
            .filter(|&label| named(label))
            .or_else(|| named(chosen.label.as_str()).then_some(chosen.label.as_str()))
            .map(str::to_owned)
            .or_else(|| Some(readable_model(&chosen.id)).filter(|label| !label.is_empty()))
    }

    /// "Provider/" for the open pill: the provider's display name, or nothing for a pool or a
    /// chat without a model.
    pub(super) fn provider_prefix(&self) -> String {
        let view = &self.state.runtime;
        if view.model.is_none() {
            return String::new();
        }
        let provider = self
            .runtime_model()
            .map_or(view.provider.as_str(), |model| model.provider());
        match provider {
            "" | "Pools" => String::new(),
            provider => format!("{}/", group_label(provider)),
        }
    }

    /// The panel: the agent list, or the provider strip, the model list and the effort column,
    /// with the speeds under them.
    fn runtime_panel(
        &self,
        panel: Category,
        theme: Theme,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let models = panel == Category::Model;
        let efforts = if models {
            self.effort_choices()
        } else {
            &[][..]
        };
        // Settings pickers save no speed, so their panels have no foot.
        let speeds = if models && !self.field {
            speed_options(
                self.runtime_model()
                    .map_or(&[][..], |model| model.speeds.as_slice()),
            )
        } else {
            Vec::new()
        };
        let (width, height) = panel_size(!efforts.is_empty(), viewport);
        let mut body = div().flex().flex_row().flex_1().min_h_0();
        if models {
            body = body.child(self.provider_strip(theme, cx));
        }
        body = body.child(self.list(panel, theme, cx));
        if !efforts.is_empty() {
            body = body.child(self.effort_column(efforts, theme, cx));
        }
        dropdown::surface(theme)
            .id("runtime-panel")
            .debug_selector(|| "runtime-panel".into())
            .p_0()
            .w(width)
            .h(height)
            .overflow_hidden()
            .child(body)
            .when(!speeds.is_empty(), |panel| {
                panel.child(self.speed_foot(&speeds, theme, cx))
            })
            .into_any_element()
    }

    /// The search field and the rows of a panel (the mock's .runtime-panel-main).
    fn list(&self, panel: Category, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.visible_choices(panel, cx);
        let mut main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p(px(4.))
            .child(search_field(&self.search, theme));
        let searching = !self.search.read(cx).text().trim().is_empty();
        let models = panel == Category::Model;
        if models && !searching {
            if let Some(group) = self.model_provider.as_deref() {
                main = main.child(group_name(group_label(group), theme));
            }
        }
        let favorites = models && self.model_provider.as_deref() == Some("Favorites");
        let catalog_message = match self.state.model_catalog {
            _ if !models => None,
            ModelCatalogStatus::Loading => Some(LOADING_MODELS),
            ModelCatalogStatus::Incomplete => {
                if self
                    .state
                    .models
                    .as_ref()
                    .is_some_and(|models| !models.is_empty())
                {
                    Some("Some models couldn't load.")
                } else {
                    Some("Couldn't load models.")
                }
            }
            _ => None,
        };
        if catalog_message == Some(LOADING_MODELS) {
            main = main.child(crate::motion::loading(LOADING_MODELS, theme));
        } else if let Some(message) = catalog_message {
            main = main.child(
                div()
                    .flex_none()
                    .p(px(8.))
                    .text_size(px(TEXT_SMALL))
                    .text_color(theme.muted)
                    .child(message),
            );
        }
        if favorites && self.favorite_load_error {
            main = main.child(
                div()
                    .flex_none()
                    .px(px(8.))
                    .py(px(6.))
                    .text_size(px(TEXT_SMALL))
                    .text_color(theme.danger)
                    .child("Couldn't load favorites."),
            );
        }
        // Keeping the highlighted row in view scrolls this list only, never the chat behind it.
        let mut results = div()
            .id("runtime-results")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.runtime_scroll);
        if rows.is_empty()
            && catalog_message.is_none()
            && !(favorites && self.favorite_load_error)
            && (searching || !models || favorites && self.favorite_models.is_some())
        {
            results = results.child(
                div()
                    .p(px(8.))
                    .text_size(px(TEXT_SMALL))
                    .line_height(px(18.))
                    .text_color(theme.secondary)
                    .child(if favorites && !searching {
                        format!(
                            "No favorites yet. Press {} on a model to add it.",
                            chord("D")
                        )
                    } else {
                        "No results found.".to_owned()
                    }),
            );
        }
        let chosen_agent = self
            .state
            .runtime
            .agent
            .as_ref()
            .map(|agent| agent.id.as_str());
        let mut last_provider: Option<String> = None;
        for (index, choice) in rows.into_iter().enumerate() {
            // Searching crosses providers: each provider's results sit under its name.
            if let (true, VisibleChoice::Model(model)) = (searching, &choice) {
                if last_provider.as_deref() != Some(model.provider()) {
                    last_provider = Some(model.provider().to_owned());
                    results = results.child(
                        group_name(group_label(model.provider()), theme).mt(px(if index > 0 {
                            8.
                        } else {
                            2.
                        })),
                    );
                }
            }
            let (label, details, is_chosen) = match choice {
                VisibleChoice::Inherit(label) => (
                    label.to_owned(),
                    [None, None, None],
                    self.state
                        .runtime
                        .model
                        .as_ref()
                        .is_none_or(|model| model.id.is_empty()),
                ),
                VisibleChoice::Model(model) => {
                    let details = [
                        model.account_label.clone(),
                        model.notice.clone(),
                        model.stale.then(|| "Last loaded result.".to_owned()),
                    ];
                    (
                        model.label.clone(),
                        details,
                        self.matches_runtime_model(model),
                    )
                }
                VisibleChoice::Other(choice) => (
                    choice.label.clone(),
                    [None, None, None],
                    chosen_agent == Some(choice.id.as_str()),
                ),
            };
            results = results.child(option_row(
                panel,
                index,
                choice.event(panel),
                label,
                is_chosen,
                !self.effort_focus && self.highlighted == index,
                details,
                theme,
                cx,
            ));
        }
        main.child(results)
    }

    /// The effort column (.runtime-side): a head naming the model, then its levels. Picking one
    /// closes the panel.
    fn effort_column(
        &self,
        efforts: &[Choice],
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let chosen = self
            .state
            .runtime
            .effort
            .as_ref()
            .map(|effort| effort.id.as_str());
        let stale = self.runtime_model().is_some_and(|model| model.stale);
        let mut rows = div()
            .id("runtime-efforts")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for (index, effort) in efforts.iter().enumerate() {
            rows = rows.child(option_row(
                Category::Effort,
                index,
                Some(ComposerEvent::Effort(effort.id.clone())),
                effort.label.clone(),
                chosen == Some(effort.id.as_str()),
                self.effort_focus && self.effort_highlight == index,
                [None, None, None],
                theme,
                cx,
            ));
        }
        div()
            .debug_selector(|| "runtime-effort".into())
            .flex()
            .flex_col()
            .flex_none()
            .w(px(EFFORT_WIDTH))
            .min_h_0()
            .p(px(4.))
            .border_l_1()
            .border_color(theme.line)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .h(px(32.))
                    .mb(px(4.))
                    .px(px(8.))
                    .text_size(px(TEXT_SMALL))
                    .text_color(theme.secondary)
                    .child(div().flex_none().child("Effort"))
                    .children(self.model_label().map(|label| {
                        div()
                            .min_w_0()
                            .ml_auto()
                            .text_color(theme.muted)
                            .single_line()
                            .child(label)
                    })),
            )
            .when(stale, |column| {
                column.child(
                    div()
                        .flex_none()
                        .px(px(8.))
                        .pb(px(4.))
                        .text_size(px(TEXT_SMALL))
                        .text_color(theme.muted)
                        .child("Showing last loaded effort choices."),
                )
            })
            .child(rows)
    }

    /// The speeds along the panel's foot: Standard, and Fast with its zap. Picking one keeps the
    /// panel open.
    fn speed_foot(
        &self,
        speeds: &[SpeedVariant],
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let current = self.state.speed.resolve();
        div()
            .debug_selector(|| "runtime-speeds".into())
            .flex()
            .flex_row()
            .flex_none()
            .gap(px(2.))
            .p(px(6.))
            .border_t_1()
            .border_color(theme.line)
            .children(speeds.iter().map(|&speed| {
                let pressed = current == speed;
                let fill = if pressed {
                    theme.selected
                } else {
                    gpui::transparent_black()
                };
                let ink = if pressed { theme.text } else { theme.secondary };
                crate::motion::feedback(
                    div().id(SharedString::from(format!(
                        "runtime-speed-{}",
                        speed_label(speed)
                    ))),
                    fill,
                    fill,
                    fill,
                    theme.motion,
                )
                .foreground(ink, theme.text, theme.text)
                .focus_outline(theme.accent)
                .focus_outline_style(2., -2., 7.)
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.))
                .h(px(26.))
                .px(px(10.))
                .rounded(px(7.))
                .text_size(px(TEXT_SMALL))
                .cursor_pointer()
                .when(speed == SpeedVariant::Fast, |button| {
                    button.colored_child(ink, theme.text, theme.text, |ink| {
                        icons::icon(icons::ZAP, px(12.), ink).into_any_element()
                    })
                })
                .child(speed_label(speed))
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.choose_speed(speed, cx)),
                )
            }))
    }

    pub(super) fn model_groups(&self) -> Vec<String> {
        let mut providers: Vec<_> = self
            .state
            .models
            .iter()
            .flatten()
            .map(|model| model.provider().to_owned())
            .collect();
        providers.sort();
        providers.dedup();
        providers.retain(|provider| provider != "Pools");
        let mut groups = vec!["Favorites".to_owned()];
        groups.extend(providers);
        if self
            .state
            .models
            .iter()
            .flatten()
            .any(|model| model.provider() == "Pools")
        {
            groups.push("Pools".into());
        }
        groups
    }

    fn provider_strip(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut strip = div()
            .id("model-providers")
            .flex_none()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .w(px(44.))
            .py(px(8.))
            .border_r_1()
            .border_color(theme.line);
        for (index, provider) in self.model_groups().into_iter().enumerate() {
            // Favorites sit apart from the providers, over a short rule.
            if index == 1 {
                strip = strip.child(div().flex_none().w(px(24.)).h(px(1.)).bg(theme.line));
            }
            let selected = self.model_provider.as_deref() == Some(provider.as_str())
                && self.search.read(cx).text().trim().is_empty();
            let color = if selected {
                theme.text
            } else {
                theme.secondary
            };
            let logo = match provider.as_str() {
                "Favorites" => icons::icon(icons::STAR, px(16.), color).into_any_element(),
                "Pools" => icons::icon(icons::LAYERS, px(16.), color).into_any_element(),
                _ => gpui::svg()
                    .path(SharedString::from(format!("providers/{provider}.svg")))
                    .size(px(18.))
                    .text_color(color)
                    .into_any_element(),
            };
            strip = strip.child(
                div()
                    .id(SharedString::from(format!("provider-{provider}")))
                    .size(px(32.))
                    .flex_none()
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.))
                    .text_color(theme.secondary)
                    .when(selected, |row| {
                        row.bg(theme.selected).text_color(theme.text)
                    })
                    .hover(|style| style.bg(theme.selected))
                    .cursor_pointer()
                    .tooltip(crate::tooltip::text(group_label(&provider)))
                    .child(logo)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.pick_group(provider.clone(), cx);
                        window.focus(&this.search.read(cx).focus_handle(cx));
                    })),
            );
        }
        strip.into_any_element()
    }

    /// Shows a provider group's models from the start, with the search cleared.
    pub(super) fn pick_group(&mut self, group: String, cx: &mut Context<Self>) {
        self.model_provider = Some(group);
        self.effort_focus = false;
        self.reset_highlight();
        self.search.update(cx, |search, cx| search.set_text("", cx));
        cx.notify();
    }

    fn matches_runtime_model(&self, model: &ModelChoice) -> bool {
        let view = &self.state.runtime;
        view.model.as_ref().is_some_and(|choice| {
            model.matches_runtime(&view.provider, &choice.id, view.model_selection.as_ref())
        })
    }

    pub(super) fn runtime_model(&self) -> Option<&ModelChoice> {
        self.state
            .models
            .iter()
            .flatten()
            .find(|model| self.matches_runtime_model(model))
    }

    /// The chosen model's effort levels; empty when it has none or is not in the catalog yet.
    pub(super) fn effort_choices(&self) -> &[Choice] {
        self.runtime_model()
            .map_or(&[][..], |model| model.efforts.as_slice())
    }

    /// The group a Model panel opens on: the chosen model's provider (Pools for a pool), or
    /// Favorites when no model is chosen.
    pub(super) fn opening_group(&self) -> String {
        let view = &self.state.runtime;
        match (self.runtime_model(), view.model.as_ref()) {
            (Some(model), _) => model.provider().to_owned(),
            (None, Some(_)) if !view.provider.is_empty() => view.provider.clone(),
            _ => "Favorites".to_owned(),
        }
    }

    /// The row a panel highlights as it opens: the current choice, else the first row.
    pub(super) fn chosen_row(&self, panel: Category, cx: &App) -> usize {
        let view = &self.state.runtime;
        self.visible_choices(panel, cx)
            .iter()
            .position(|choice| match choice {
                VisibleChoice::Inherit(_) => {
                    view.model.as_ref().is_none_or(|model| model.id.is_empty())
                }
                VisibleChoice::Model(model) => self.matches_runtime_model(model),
                VisibleChoice::Other(choice) => view
                    .agent
                    .as_ref()
                    .is_some_and(|agent| agent.id == choice.id),
            })
            .unwrap_or(0)
    }

    /// The effort level highlighted as the column takes the keyboard: the current one, else the
    /// first.
    pub(super) fn chosen_effort(&self) -> usize {
        let chosen = self.state.runtime.effort.as_ref();
        self.effort_choices()
            .iter()
            .position(|effort| chosen.is_some_and(|chosen| chosen.id == effort.id))
            .unwrap_or(0)
    }

    /// The rows a list shows: the ones its search and provider selection match.
    pub(super) fn visible_choices(&self, category: Category, cx: &App) -> Vec<VisibleChoice<'_>> {
        let query = self.search.read(cx).text().trim().to_lowercase();
        if category == Category::Agent {
            return self
                .state
                .agents
                .iter()
                .flatten()
                .filter(|row| query.is_empty() || row.label.to_lowercase().contains(&query))
                .map(VisibleChoice::Other)
                .collect();
        }
        let group = self.model_provider.as_deref();
        let favorites: std::collections::HashSet<_> =
            if group == Some("Favorites") && query.is_empty() {
                self.favorite_models
                    .iter()
                    .flatten()
                    .filter_map(|key| key.split_once('/'))
                    .collect()
            } else {
                Default::default()
            };
        let inherit = self
            .state
            .inherit
            .as_deref()
            .filter(|label| query.is_empty() || label.to_lowercase().contains(&query))
            .map(VisibleChoice::Inherit);
        inherit
            .into_iter()
            .chain(
                self.state
                    .models
                    .iter()
                    .flatten()
                    .filter(|model| {
                        if query.is_empty() {
                            match group {
                                None => true,
                                Some("Favorites") => {
                                    favorites.contains(&(model.provider(), model.id.as_str()))
                                }
                                Some(provider) => provider == model.provider(),
                            }
                        } else {
                            model_matches_search(model, &query)
                        }
                    })
                    .map(VisibleChoice::Model),
            )
            .collect()
    }
}

/// The panel's size: 360 by 392, 568 wide with the effort column, smaller only when the window
/// has no room.
pub(super) fn panel_size(with_effort: bool, viewport: Size<Pixels>) -> (Pixels, Pixels) {
    let width = if with_effort {
        PANEL_WIDTH_WITH_EFFORT
    } else {
        PANEL_WIDTH
    };
    (
        (viewport.width - px(EDGE_ROOM)).max(px(0.)).min(px(width)),
        (viewport.height - px(EDGE_ROOM))
            .max(px(0.))
            .min(px(PANEL_HEIGHT)),
    )
}

/// Match the label or any part of the provider/model key without building the key.
fn model_matches_search(model: &ModelChoice, query: &str) -> bool {
    if model.label.to_lowercase().contains(query)
        || model
            .account_label
            .as_ref()
            .is_some_and(|account| account.to_lowercase().contains(query))
    {
        return true;
    }
    let provider = model.provider().to_lowercase();
    let id = model.id.to_lowercase();
    provider.contains(query)
        || id.contains(query)
        || query
            .split_once('/')
            .is_some_and(|(prefix, suffix)| provider.ends_with(prefix) && id.starts_with(suffix))
}

/// One row of a list: the label, its Ctrl+N key for the first nine agents and models, and a check
/// on the chosen row. The highlighted row, which the pointer is over or the keyboard moved to,
/// takes the hover fill.
#[allow(clippy::too_many_arguments)]
fn option_row(
    category: Category,
    index: usize,
    event: Option<ComposerEvent>,
    label: String,
    chosen: bool,
    highlighted: bool,
    details: [Option<String>; 3],
    theme: Theme,
    cx: &mut Context<Composer>,
) -> impl IntoElement {
    crate::motion::feedback(
        div().id(SharedString::from(format!(
            "runtime-{}-option-{index}",
            category.name()
        ))),
        if highlighted {
            theme.hover
        } else {
            gpui::transparent_black()
        },
        theme.hover,
        theme.hover,
        theme.motion,
    )
    .foreground(theme.text, theme.text, theme.text)
    .flex_none()
    .flex()
    .flex_row()
    .items_center()
    .gap(px(8.))
    .min_h(px(ROW))
    .px(px(8.))
    .py(px(5.))
    .rounded(px(MENU_ROW_RADIUS))
    .text_size(px(13.))
    .text_color(theme.text)
    .cursor_pointer()
    .line_height(px(18.))
    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
        // The effort column has its hover fill only; the list keeps its highlight.
        if *hovered && category != Category::Effort {
            this.highlight(index, cx);
        }
    }))
    .child(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .child(div().single_line().child(label))
            .children(details.into_iter().flatten().map(|detail| {
                div()
                    .text_size(px(TEXT_SMALL))
                    .text_color(theme.secondary)
                    .child(detail)
            })),
    )
    .when(category != Category::Effort && index < 9, |row| {
        row.child(
            div()
                .flex_none()
                .px(px(5.))
                .py(px(1.))
                .rounded(px(5.))
                .bg(theme.selected)
                .text_size(px(TEXT_SMALL))
                .line_height(px(16.))
                .text_color(theme.muted)
                .child(chord(&(index + 1).to_string())),
        )
    })
    .child(
        div()
            .flex_none()
            .w(px(16.))
            .flex()
            .justify_center()
            .when(chosen, |slot| {
                slot.child(icons::icon(icons::CHECK, px(13.), theme.secondary))
            }),
    )
    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
        if let Some(event) = event.clone() {
            this.choose_runtime(event, window, cx);
        }
    }))
}

/// The panel's search field (the mock's SearchField menu): a 14px glyph 12px in, the text at
/// 34px, no box, a hairline under it.
pub(super) fn search_field(search: &Entity<TextInput>, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_none()
        .h(px(ROW))
        .mb(px(4.))
        .pl(px(12.))
        .pr(px(8.))
        .gap(px(8.))
        .border_b_1()
        .border_color(theme.line)
        .text_color(theme.muted)
        .child(icons::icon(icons::SEARCH, px(14.), theme.muted))
        .child(
            div()
                .flex_1()
                .min_w(px(104.))
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(theme.text)
                .child(search.clone()),
        )
}

/// The model picker's group heading (the mock's .runtime-group-name): 11/500 muted.
pub(super) fn group_name(label: String, theme: Theme) -> Div {
    div()
        .flex_none()
        .mt(px(4.))
        .mx(px(8.))
        .mb(px(2.))
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.muted)
        .child(label)
}

/// A provider group's display name; Favorites and Pools name themselves.
fn group_label(group: &str) -> String {
    match group {
        "Favorites" | "Pools" => group.to_owned(),
        provider => {
            let label = provider_label(provider);
            if label.is_empty() {
                provider.to_owned()
            } else {
                label.to_owned()
            }
        }
    }
}

/// A command chord as the mock writes it: Ctrl+1, or ⌘1 on macOS.
pub(super) fn chord(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("\u{2318}{key}")
    } else {
        format!("Ctrl+{key}")
    }
}

/// Display names belong in labels; ids still identify catalog rows and favorites.
fn provider_label(provider: &str) -> &str {
    if provider == "Pools" {
        return provider;
    }
    kanto_contracts::providers::inventory::find_provider(provider)
        .map_or("", |provider| provider.label)
}

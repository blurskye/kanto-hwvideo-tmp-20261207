use super::*;
use crate::composer::ModelChoice;
use gpui::{size, AppContext, Entity, TestAppContext, VisualTestContext};
use kanto_contracts::providers::{catalog::ModelProtocol, pools::ModelSelection};
use std::cell::RefCell;

fn model(provider: &str, id: &str) -> ModelChoice {
    ModelChoice {
        id: id.into(),
        label: id.into(),
        notice: None,
        account_label: None,
        stale: false,
        context_window: None,
        efforts: vec![],
        speeds: vec![],
        selection: Some(ModelSelection::Direct {
            provider_id: provider.into(),
            account_id: format!("{provider}-account"),
            model_id: id.into(),
            protocol: ModelProtocol::OpenAiResponses,
        }),
    }
}

fn choice(id: &str, label: &str) -> Choice {
    Choice {
        id: id.into(),
        label: label.into(),
    }
}

/// A chat on provider "a", model "m" with Low/High efforts and both speeds, effort High.
fn chat_on_a_model(composer: &mut Composer) {
    let mut chosen = model("a", "m");
    chosen.label = "Model M".into();
    chosen.efforts = vec![choice("low", "Low"), choice("high", "High")];
    chosen.speeds = vec![SpeedVariant::Normal, SpeedVariant::Fast];
    composer.state.models = Some(vec![model("a", "other"), chosen, model("b", "x")]);
    composer.state.runtime.provider = "a".into();
    composer.state.runtime.model = Some(choice("m", "m"));
    composer.state.runtime.effort = Some(choice("high", "High"));
    composer.state.agents = Some(vec![
        choice("main", "Main"),
        choice("scout", "Scout"),
        choice("writer", "Writer"),
    ]);
    composer.state.runtime.agent = Some(choice("scout", "Scout"));
}

fn watch(
    composer: &Entity<Composer>,
    cx: &mut VisualTestContext,
) -> Rc<RefCell<Vec<ComposerEvent>>> {
    let events = Rc::new(RefCell::new(Vec::new()));
    let seen = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(composer, move |_, event: &ComposerEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
        .detach()
    });
    events
}

#[gpui::test]
fn provider_strip_filters_models_and_search_crosses_providers(cx: &mut TestAppContext) {
    let composer = cx.new(Composer::new);
    composer.update(cx, |composer, cx| {
        composer.state.models = Some(vec![model("a", "same"), model("b", "same")]);
        composer.model_provider = Some("a".into());
        let rows = composer.visible_choices(Category::Model, cx);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].key(), "a/same");
        composer
            .search
            .update(cx, |search, cx| search.set_text("same", cx));
        let rows = composer.visible_choices(Category::Model, cx);
        assert_eq!(
            rows.iter().map(VisibleChoice::key).collect::<Vec<_>>(),
            ["a/same", "b/same"]
        );
        composer
            .search
            .update(cx, |search, cx| search.set_text("b/", cx));
        assert_eq!(
            composer.visible_choices(Category::Model, cx)[0].key(),
            "b/same"
        );
    });
}

#[gpui::test]
fn favorites_and_pools_are_groups_without_losing_exact_routes(cx: &mut TestAppContext) {
    let composer = cx.new(Composer::new);
    composer.update(cx, |composer, cx| {
        let pool = ModelChoice {
            id: "pool-id/alias-id".into(),
            label: "Research / Fast".into(),
            selection: Some(ModelSelection::PoolAlias {
                pool_id: "pool-id".into(),
                alias_id: "alias-id".into(),
                revision: 7,
            }),
            ..model("x", "y")
        };
        composer.state.models = Some(vec![model("a", "same"), model("b", "same"), pool]);
        composer.favorite_models =
            Some(["b/same".to_owned(), "Pools/pool-id/alias-id".to_owned()].into());
        composer.model_provider = Some("Favorites".into());
        assert_eq!(composer.model_groups(), ["Favorites", "a", "b", "Pools"]);
        let rows = composer.visible_choices(Category::Model, cx);
        assert_eq!(
            rows.iter().map(VisibleChoice::key).collect::<Vec<_>>(),
            ["b/same", "Pools/pool-id/alias-id"]
        );
        composer.model_provider = Some("Pools".into());
        let rows = composer.visible_choices(Category::Model, cx);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].key(), "Pools/pool-id/alias-id");
        assert_eq!(
            composer.state.models.as_ref().unwrap()[2].selection,
            Some(ModelSelection::PoolAlias {
                pool_id: "pool-id".into(),
                alias_id: "alias-id".into(),
                revision: 7,
            })
        );
    });
}

#[gpui::test]
fn catalogs_are_not_cut_off_after_ten_models(cx: &mut TestAppContext) {
    let composer = cx.new(Composer::new);
    composer.update(cx, |composer, cx| {
        composer.model_provider = Some("a".into());
        composer.state.models = Some(
            (0..25)
                .map(|index| model("a", &index.to_string()))
                .collect(),
        );
        assert_eq!(composer.visible_choices(Category::Model, cx).len(), 25);
    });
}

#[test]
fn the_panels_are_the_mocks_size() {
    let roomy = size(px(1280.), px(900.));
    assert_eq!(panel_size(false, roomy), (px(360.), px(392.)));
    assert_eq!(panel_size(true, roomy), (px(568.), px(392.)));
    assert_eq!(PANEL_WIDTH_WITH_EFFORT, PANEL_WIDTH + EFFORT_WIDTH);
    // Smaller only when the window has no room.
    assert_eq!(
        panel_size(true, size(px(400.), px(300.))),
        (px(376.), px(276.))
    );
    assert_eq!(Category::Agent.placeholder(), "Search agents…");
    assert_eq!(Category::Model.placeholder(), "Search models…");
    assert_eq!(Category::Effort.panel(), Category::Model);
}

#[gpui::test]
fn each_half_of_the_pill_opens_its_own_panel(cx: &mut TestAppContext) {
    let (composer, cx) = cx.add_window_view(|_, cx| Composer::new(cx));
    composer.update_in(cx, |composer, window, cx| {
        chat_on_a_model(composer);
        composer.toggle_panel(Category::Agent, window, cx);
        assert!(composer.menu == Some(Menu::Runtime(Category::Agent)));
        // The current agent is highlighted, and agents have Ctrl+N keys and a search too.
        assert_eq!(composer.highlighted, 1);
        assert!(composer.search.read(cx).focus_handle(cx).is_focused(window));
        composer.toggle_panel(Category::Model, window, cx);
        assert!(composer.menu == Some(Menu::Runtime(Category::Model)));
        assert_eq!(composer.model_provider.as_deref(), Some("a"));
        assert_eq!(composer.highlighted, 1);
        assert!(!composer.effort_focus);
        // The open half closes its own panel.
        composer.toggle_panel(Category::Model, window, cx);
        assert!(composer.menu.is_none());
    });
}

#[gpui::test]
fn a_shortcut_opens_a_panel_and_escape_restores_typing(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let (composer, cx) = cx.add_window_view(|_, cx| Composer::new(cx));
    composer.update_in(cx, |composer, window, cx| {
        composer.set_text("draft", cx);
        composer
            .input
            .update(cx, |input, cx| input.select_all_text(cx));
        for category in [Category::Agent, Category::Effort, Category::Model] {
            composer.choose_category(category, window, cx);
            assert!(composer.menu == Some(Menu::Runtime(category.panel())));
            assert!(composer.search.read(cx).focus_handle(cx).is_focused(window));
            assert!(composer.escape(window, cx));
            assert!(composer.menu.is_none());
            assert!(composer.input.read(cx).focus_handle(cx).is_focused(window));
            assert_eq!(composer.text(cx), "draft");
            composer.input.update(cx, |input, cx| {
                assert_eq!(
                    input.selected_text_range(false, window, cx).unwrap().range,
                    0..5
                );
            });
        }
    });
}

#[gpui::test]
fn the_effort_column_picks_and_closes(cx: &mut TestAppContext) {
    let (composer, cx) = cx.add_window_view(|_, cx| Composer::new(cx));
    let events = watch(&composer, cx);
    composer.update_in(cx, |composer, window, cx| {
        chat_on_a_model(composer);
        assert_eq!(composer.effort_choices().len(), 2);
        // Effort opens the Model panel with the keyboard on the current level.
        composer.choose_category(Category::Effort, window, cx);
        assert!(composer.menu == Some(Menu::Runtime(Category::Model)));
        assert!(composer.effort_focus);
        assert_eq!(composer.effort_highlight, 1);
        // Left goes back to the list, Right into the column again.
        assert!(composer.runtime_arrow(false, cx));
        assert!(!composer.effort_focus);
        assert!(composer.runtime_arrow(true, cx));
        assert!(composer.effort_focus);
        composer.move_highlight(-1, cx);
        assert_eq!(composer.effort_highlight, 0);
        composer.submit_search(cx);
        assert!(composer.menu.is_none());
    });
    cx.run_until_parked();
    assert_eq!(
        events.borrow().last(),
        Some(&ComposerEvent::Effort("low".into()))
    );
}

#[gpui::test]
fn without_efforts_right_walks_the_providers(cx: &mut TestAppContext) {
    let (composer, cx) = cx.add_window_view(|_, cx| Composer::new(cx));
    composer.update_in(cx, |composer, window, cx| {
        composer.state.models = Some(vec![model("a", "m"), model("b", "x")]);
        composer.state.runtime.provider = "a".into();
        composer.state.runtime.model = Some(choice("m", "M"));
        composer.toggle_panel(Category::Model, window, cx);
        assert!(composer.effort_choices().is_empty());
        assert!(composer.runtime_arrow(true, cx));
        assert_eq!(composer.model_provider.as_deref(), Some("b"));
        assert!(!composer.effort_focus);
        assert!(composer.runtime_arrow(false, cx));
        assert_eq!(composer.model_provider.as_deref(), Some("a"));
        // Typing in the search gives the arrows back to the field.
        composer
            .search
            .update(cx, |search, cx| search.set_text("x", cx));
        assert!(!composer.runtime_arrow(true, cx));
    });
}

#[gpui::test]
fn picking_a_speed_keeps_the_panel_open(cx: &mut TestAppContext) {
    let (composer, cx) = cx.add_window_view(|_, cx| Composer::new(cx));
    let events = watch(&composer, cx);
    composer.update_in(cx, |composer, window, cx| {
        chat_on_a_model(composer);
        composer.toggle_panel(Category::Model, window, cx);
        assert_eq!(
            speed_options(&composer.runtime_model().unwrap().speeds),
            [SpeedVariant::Normal, SpeedVariant::Fast]
        );
        composer.choose_speed(SpeedVariant::Fast, cx);
        assert!(composer.menu == Some(Menu::Runtime(Category::Model)));
        assert_eq!(composer.state.speed, SpeedVariant::Fast);
    });
    cx.run_until_parked();
    assert_eq!(
        *events.borrow().last().unwrap(),
        ComposerEvent::Speed(SpeedVariant::Fast)
    );
}

#[test]
fn speeds_show_only_when_a_model_has_two() {
    use SpeedVariant::{Default, Fast, Normal};
    assert!(speed_options(&[]).is_empty());
    assert!(speed_options(&[Default]).is_empty());
    assert!(speed_options(&[Normal]).is_empty());
    assert_eq!(speed_options(&[Fast, Default, Normal]), [Normal, Fast]);
    assert_eq!(speed_label(Normal), "Standard");
    assert_eq!(speed_label(Default), "Standard");
    assert_eq!(speed_label(Fast), "Fast");
}

#[test]
fn a_model_without_a_name_still_reads_as_one() {
    assert_eq!(readable_model("claude-haiku-5-5"), "Claude Haiku 5.5");
    assert_eq!(
        readable_model("anthropic/claude-sonnet-4-5-20250929"),
        "Claude Sonnet 4.5"
    );
    assert_eq!(readable_model("gpt-5.1-codex"), "GPT 5.1 Codex");
    assert_eq!(readable_model("glm_4"), "GLM 4");
    assert_eq!(readable_model(""), "");
}

#[gpui::test]
fn the_pill_names_the_model_never_its_raw_id(cx: &mut TestAppContext) {
    let composer = cx.new(Composer::new);
    composer.update(cx, |composer, _| {
        composer.state.runtime.provider = "acme".into();
        composer.state.runtime.model = Some(choice("claude-haiku-5-5", "claude-haiku-5-5"));
        assert_eq!(composer.model_label().as_deref(), Some("Claude Haiku 5.5"));
        composer.state.runtime.model = Some(choice("claude-haiku-5-5", "Haiku"));
        assert_eq!(composer.model_label().as_deref(), Some("Haiku"));
        let mut entry = model("acme", "claude-haiku-5-5");
        entry.label = "Claude Haiku".into();
        composer.state.models = Some(vec![entry]);
        assert_eq!(composer.model_label().as_deref(), Some("Claude Haiku"));
        // The open pill's provider reads its name, and a pool has none.
        assert_eq!(composer.provider_prefix(), "acme/");
        composer.state.runtime.model = None;
        assert_eq!(composer.model_label(), None);
        assert_eq!(composer.provider_prefix(), "");
    });
}

#[test]
fn the_pill_leaves_out_an_effort_that_says_nothing() {
    let mut view = RuntimeView {
        agent: Some(choice("kanto", "Kanto")),
        provider: "openai".into(),
        model: Some(choice("gpt-5", "gpt-5")),
        model_selection: None,
        effort: Some(choice("default", "Default")),
    };
    let model = || Some("GPT 5".to_owned());
    assert_eq!(
        pill_parts(&view, model()),
        [Some("Kanto".into()), Some("GPT 5".into()), None]
    );
    view.effort = Some(choice("unavailable", "Unavailable"));
    assert_eq!(pill_parts(&view, model())[2], None);
    view.effort = Some(choice("high", "High"));
    assert_eq!(
        pill_parts(&view, model()),
        [
            Some("Kanto".into()),
            Some("GPT 5".into()),
            Some("High".into())
        ]
    );
}

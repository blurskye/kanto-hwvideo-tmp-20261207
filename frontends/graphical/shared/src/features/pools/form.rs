use super::*;
use crate::primitives::controls::{Fieldset, Input, Select, Textarea};
use kanto_contracts::providers::{
    operations::ProviderOperation, usage::reporting::ResetPolicy, ThinkingVariant,
};
use kanto_frontend_shared::presentation::pools::reset_policy_label;

/// Every event is bound to its mounted editor, not whichever row is now selected.
#[derive(Clone, Copy)]
struct BoundState {
    state: Signal<State>,
    key: Signal<String>,
}
impl std::ops::Deref for BoundState {
    type Target = Signal<State>;
    fn deref(&self) -> &Self::Target {
        &self.state
    }
}
impl BoundState {
    fn with_mut(&mut self, change: impl FnOnce(&mut State)) {
        let key = self.key.peek().clone();
        self.state.with_mut(|state| {
            if state.selected.as_ref() == Some(&key) {
                change(state);
            }
        });
    }
}
#[component]
pub(super) fn PoolEditor(
    state: Signal<State>,
    app: Signal<AppState>,
    editor_key: String,
    active: bool,
    aliases_only: bool,
) -> Element {
    let cleanup_key = editor_key.clone();
    use_drop(move || super::settle_composition(state, &cleanup_key));
    let key = use_signal(|| editor_key);
    use_effect(use_reactive!(|active| {
        if !active {
            super::settle_composition(state, &key.peek());
        }
    }));
    let Some(editor) = state.read().editors.get(&*key.read()).cloned() else {
        return rsx! {};
    };
    let alias_keys = editor.alias_keys.clone();
    let target_keys = editor.target_keys.clone();
    let draft = editor.draft;
    let disabled = !active
        || !editor.source.current()
        || state.read().pending
        || editor.base.as_ref().is_some_and(|p| p.retired);
    let mut state = BoundState { state, key };
    let accounts = account_choices(&app.read(), &state.read());
    rsx! {
        Fieldset { disabled,
            oncompositionstart: move |_| state.with_mut(|s| { if let Some(key) = s.selected.clone() { if let Some(e) = s.editors.get_mut(&key) { e.activity.composition(true); } } }),
            oncompositionend: move |_| state.with_mut(|s| { if let Some(key) = s.selected.clone() { if let Some(e) = s.editors.get_mut(&key) { e.activity.composition(false); } } }),
            div { hidden: aliases_only, inert: aliases_only.then_some("true"),
                h3 { "Pool configuration" }
                label { "Name" Input { value: "{draft.label}", oninput: move |e: FormEvent| state.with_mut(|s| s.set_name(e.value())) } }
                if editor.base.is_none() && !draft.label.trim().is_empty() && state::slug_from_name(&draft.label).is_empty() {
                    label { "Pool slug" Input { value: "{draft.slug}", placeholder: "Lowercase letters, numbers, or dashes", oninput: move |e: FormEvent| state.with_mut(|s| s.set_new_slug(e.value(), false)) } }
                }
                label { "Description" Textarea { rows: "3", value: "{draft.description}",
                    oncompositionstart: move |_| state.with_mut(|s| { if let Some(key) = s.selected.clone() { if let Some(e) = s.editors.get_mut(&key) { e.activity.composition(true); } } }),
                    oncompositionend: move |_| state.with_mut(|s| { if let Some(key) = s.selected.clone() { if let Some(e) = s.editors.get_mut(&key) { e.activity.composition(false); } } }),
                    oninput: move |e: FormEvent| state.with_mut(|s| s.edit(|d| d.description = e.value()))
                } }
                label { Input { r#type: "checkbox", checked: draft.paused, onchange: move |e: FormEvent| state.with_mut(|s| s.edit(|d| d.paused = e.checked())) } "Paused" }
                label { "Pick accounts by"
                    Select { value: strategy_id(draft.strategy), onchange: move |e: FormEvent| state.with_mut(|s| s.edit(|d| d.strategy = parse_strategy(&e.value()))),
                        option { value: "quota", "{kanto_frontend_shared::presentation::pools::routing_strategy_label(RoutingStrategy::QuotaAware)}" } option { value: "ordered", "{kanto_frontend_shared::presentation::pools::routing_strategy_label(RoutingStrategy::Ordered)}" }
                        option { value: "weighted", "{kanto_frontend_shared::presentation::pools::routing_strategy_label(RoutingStrategy::Weighted)}" } option { value: "round-robin", "{kanto_frontend_shared::presentation::pools::routing_strategy_label(RoutingStrategy::RoundRobin)}" }
                        option { value: "reset", "{kanto_frontend_shared::presentation::pools::routing_strategy_label(RoutingStrategy::SoonestReset)}" }
                    }
                }
                details { summary { "Advanced" }
                label { "Try other accounts"
                    Select { value: "{draft.max_alternates}", onchange: move |e: FormEvent| { if let Ok(n) = e.value().parse() { state.with_mut(|s| s.edit(|d| d.max_alternates = n)); } },
                        option { value: "0", "{kanto_frontend_shared::presentation::pools::alternates_label(0)}" } option { value: "1", "{kanto_frontend_shared::presentation::pools::alternates_label(1)}" } option { value: "2", "{kanto_frontend_shared::presentation::pools::alternates_label(2)}" }
                    }
                }
                UnsignedField { state: state.state, form_key: state.key, field: "concurrency", label: "Requests at once", value: u64::from(draft.limits.concurrent_operations), min: 1, max: 256,
                    on_value: move |n| state.with_mut(|s| s.edit(|d| d.limits.concurrent_operations = n as u16))
                }
                UnsignedField { state: state.state, form_key: state.key, field: "attempt-limit", label: "Total attempts (0 = no limit)", value: draft.limits.physical_attempts.unwrap_or(0), min: 0, max: i64::MAX as u64,
                    on_value: move |n| state.with_mut(|s| s.edit(|d| d.limits.physical_attempts = (n > 0).then_some(n))) }
                UnsignedField { state: state.state, form_key: state.key, field: "token-limit", label: "Total tokens (0 = no limit)", value: draft.limits.reserved_tokens.unwrap_or(0), min: 0, max: i64::MAX as u64,
                    on_value: move |n| state.with_mut(|s| s.edit(|d| d.limits.reserved_tokens = (n > 0).then_some(n))) }
                label { "Use a saved reset"
                    Select { value: reset_policy_id(draft.reset_policy), onchange: move |e: FormEvent| state.with_mut(|s| s.edit(|d| d.reset_policy = parse_reset_policy(&e.value()))),
                        for (policy, id) in RESET_POLICIES { option { value: id, "{reset_policy_label(policy)}" } }
                    }
                }
                p { class: "text-xs text-kanto-muted", "Kanto never buys anything." }
                }
                h3 { "Members" }
                for (index, member) in draft.members.iter().enumerate() {
                    div { key: "member-{member.account_id}", class: "pool-member",
                        span { "{member.provider_id} / {member.account_id}" }
                        label { Input { r#type: "checkbox", checked: member.enabled, onchange: move |e: FormEvent| state.with_mut(|s| s.edit(|d| d.members[index].enabled = e.checked())) } "Enabled" }
                        UnsignedField { state: state.state, form_key: state.key, field: format!("member-{}/priority", member.account_id), label: "Priority", value: u64::from(member.priority), min: 0, max: 65535,
                            on_value: move |n| state.with_mut(|s| s.edit(|d| d.members[index].priority = n as u16))
                        }
                        if draft.strategy == RoutingStrategy::Weighted {
                            UnsignedField { state: state.state, form_key: state.key, field: format!("member-{}/weight", member.account_id), label: "Weight", value: u64::from(member.weight), min: 1, max: 1000,
                                on_value: move |n| state.with_mut(|s| s.edit(|d| d.members[index].weight = n as u16))
                            }
                        }
                        Button { onclick: move |_| state.with_mut(|s| s.remove_member(index)), "Remove member" }
                    }
                }
                label { "Add an existing account"
                    Select { value: "", onchange: move |e: FormEvent| {
                        let account = account_choices(&app.peek(), &state.peek()).into_iter().find(|a| a.id == e.value());
                        if let Some(account) = account { state.with_mut(|s| s.edit(|d| { if !d.members.iter().any(|m| m.account_id == account.id) {
                            d.members.push(PoolMember { account_id: account.id, provider_id: account.provider_id, enabled: true, priority: 0, weight: 1 });
                        } })); }
                    }, option { value: "", "Choose saved account" }
                        for account in accounts.iter().filter(|a| !draft.members.iter().any(|m| m.account_id == a.id)) { option { value: "{account.id}", "{account.provider_id} / {account.label}" } }
                    }
                }
                p { "Missing an account? Connect it in Providers & accounts." }
            }
            h3 { "Aliases" }
            p { "List routes that serve the same model. Kanto doesn't check this with the provider." }
            for (alias_index, alias) in draft.aliases.iter().enumerate() {
                section { key: "alias-{alias_keys[alias_index]}", class: "pool-alias", aria_label: "Alias mapping",
                    label { "Alias name" Input { value: "{alias.label}", oninput: move |e: FormEvent| state.with_mut(|s| s.edit(|d| d.aliases[alias_index].label = e.value())) } }
                    label { "Alias slug" Input { value: "{alias.slug}", oninput: move |e: FormEvent| state.with_mut(|s| s.edit(|d| d.aliases[alias_index].slug = e.value())) } }
                    ModelIdentity { value: alias.declared_identity.clone(), on_change: move |value| state.with_mut(|s| s.edit(|d| d.aliases[alias_index].declared_identity = value)) }
                    label { "Operation"
                        Select { value: alias.requirements.operation.id(), onchange: move |e: FormEvent| {
                            if let Some(op) = ProviderOperation::ALL.into_iter().find(|op| op.id() == e.value()) { state.with_mut(|s| s.edit(|d| d.aliases[alias_index].requirements.operation = op)); }
                        }, for operation in ProviderOperation::ALL { option { value: operation.id(), "{operation.label()}" } } }
                    }
                    UnsignedField { state: state.state, form_key: state.key, field: format!("alias-{}/input", alias_keys[alias_index]), label: "Required input tokens", value: alias.requirements.input_tokens, min: 0, max: i64::MAX as u64,
                        on_value: move |n| state.with_mut(|s| s.edit(|d| d.aliases[alias_index].requirements.input_tokens = n))
                    }
                    UnsignedField { state: state.state, form_key: state.key, field: format!("alias-{}/output", alias_keys[alias_index]), label: "Required output tokens", value: alias.requirements.output_tokens, min: 0, max: i64::MAX as u64,
                        on_value: move |n| state.with_mut(|s| s.edit(|d| d.aliases[alias_index].requirements.output_tokens = n))
                    }
                    label { Input { r#type: "checkbox", checked: alias.requirements.tools, onchange: move |e: FormEvent| state.with_mut(|s| s.edit(|d| d.aliases[alias_index].requirements.tools = e.checked())) } "Require tools" }
                    label { Input { r#type: "checkbox", checked: alias.requirements.forced_tool_choice, onchange: move |e: FormEvent| state.with_mut(|s| s.edit(|d| d.aliases[alias_index].requirements.forced_tool_choice = e.checked())) } "Require forced tool choice" }
                    label { "Reasoning effort"
                        Select { value: alias.requirements.reasoning.map(|r| r.label()).unwrap_or("Default"), onchange: move |e: FormEvent| {
                            state.with_mut(|s| s.edit(|d| d.aliases[alias_index].requirements.reasoning = (e.value() != "Default").then(|| ThinkingVariant::from_label(&e.value()))));
                        }, for label in ["Default", "None", "Minimal", "Low", "Medium", "High", "XHigh", "Max"] { option { value: label, "{label}" } } }
                    }
                    for modality in ["image", "audio", "video", "file"] {
                        label { Input { r#type: "checkbox", checked: alias.requirements.input_modalities.iter().any(|m| m == modality), onchange: move |e: FormEvent| state.with_mut(|s| s.edit(|d| {
                            let modalities = &mut d.aliases[alias_index].requirements.input_modalities;
                            if e.checked() { if !modalities.iter().any(|m| m == modality) { modalities.push(modality.into()); } } else { modalities.retain(|m| m != modality); }
                        })) } "Require {modality} input" }
                    }
                    for (target_index, target) in alias.targets.iter().enumerate() {
                        div { key: "target-{target_keys[alias_index][target_index]}", class: "pool-target",
                            label { "Account"
                                Select { value: "{target.account_id}", onchange: move |e: FormEvent| state.with_mut(|s| s.edit(|d| {
                                    let member = d.members.iter().find(|m| m.account_id == e.value()).cloned();
                                    if let Some(member) = member { let target = &mut d.aliases[alias_index].targets[target_index]; target.account_id = member.account_id; target.provider_id = member.provider_id; target.model_id.clear(); }
                                })), for member in &draft.members { option { value: "{member.account_id}", "{member.provider_id} / {member.account_id}" } } }
                            }
                            label { "Exact model"
                                Select { value: "{target.model_id}", onchange: { let account = target.account_id.clone(); let provider = target.provider_id.clone(); move |e: FormEvent| {
                                    let catalog = state.peek().catalog.clone().filter(|c| c.account_id == account && c.provider_id == provider).or_else(|| app.peek().account_catalogs.get(&(provider.clone(), account.clone())).cloned());
                                    if let Some(model) = catalog.and_then(|c| c.models.into_iter().find(|m| m.id == e.value())) { state.with_mut(|s| s.edit(|d| { let target = &mut d.aliases[alias_index].targets[target_index]; target.model_id = model.id; target.protocol = model.protocol; })); }
                                } },
                                    option { value: "{target.model_id}", "{target.model_id} (saved choice)" }
                                    if let Some(catalog) = state.read().catalog.clone().filter(|c| c.account_id == target.account_id && c.provider_id == target.provider_id).or_else(|| app.read().account_catalogs.get(&(target.provider_id.clone(), target.account_id.clone())).cloned()) {
                                        for model in catalog.models.iter().filter(|m| m.id != target.model_id) { option { value: "{model.id}", "{model.label}, {model.id}" } }
                                    }
                                }
                            }
                            small { if target.model_id.is_empty() { "Choose a model; its protocol comes from the catalog." } else { "Protocol: {target.protocol.label()}" } }
                            label { Input { r#type: "checkbox", checked: target.enabled, onchange: move |e: FormEvent| state.with_mut(|s| s.edit(|d| d.aliases[alias_index].targets[target_index].enabled = e.checked())) } "Enabled target" }
                            Button { onclick: move |_| state.with_mut(|s| s.remove_target(alias_index, target_index)), "Remove mapping" }
                        }
                    }
                    Button { disabled: draft.members.is_empty(), onclick: move |_| state.with_mut(|s| s.add_target(alias_index)), "Add mapping" }
                    Button { onclick: move |_| inspect_alias(app, state.state, alias_index), "Check saved eligible routes" }
                    Button { onclick: move |_| state.with_mut(|s| s.remove_alias(alias_index)), "Remove alias" }
                }
            }
            Button { onclick: move |_| state.with_mut(|s| s.add_alias()), "Add alias" }
            details { summary { "Capabilities and defaults" }
                p { "Check routes lists which routes can be used, without sending model requests." }
                p { "Sharing a pool doesn't share account access." }
            }
        }
    }
}
#[component]
pub(super) fn ModelIdentity(
    value: String,
    #[props(default)] class: String,
    on_change: EventHandler<String>,
) -> Element {
    rsx! {
        label { class,
            span { "Same model and version" }
            Input { class: "sk-input", value, oninput: move |event: FormEvent| on_change.call(event.value()) }
        }
    }
}

#[component]
fn UnsignedField(
    mut state: Signal<State>,
    form_key: Signal<String>,
    field: String,
    label: String,
    value: u64,
    min: u64,
    max: u64,
    on_value: EventHandler<u64>,
) -> Element {
    let text = state
        .read()
        .editors
        .get(&*form_key.read())
        .and_then(|e| e.numbers.get(&field))
        .cloned()
        .unwrap_or_else(|| value.to_string());
    let invalid = number(&text, min, max).is_none();
    rsx! {
        label { "{label}"
            Input { r#type: "text", inputmode: "numeric", aria_invalid: invalid, value: text,
                oninput: move |event: FormEvent| {
                    let text = event.value(); let parsed = number(&text, min, max); let key = form_key.peek().clone();
                    if state.peek().selected.as_ref() != Some(&key) { return; }
                    state.with_mut(|s| { if let Some(editor) = s.editors.get_mut(&key) {
                        editor.numbers.insert(field.clone(), text); editor.activity.edited();
                        if parsed.is_some() { editor.invalid_numbers.remove(&field); } else { editor.invalid_numbers.insert(field.clone()); }
                    } });
                    if let Some(value) = parsed { on_value.call(value); }
                }
            }
            if invalid { small { role: "status", "Enter a whole number from {min} to {max}." } }
        }
    }
}
pub(super) fn number(text: &str, min: u64, max: u64) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<u64>().ok().filter(|n| (min..=max).contains(n))
}

#[cfg(test)]
mod tests {
    use super::number;
    #[test]
    fn invalid_numeric_drafts_are_not_clamped_or_normalized() {
        for text in [
            "",
            "-1",
            "1e3",
            " 1",
            "257",
            "日本語",
            "18446744073709551616",
        ] {
            assert_eq!(number(text, 1, 256), None);
        }
        assert_eq!(number("001", 1, 256), Some(1));
        assert_eq!(number("256", 1, 256), Some(256));
    }
}
pub(super) const RESET_POLICIES: [(ResetPolicy, &str); 3] = [
    (ResetPolicy::ManualOnly, "manual"),
    (ResetPolicy::OnAccountExhaustion, "account"),
    (ResetPolicy::OnPoolExhaustion, "pool"),
];

pub(super) fn reset_policy_id(policy: ResetPolicy) -> &'static str {
    RESET_POLICIES
        .into_iter()
        .find_map(|(candidate, id)| (candidate == policy).then_some(id))
        .expect("supported reset policy")
}
pub(super) fn parse_reset_policy(value: &str) -> ResetPolicy {
    RESET_POLICIES
        .into_iter()
        .find_map(|(policy, id)| (id == value).then_some(policy))
        .unwrap_or(ResetPolicy::ManualOnly)
}
pub(super) fn strategy_id(strategy: RoutingStrategy) -> &'static str {
    match strategy {
        RoutingStrategy::QuotaAware => "quota",
        RoutingStrategy::Ordered => "ordered",
        RoutingStrategy::Weighted => "weighted",
        RoutingStrategy::RoundRobin => "round-robin",
        RoutingStrategy::SoonestReset => "reset",
    }
}
pub(super) fn parse_strategy(value: &str) -> RoutingStrategy {
    match value {
        "ordered" => RoutingStrategy::Ordered,
        "weighted" => RoutingStrategy::Weighted,
        "round-robin" => RoutingStrategy::RoundRobin,
        "reset" => RoutingStrategy::SoonestReset,
        _ => RoutingStrategy::QuotaAware,
    }
}

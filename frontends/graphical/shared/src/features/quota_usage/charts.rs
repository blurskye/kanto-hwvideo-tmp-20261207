//! Rust SVG charts with equivalent focusable data tables. No generated samples/JS/eval.
use super::*;

pub(super) type CostKey = (String, CostBasis);

pub(super) fn cost_label(cost: &CostTotal) -> String {
    format!("{} · {}", cost.currency, basis_label(cost.basis))
}

pub(super) fn basis_label(basis: CostBasis) -> &'static str {
    match basis {
        CostBasis::ProviderBilled => "Provider bill",
        CostBasis::EstimatedApi => "API estimate",
        CostBasis::SubscriptionApiEquivalent => "API price for a subscription",
    }
}

pub(super) fn selected_cost<'a>(
    costs: &'a [CostTotal],
    selected: Option<&CostKey>,
) -> Option<&'a CostTotal> {
    selected
        .and_then(|(currency, basis)| {
            costs
                .iter()
                .find(|c| c.currency.as_str() == currency.as_str() && c.basis == *basis)
        })
        .or_else(|| costs.first())
}

pub(super) fn matching_cost<'a>(
    stats: &'a Statistics,
    selected: Option<&CostTotal>,
) -> Option<&'a CostTotal> {
    let selected = selected?;
    stats
        .costs
        .iter()
        .find(|c| c.currency == selected.currency && c.basis == selected.basis)
}

#[component]
pub(super) fn CostSelector(
    costs: Vec<CostTotal>,
    mut selected: Signal<Option<CostKey>>,
) -> Element {
    let chosen = selected_cost(&costs, selected.read().as_ref());
    let index = chosen
        .and_then(|chosen| costs.iter().position(|cost| cost == chosen))
        .unwrap_or(0);
    let options: Vec<_> = costs.iter().map(cost_label).collect();
    rsx! {
        label { class: "usage-cost-choice",
            span { "Cost basis" }
            select { aria_label: "Cost basis", value: "{index}",
                onchange: move |event: FormEvent| {
                    if let Some(cost) = event.value().parse::<usize>().ok().and_then(|i| costs.get(i)) {
                        selected.set(Some((cost.currency.clone(), cost.basis)));
                    }
                },
                for (i, label) in options.iter().enumerate() {
                    option { value: "{i}", "{label}" }
                }
            }
        }
    }
}

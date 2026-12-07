//! How a pool routes its requests, and what its editor offers: the strategies, the alternate
//! bound, the reset policy and the limits, named as the graphical pool settings name them.

use kanto_contracts::providers::{pools::RoutingStrategy, usage::reporting::ResetPolicy};

/// The strategies the pool editor offers, in the order it lists them.
pub const ROUTING_STRATEGIES: [RoutingStrategy; 5] = [
    RoutingStrategy::QuotaAware,
    RoutingStrategy::Ordered,
    RoutingStrategy::Weighted,
    RoutingStrategy::RoundRobin,
    RoutingStrategy::SoonestReset,
];

/// The name a routing strategy shows.
pub fn routing_strategy_label(strategy: RoutingStrategy) -> &'static str {
    match strategy {
        RoutingStrategy::QuotaAware => "Most quota left",
        RoutingStrategy::Ordered => "In order",
        RoutingStrategy::Weighted => "Weighted share",
        RoutingStrategy::RoundRobin => "Take turns",
        RoutingStrategy::SoonestReset => "Soonest reset",
    }
}

/// The words for how many alternate routes a request may try after its first.
pub fn alternates_label(max_alternates: u8) -> &'static str {
    match max_alternates {
        0 => "None",
        1 => "One account",
        _ => "Two accounts",
    }
}

/// The words for when a pool's banked reset is spent on its own.
pub fn reset_policy_label(policy: ResetPolicy) -> &'static str {
    match policy {
        ResetPolicy::ManualOnly => "Manual only",
        ResetPolicy::OnAccountExhaustion => "When the account's quota runs out",
        ResetPolicy::OnPoolExhaustion => "When the pool's quota runs out",
    }
}

/// A limit typed as a number, where 0 means no limit.
pub fn optional_limit(value: u64) -> Option<u64> {
    (value > 0).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_is_no_limit_and_the_choices_are_named() {
        assert_eq!(optional_limit(0), None);
        assert_eq!(optional_limit(7), Some(7));
        assert_eq!(
            routing_strategy_label(RoutingStrategy::QuotaAware),
            "Most quota left"
        );
        assert_eq!(alternates_label(0), "None");
        assert_eq!(alternates_label(2), "Two accounts");
        assert_eq!(reset_policy_label(ResetPolicy::ManualOnly), "Manual only");
        assert_eq!(ROUTING_STRATEGIES.len(), 5);
    }
}

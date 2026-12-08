//! Domain-named task queries: executions, admission writes, budgets, deadline,
//! steering controls and terminal results.
mod budget;
pub(crate) use budget::{
    accept_chat_budget, accepted_deadline, accepted_work_limits, accepted_work_limits_in,
    continue_budget, job_eligible as job_budget_eligible, model_budget_current, require_dispatch,
    require_dispatch_in, require_session_budget, require_session_budget_in,
    reserve as reserve_budget, reserve_model_effect_in, reserve_shared_effect,
    reserve_shared_effect_in, same_database, still_eligible as budget_eligible,
    still_eligible_in as budget_eligible_in, AcceptedChatBudget,
};

pub mod admission;
pub mod deadline;
pub mod delivery;
pub mod limits;
pub mod steering;
pub mod views;

pub use deadline::find_watch;
pub use delivery::{find_result, settle};
pub use limits::{expire, task_for_run};
pub use steering::{list_steering, task_id_for_run, SteeringRow};
pub use views::{
    active_page, find_submission, find_task_view, list_tasks, status_value, task_owner_for_run,
};

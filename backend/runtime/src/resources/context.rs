//! Supplies the runtime-owned handles and configuration to run execution.

use super::*;

impl RuntimeResources {
    pub fn run_context(&self) -> crate::runs::coordinator::RunContext<'_> {
        let context = crate::runs::coordinator::RunContext::new(
            &self.store.database,
            &self.data_dir,
            &self.credential_store,
            &self.credentials,
            self.handles.clone(),
        )
        .with_chat_budget_policy(crate::configuration::chat_budget::policy());
        #[cfg(target_os = "linux")]
        let context = context.with_hooks(
            self.clone(),
            self.hook_installation
                .clone()
                .unwrap_or_else(|| crate::hooks_effects::command_installation(self.clone())),
        );
        context
    }
}

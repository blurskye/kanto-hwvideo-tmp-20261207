//! Narrow backend-only assembly seam to the existing shell supervisor. Not an
//! ingress command API and not a second runner. Parent supplies the callback
//! implemented by execution::command's OWNED authorize-before-spawn path.
use crate::{
    execution::{
        command::{CheckedCommand, CommandResult},
        engine::Engine,
    },
    projects::effect::LiveAuthority,
    resources::RuntimeLifecycle,
};
use std::{fs::File, future::Future, pin::Pin, sync::Arc};
pub type NativeCommandFuture = Pin<Box<dyn Future<Output = anyhow::Result<CommandResult>> + Send>>;
pub type NativeCommandAdapter =
    Arc<dyn Fn(NativeCommandDispatch) -> NativeCommandFuture + Send + Sync>;
pub struct NativeCommandDispatch {
    pub owner: Arc<RuntimeLifecycle>,
    pub lease: File,
    pub command: CheckedCommand,
    /// The run's engine. An adapter must run the command through it, never on the host by default.
    pub engine: Arc<dyn Engine>,
    /// Physical runner polls this AFTER supervisor preflight and immediately
    /// before its final descriptor/lifecycle checks and spawn. No secret output.
    pub authority: LiveAuthority,
    pub cancelled: Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>>,
}

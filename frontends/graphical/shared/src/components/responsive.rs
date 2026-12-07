//! Web presentation changes around retained feature/native-input owners.
//! Native platform identity is never inferred from viewport dimensions.
mod composer;
mod shell;

pub(crate) use crate::components::desktop::composer::RetainedComposer;
pub(crate) use composer::PhoneComposer;
pub(crate) use shell::ResponsiveShell;

//! Saved-script envelope validation. Parsing and execution stay inside the
//! resource-bounded interpreter; publishing never evaluates user code.
use super::Failure;
use kanto_contracts::workflows::Definition;

pub fn validate(definition: &Definition) -> Result<(), Failure> {
    definition.validate().map_err(Failure::Invalid)
}

pub(crate) fn validate_fields(definition: &Definition) -> Result<(), Failure> {
    if definition.title.trim().is_empty()
        || definition.title.len() > 256
        || definition.description.len() > 8192
    {
        return Err(Failure::Invalid(
            "Use a title up to 256 bytes and a description up to 8192 bytes.",
        ));
    }
    if definition.code.trim().is_empty()
        || definition.code.len() > 128 * 1024
        || definition.code.contains('\0')
    {
        return Err(Failure::Invalid(
            "A workflow needs a JavaScript script of 1–131072 bytes without NUL characters.",
        ));
    }
    Ok(())
}

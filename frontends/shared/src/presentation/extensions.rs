//! The kind of an installed extension, as the settings name it.

use kanto_contracts::extension_settings::ExtensionKind;

/// The name of an extension's kind: a plugin, or a set of instructions.
pub fn extension_kind_label(kind: ExtensionKind) -> &'static str {
    match kind {
        ExtensionKind::Wasm => "Plugin",
        ExtensionKind::Instructions => "Instructions",
    }
}

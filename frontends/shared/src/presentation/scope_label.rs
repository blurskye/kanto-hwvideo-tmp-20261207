//! The machine part of the settings header. The web and the native app show the same words when
//! the daemon has no name for this computer.

/// The machine's name for the settings header, or the placeholder when there is none.
pub fn machine_label(machine_name: &str) -> &str {
    if machine_name.trim().is_empty() {
        "Name unavailable"
    } else {
        machine_name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blank_name_shows_the_placeholder() {
        assert_eq!(machine_label(""), "Name unavailable");
        assert_eq!(machine_label("  \t"), "Name unavailable");
        assert_eq!(machine_label("Workstation"), "Workstation");
    }
}

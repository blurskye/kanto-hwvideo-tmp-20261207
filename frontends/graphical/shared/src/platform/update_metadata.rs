//! Provenance embedded by the trusted packaging job, not inferred from source paths.
use kanto_contracts::update_metadata::InstalledBuild;
/// Parent packaging supplies actual version/build/source/target JSON for this
/// artifact. Absence/invalid metadata stays unknown; CARGO_PKG_VERSION is not a
/// replacement. No filesystem, canonical config, process or live network read.
pub(crate) fn packaged_frontend() -> Result<Option<InstalledBuild>, String> {
    option_env!("KANTO_FRONTEND_BUILD_METADATA")
        .map(parse_packaged_frontend)
        .transpose()
}
fn parse_packaged_frontend(raw: &str) -> Result<InstalledBuild, String> {
    if raw.len() > 4096 {
        return Err("This app's version info is too large to read.".into());
    }
    let build: InstalledBuild =
        serde_json::from_str(raw).map_err(|_| "This app's version info is invalid.".to_owned())?;
    if !build.valid() {
        return Err("This app's version info is incomplete.".into());
    }
    Ok(build)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packaging_projection_requires_actual_build_revision_and_target() {
        let raw = r#"{"version":"0.1.0","build_id":"artifact-87","source_revision":"sha256-source","target":"aarch64-linux-android","installed_at":null}"#;
        let build = parse_packaged_frontend(raw).unwrap();
        assert_eq!(build.build_id, "artifact-87");
        assert_eq!(build.target, "aarch64-linux-android");
        assert!(parse_packaged_frontend(r#"{"version":"0.1.0"}"#).is_err());
        assert!(parse_packaged_frontend(&"x".repeat(4097)).is_err());
    }
}

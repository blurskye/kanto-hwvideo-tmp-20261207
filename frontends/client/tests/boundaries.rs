//! Endpoint identity custody stays in the shared leaf owners. Dependency
//! ownership is checked by scripts/check-frontend-boundaries.py.

#[test]
fn endpoint_identity_custody_stays_in_the_shared_leaf_owners() {
    let source = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/machines_client.rs"),
    )
    .expect("machines client source");
    for duplicated in [
        "fn load_or_create_secret",
        "fn write_private",
        "fn random_id",
        "fn unix_timestamp",
    ] {
        assert!(
            !source.contains(duplicated),
            "endpoint custody must use the shared owners, not a client-local {duplicated}"
        );
    }
}

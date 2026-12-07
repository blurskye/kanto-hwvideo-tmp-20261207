use std::fs;

pub fn emit() {
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rustc-check-cfg=cfg(afab_cdylib)");
    if std::env::var("CARGO_PKG_NAME").as_deref() == Ok("agentfox-adblock") {
        println!("cargo:rustc-cfg=afab_cdylib");
    }
    let manifest = fs::read_to_string("Cargo.toml").expect("read manifest");
    let pin = manifest
        .lines()
        .find_map(|line| line.strip_prefix("adblock = \"=")?.strip_suffix('"'))
        .expect("adblock must have an exact version pin");
    assert!(pin.split('.').count() == 3 && pin.bytes().all(|c| c.is_ascii_digit() || c == b'.'));
    println!("cargo:rustc-env=AFAB_ADBLOCK_VERSION={pin}");
}

#[allow(dead_code)] // Also included as a helper by the root build script.
fn main() {
    emit();
}

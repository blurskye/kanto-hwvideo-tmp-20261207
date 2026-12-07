use std::fs;

pub fn emit() {
    println!("cargo:rerun-if-changed=Cargo.toml");
    let manifest = fs::read_to_string("Cargo.toml").expect("read manifest");
    // adblock = "=X.Y.Z" or adblock = { version = "=X.Y.Z", ... }
    let pin = manifest
        .lines()
        .find_map(|line| {
            let pin = line.strip_prefix("adblock = ")?;
            pin[pin.find("\"=")? + 2..].split('"').next()
        })
        .expect("adblock must have an exact version pin");
    assert!(pin.split('.').count() == 3 && pin.bytes().all(|c| c.is_ascii_digit() || c == b'.'));
    println!("cargo:rustc-env=AFAB_ADBLOCK_VERSION={pin}");
}

#[allow(dead_code)] // Also included as a helper by the root build script.
fn main() {
    emit();
}

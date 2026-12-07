fn main() {
    println!("cargo:rerun-if-changed=engine/adblock/build.rs");
    version::emit();
}

// Both binaries derive their wire format from their own exact dependency pin.
mod version {
    include!("engine/adblock/build.rs");
}

//! Puts the app icon into the exe (`assets/icon.res`: icon 1). The MSVC linker takes a `.res` file as it is.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.res");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let folder = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
        // the exe only, not the voice DLLs
        println!("cargo:rustc-link-arg-bins={folder}/assets/icon.res");
    }
}

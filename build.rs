// Embeds the application manifest (Per-Monitor DPI Aware v2, supportedOS,
// activeCodePage UTF-8) straight through the MSVC linker.

fn main() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("islet.manifest");
    println!("cargo:rerun-if-changed=islet.manifest");
    println!("cargo:rerun-if-changed=assets/fonts");
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
        println!("cargo:rustc-link-arg-bins=/OPT:REF,ICF");
    }
}

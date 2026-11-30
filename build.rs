// Embeds the application manifest (Per-Monitor DPI Aware v2, supportedOS,
// common controls v6) straight through the MSVC linker. No resource compiler
// is needed, so the build has zero extra dependencies.

fn main() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("islet.manifest");
    println!("cargo:rerun-if-changed=islet.manifest");
    println!("cargo:rerun-if-changed=assets/fonts");
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
        // Merge identical functions and drop unreferenced data for a smaller exe.
        println!("cargo:rustc-link-arg-bins=/OPT:REF,ICF");
    }
}

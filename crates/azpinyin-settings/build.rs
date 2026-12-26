fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-link-arg-bin=azpinyin-settings=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=azpinyin-settings=/MANIFESTINPUT:{dir}\\settings.manifest");
        println!("cargo:rerun-if-changed=settings.manifest");
    }
}

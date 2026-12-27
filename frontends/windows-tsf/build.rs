use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(kits)
        .ok()?
        .flatten()
        .map(|e| e.path().join("x64").join("rc.exe"))
        .filter(|p| p.is_file())
        .collect();
    versions.sort();
    versions.pop()
}

fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        let out_dir = std::env::var("OUT_DIR").unwrap();
        println!("cargo:rustc-cdylib-link-arg=/DEF:{dir}\\exports.def");
        println!("cargo:rerun-if-changed=exports.def");
        println!("cargo:rerun-if-changed=resources.rc");
        for icon in [
            "azpinyin.ico",
            "mode_zh_dark.ico",
            "mode_zh_light.ico",
            "mode_trad_dark.ico",
            "mode_trad_light.ico",
            "mode_en_dark.ico",
            "mode_en_light.ico",
        ] {
            println!("cargo:rerun-if-changed=../../assets/icons/{icon}");
        }

        if let Some(rc) = find_rc_exe() {
            let res_path = Path::new(&out_dir).join("azpinyin_tsf_res.res");
            let rc_path = Path::new(&dir).join("resources.rc");
            let status = Command::new(rc)
                .args(["/nologo", "/fo"])
                .arg(&res_path)
                .arg(&rc_path)
                .status();
            if status.is_ok_and(|s| s.success()) {
                println!("cargo:rustc-cdylib-link-arg={}", res_path.display());
            } else {
                println!("cargo:warning=rc.exe failed to compile frontends/windows-tsf/resources.rc");
            }
        }
    }
}

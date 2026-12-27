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
        println!("cargo:rustc-link-arg-bin=azpinyin-settings=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=azpinyin-settings=/MANIFESTINPUT:{dir}\\settings.manifest"
        );
        println!("cargo:rerun-if-changed=settings.manifest");
        println!("cargo:rerun-if-changed=resources.rc");
        println!("cargo:rerun-if-changed=../../assets/icons/azpinyin.ico");

        if let Some(rc) = find_rc_exe() {
            let res_path = Path::new(&out_dir).join("azpinyin_settings_res.res");
            let rc_path = Path::new(&dir).join("resources.rc");
            let status = Command::new(rc)
                .args(["/nologo", "/fo"])
                .arg(&res_path)
                .arg(&rc_path)
                .status();
            if status.is_ok_and(|s| s.success()) {
                println!(
                    "cargo:rustc-link-arg-bin=azpinyin-settings={}",
                    res_path.display()
                );
            }
        }
    }
}

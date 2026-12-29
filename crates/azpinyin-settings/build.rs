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

fn resolve_git_short_commit() -> String {
    if let Ok(v) = std::env::var("AZPINYIN_GIT_COMMIT") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "dev".to_string())
}

fn main() {
    println!("cargo:rerun-if-env-changed=AZPINYIN_VERSION");
    println!("cargo:rerun-if-env-changed=AZPINYIN_GIT_COMMIT");
    let app_version = std::env::var("AZPINYIN_VERSION")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    let git_commit = resolve_git_short_commit();
    println!("cargo:rustc-env=AZPINYIN_APP_VERSION={app_version}");
    println!("cargo:rustc-env=AZPINYIN_GIT_COMMIT={git_commit}");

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

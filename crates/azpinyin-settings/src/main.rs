#![cfg_attr(windows, windows_subsystem = "windows")]

mod backend;
#[cfg(windows)]
mod setup_sign;
mod ui_cpui;

use std::env;
use std::path::PathBuf;

use azpinyin_config::AppConfig;
use azpinyin_proto::{send_ipc_request, DaemonRequest};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();

    // Windows NSIS installer/uninstaller zero-PowerShell subcommands must short-circuit
    // before touching any GUI subsystem.
    #[cfg(windows)]
    if let Some(first) = args.first().map(String::as_str) {
        match first {
            "--setup-stop" => {
                setup_sign::graceful_stop_daemon();
                return;
            }
            "--setup-sign" => {
                if let Err(e) = setup_sign::setup_sign_files(&args[1..]) {
                    eprintln!("setup-sign error: {e}");
                    std::process::exit(1);
                }
                return;
            }
            "--setup-cleanup-certs" => {
                setup_sign::cleanup_local_certs();
                return;
            }
            _ => {}
        }
    }

    let mut config_path = backend::resolve_config_path();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--config" if i + 1 < args.len() => {
                i += 1;
                config_path = PathBuf::from(&args[i]);
            }
            "--reset" => {
                let cfg = AppConfig::default();
                cfg.save(&config_path).expect("save default config");
                let _ = send_ipc_request(&DaemonRequest::ReloadConfig);
                println!("Reset config at {}", config_path.display());
                return;
            }
            _ => {}
        }
        i += 1;
    }

    if let Err(e) = ui_cpui::run_cpui_settings(config_path) {
        eprintln!("Failed to open azpinyin settings window: {e}");
    }
    backend::cancel_active_gram_download();
}

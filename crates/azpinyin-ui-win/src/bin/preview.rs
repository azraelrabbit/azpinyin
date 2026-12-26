#[cfg(windows)]
fn main() {
    use std::path::Path;
    use std::thread;
    use std::time::Duration;

    use azpinyin_config::AppConfig;
    use azpinyin_proto::{CandidateItem, CaretRect, PopupModel};
    use azpinyin_ui_win::CandidatePopup;

    let cfg = AppConfig::load_or_default(Path::new("data/config.toml"));
    let theme = cfg.resolved_theme();
    println!("Launching Direct2D non-activating popup preview (theme: {})...", theme.name);

    let mut popup = CandidatePopup::new(theme).expect("create Direct2D candidate popup");
    let model = PopupModel {
        visible: true,
        preedit: "yong'Rust'xie'yi'ge'shu'ru'fa".to_string(),
        language_badge: "中".to_string(),
        punct_badge: "En".to_string(),
        candidates: vec![
            CandidateItem {
                label: "1".to_string(),
                text: "用 Rust 写一个输入法".to_string(),
                comment: None,
            },
            CandidateItem {
                label: "2".to_string(),
                text: "用 Rust 写".to_string(),
                comment: None,
            },
            CandidateItem {
                label: "3".to_string(),
                text: "壹仟贰佰元整".to_string(),
                comment: Some("大写金额".to_string()),
            },
            CandidateItem {
                label: "4".to_string(),
                text: "打开 VSCode".to_string(),
                comment: Some("EN".to_string()),
            },
        ],
        highlighted: 0,
        page: 0,
        has_prev_page: false,
        has_next_page: true,
        caret: CaretRect {
            x: 320,
            y: 260,
            width: 2,
            height: 24,
        },
    };
    popup.update(&model);

    for _ in 0..500 {
        popup.pump_messages();
        thread::sleep(Duration::from_millis(10));
    }
    popup.hide();
}

#[cfg(not(windows))]
fn main() {
    println!("azpinyin-ui-preview is Windows-only.");
}

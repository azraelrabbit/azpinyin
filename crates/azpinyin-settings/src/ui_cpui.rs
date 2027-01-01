use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use azpinyin_config::{AppConfig, CandidateLayout, ColorRgba, Theme};
use azpinyin_core::{FuzzyConfig, LanguageMode, PunctuationMode, StateScope, TraditionalStyle};
use azpinyin_lm::UserDict;
use azpinyin_proto::{send_ipc_request, DaemonRequest};
use cpui::{App, Color, FileDialog, Options, Ui};

use crate::backend::{
    self, AboutInfo, DiscoveredGram, GRAM_CATALOG, GramDownloadSnapshot,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Theme,
    General,
    Keymap,
    Fuzzy,
    Lexicon,
    Advanced,
    About,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UserDictTab {
    Learned,
    Deleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MirrorOption {
    Direct,
    GhProxy,
    GhFast,
}

impl MirrorOption {
    fn prefix(self) -> &'static str {
        match self {
            Self::Direct => "",
            Self::GhProxy => "https://gh-proxy.com/",
            Self::GhFast => "https://ghfast.top/",
        }
    }

    fn apply(self, url: &str) -> String {
        let trimmed = url.trim();
        let p = self.prefix();
        if p.is_empty() || !trimmed.starts_with("https://github.com/") {
            trimmed.to_string()
        } else {
            format!("{p}{trimmed}")
        }
    }
}

#[derive(Debug, Clone)]
struct LearnedRow {
    pinyin: String,
    text: String,
    count: u32,
}

struct SettingsApp {
    config_path: PathBuf,
    user_dict_path: PathBuf,
    tab: Tab,
    cfg: AppConfig,

    // Editable list mirrors of BTreeMap fields so editing keys never jumps focus
    app_rules_rows: Vec<(String, String)>,
    custom_phrases_rows: Vec<(String, String)>,
    vmode_snippets_rows: Vec<(String, String)>,

    // Color picker working values (kept in sync with resolved theme / custom overrides)
    color_bg: Color,
    color_hl: Color,
    color_tx: Color,

    // Gram model state
    discovered_grams: BTreeMap<String, DiscoveredGram>,
    gram_mirror: MirrorOption,
    gram_custom_url: String,
    last_dl_active: bool,

    // User dict state
    ud_tab: UserDictTab,
    ud_search: String,
    learned_rows: Vec<LearnedRow>,
    deleted_rows: Vec<(String, String)>,

    // About info
    about: AboutInfo,

    // Pending one-shot toast to show on next ui() pass
    pending_toast: Option<(String, bool)>,
}

impl SettingsApp {
    fn new(config_path: PathBuf) -> Self {
        let user_dict_path = backend::resolve_user_dict_path(&config_path);
        let cfg = AppConfig::load_or_default(&config_path);
        let discovered_grams = backend::scan_installed_grams(&config_path);
        let about = AboutInfo::collect(&config_path, &user_dict_path);

        let mut app = Self {
            config_path,
            user_dict_path,
            tab: Tab::Theme,
            cfg: cfg.clone(),
            app_rules_rows: Vec::new(),
            custom_phrases_rows: Vec::new(),
            vmode_snippets_rows: Vec::new(),
            color_bg: Color::hex(0x20222A),
            color_hl: Color::hex(0x3B82F6),
            color_tx: Color::hex(0xF2F4F8),
            discovered_grams,
            gram_mirror: MirrorOption::Direct,
            gram_custom_url: String::new(),
            last_dl_active: false,
            ud_tab: UserDictTab::Learned,
            ud_search: String::new(),
            learned_rows: Vec::new(),
            deleted_rows: Vec::new(),
            about,
            pending_toast: None,
        };
        app.hydrate_from_cfg(&cfg);
        app.refresh_user_dict();
        app
    }

    fn hydrate_from_cfg(&mut self, cfg: &AppConfig) {
        self.cfg = cfg.clone();
        self.app_rules_rows = cfg
            .app_rules
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        self.custom_phrases_rows = cfg
            .custom_phrases
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        self.vmode_snippets_rows = cfg
            .vmode_snippets
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        self.sync_color_pickers_from_cfg();
    }

    fn sync_color_pickers_from_cfg(&mut self) {
        let resolved = self.cfg.resolved_theme();
        self.color_bg = rgba_to_cpui(resolved.background);
        self.color_hl = rgba_to_cpui(resolved.highlight_bg);
        self.color_tx = rgba_to_cpui(resolved.text);
    }

    fn collect_lists_into_cfg(&mut self) {
        self.cfg.app_rules = self
            .app_rules_rows
            .iter()
            .filter_map(|(k, v)| {
                let key = k.trim().to_ascii_lowercase();
                if key.is_empty() {
                    None
                } else {
                    let val = if v == "zh" { "zh" } else { "en" };
                    Some((key, val.to_string()))
                }
            })
            .collect();

        self.cfg.custom_phrases = self
            .custom_phrases_rows
            .iter()
            .filter_map(|(k, v)| {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim();
                if key.is_empty() || val.is_empty() {
                    None
                } else {
                    Some((key, val.to_string()))
                }
            })
            .collect();

        self.cfg.vmode_snippets = self
            .vmode_snippets_rows
            .iter()
            .filter_map(|(k, v)| {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim();
                if key.is_empty() || val.is_empty() {
                    None
                } else {
                    Some((key, val.to_string()))
                }
            })
            .collect();
    }

    fn enforce_paging_mutex(&mut self) {
        match self.cfg.word_to_char_mode.as_str() {
            "minus_equal" => self.cfg.page_minus_equal = false,
            "brackets" => self.cfg.page_brackets = false,
            _ => {}
        }
    }

    fn refresh_user_dict(&mut self) {
        let ud = backend::load_user_dict(&self.user_dict_path);
        self.learned_rows = ud
            .list_entries()
            .into_iter()
            .take(400)
            .map(|e| LearnedRow {
                pinyin: e.pinyin,
                text: e.text,
                count: e.count,
            })
            .collect();
        self.deleted_rows = ud.list_deleted().into_iter().take(400).collect();
    }

    fn refresh_grams(&mut self) {
        self.discovered_grams = backend::scan_installed_grams(&self.config_path);
    }

    fn refresh_about(&mut self) {
        self.about = AboutInfo::collect(&self.config_path, &self.user_dict_path);
    }

    fn toast_ok(&mut self, msg: impl Into<String>) {
        self.pending_toast = Some((msg.into(), false));
    }

    fn toast_err(&mut self, msg: impl Into<String>) {
        self.pending_toast = Some((msg.into(), true));
    }

    fn save_and_reload(&mut self) {
        self.enforce_paging_mutex();
        self.collect_lists_into_cfg();
        match backend::save_config_and_reload(&self.cfg, &self.config_path) {
            Ok(true) => self.toast_ok("配置已保存并热应用到后台引擎"),
            Ok(false) => self.toast_ok("配置已保存（后台引擎未运行，下次启动生效）"),
            Err(e) => self.toast_err(e),
        }
    }

    fn reset_defaults(&mut self) {
        let def = AppConfig::default();
        self.hydrate_from_cfg(&def);
        match backend::save_config_and_reload(&self.cfg, &self.config_path) {
            Ok(true) => self.toast_ok("已还原默认设置并热应用"),
            Ok(false) => self.toast_ok("已还原默认设置"),
            Err(e) => self.toast_err(e),
        }
    }

    fn handle_file_dialogs(&mut self, ui: &mut Ui<'_>) {
        if let Some([path]) = ui.file_dialog_result("export_ud") {
            let target = path.clone();
            if self.user_dict_path.exists() {
                match std::fs::copy(&self.user_dict_path, &target) {
                    Ok(_) => self.toast_ok(format!("已导出自学习词汇到 {}", target.display())),
                    Err(e) => self.toast_err(format!("导出失败: {e}")),
                }
            } else {
                self.toast_ok("当前尚无自学习词汇记录");
            }
        }
        if let Some([path]) = ui.file_dialog_result("import_ud") {
            let source = path.clone();
            match std::fs::read_to_string(&source) {
                Ok(body) => {
                    if let Some(parent) = self.user_dict_path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    match std::fs::write(&self.user_dict_path, body) {
                        Ok(()) => {
                            let _ = send_ipc_request(&DaemonRequest::ReloadConfig);
                            self.refresh_user_dict();
                            self.toast_ok("已导入自学习词汇并同步到后台引擎");
                        }
                        Err(e) => self.toast_err(format!("导入写入失败: {e}")),
                    }
                }
                Err(e) => self.toast_err(format!("读取导入文件失败: {e}")),
            }
        }
    }

    fn render_sidebar(&mut self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        ui.column()
            .w(212)
            .h_fill()
            .p(14)
            .gap(4)
            .bg(theme.surface)
            .border(1, theme.border)
            .children(|ui| {
                // Brand header
                ui.column().px(6).pb(10).gap(4).children(|ui| {
                    ui.row().gap(8).items_center().children(|ui| {
                        ui.title("azpinyin");
                        ui.row()
                            .px(7)
                            .py(2)
                            .bg(theme.accent.alpha(0.16))
                            .rounded(99)
                            .children(|ui| {
                                ui.text(format!("v{}", self.about.version))
                                    .text_sm()
                                    .text_color(theme.accent)
                                    .font_bold();
                            });
                    });
                    ui.text("纯粹 · 稳定 · 零端口").text_sm().muted();
                });

                ui.sidebar_item(&mut self.tab, Tab::Theme, "外观与主题");
                ui.sidebar_item(&mut self.tab, Tab::General, "常规与状态记忆");
                ui.sidebar_item(&mut self.tab, Tab::Keymap, "按键与导航");
                ui.sidebar_item(&mut self.tab, Tab::Fuzzy, "模糊音规则");
                ui.sidebar_item(&mut self.tab, Tab::Lexicon, "词库与自学习");
                ui.sidebar_item(&mut self.tab, Tab::Advanced, "高级与 V 模式");
                if ui.sidebar_item(&mut self.tab, Tab::About, "关于").clicked() {
                    self.refresh_about();
                }

                ui.spacer();

                ui.column().pt(8).gap(8).children(|ui| {
                    if ui.button("保存并热应用").primary().w_fill().clicked() {
                        self.save_and_reload();
                    }
                    if ui.button("还原默认设置").outline().w_fill().clicked() {
                        self.reset_defaults();
                    }
                });
            });
    }

    fn render_live_preview(&self, ui: &mut Ui<'_>) {
        let resolved = self.cfg.resolved_theme();
        let bg = rgba_to_cpui(resolved.background);
        let border = rgba_to_cpui(resolved.border);
        let text = rgba_to_cpui(resolved.text);
        let preedit_col = rgba_to_cpui(resolved.preedit_text);
        let comment_col = rgba_to_cpui(resolved.comment_text);
        let hl_bg = rgba_to_cpui(resolved.highlight_bg);
        let hl_text = rgba_to_cpui(resolved.highlight_text);
        let badge_bg = rgba_to_cpui(resolved.badge_bg);
        let badge_text = rgba_to_cpui(resolved.badge_text);
        let radius = resolved.corner_radius;
        let item_radius = resolved.item_radius;
        let font_sz = resolved.font_size.clamp(12.0, 22.0);
        let preedit_sz = resolved.preedit_font_size.clamp(11.0, 17.0);

        let layout_label = match resolved.layout {
            CandidateLayout::Horizontal => "横排",
            CandidateLayout::Vertical => "竖排",
        };
        let lang_badge = if self.cfg.default_traditional {
            "繁"
        } else {
            "中"
        };
        let punct_badge = match self.cfg.default_punctuation {
            PunctuationMode::English => "En",
            PunctuationMode::Chinese => "中标",
        };

        let sample_cands = [
            ("1", "用 Rust 写一个输入法", Some("整句")),
            ("2", "用 Rust 写一个", None),
            ("3", "用 Rust 写", None),
            ("4", "用 Rust", None),
            ("5", "永", None),
        ];
        let count = self.cfg.page_size.clamp(3, 5);

        ui.card().children(|ui| {
            ui.row().w_fill().items_center().children(|ui| {
                ui.text("候选框实时主题预览（所见即所得）").font_bold();
                ui.spacer();
                ui.text(format!(
                    "{} · {} · {:.0}px · 圆角 {:.0}px",
                    resolved.name, layout_label, resolved.font_size, radius
                ))
                .text_sm()
                .muted();
            });

            // Live popup preview box
            ui.column()
                .px(resolved.padding_x.max(8.0))
                .py(resolved.padding_y.max(6.0))
                .gap(6)
                .bg(bg)
                .border(1, border)
                .rounded(radius)
                .children(|ui| {
                    if resolved.show_preedit_in_popup {
                        ui.row().w_fill().gap(10).items_center().children(|ui| {
                            ui.text("yong'Rust'xie'yi'ge'shu'ru'fa")
                                .text_size(preedit_sz)
                                .text_color(preedit_col);
                            ui.spacer();
                            ui.row()
                                .px(6)
                                .py(2)
                                .bg(badge_bg)
                                .rounded(4)
                                .children(|ui| {
                                    ui.text(format!("{lang_badge} · {punct_badge}"))
                                        .text_size(11.0)
                                        .text_color(badge_text);
                                });
                        });
                    }

                    let render_items = |ui: &mut Ui<'_>| {
                        for (idx, (num, word, comment)) in
                            sample_cands.iter().take(count).enumerate()
                        {
                            let active = idx == 0;
                            let row_bg = if active { hl_bg } else { Color::hex(0x000000).alpha(0.0) };
                            let row_fg = if active { hl_text } else { text };
                            let num_fg = if active { hl_text.alpha(0.85) } else { comment_col };
                            ui.row()
                                .px(8)
                                .py(4)
                                .gap(5)
                                .items_center()
                                .bg(row_bg)
                                .rounded(item_radius)
                                .children(|ui| {
                                    ui.text(format!("{num}."))
                                        .text_size((font_sz - 2.0).max(11.0))
                                        .text_color(num_fg);
                                    ui.text(*word).text_size(font_sz).text_color(row_fg);
                                    if let Some(c) = comment {
                                        ui.text(*c)
                                            .text_size((font_sz - 3.0).max(10.0))
                                            .text_color(if active {
                                                hl_text.alpha(0.8)
                                            } else {
                                                comment_col
                                            });
                                    }
                                });
                        }
                    };

                    match resolved.layout {
                        CandidateLayout::Horizontal => {
                            ui.flow().gap(resolved.item_gap).children(render_items);
                        }
                        CandidateLayout::Vertical => {
                            ui.column().gap(3).children(render_items);
                        }
                    }
                });
        });
    }

    fn render_tab_theme(&mut self, ui: &mut Ui<'_>) {
        self.render_live_preview(ui);

        // Preset themes grid
        let ui_theme = ui.theme();
        ui.card().children(|ui| {
            ui.heading("内置预设主题（点击即刻预览）");
            let presets = Theme::all_presets();
            ui.grid(165).gap(10).children(|ui| {
                for p in presets {
                    let selected = self.cfg.theme_preset == p.id;
                    let border_col = if selected {
                        ui_theme.accent
                    } else {
                        ui_theme.border
                    };
                    let (_, resp) = ui
                        .column()
                        .p(10)
                        .gap(6)
                        .bg(rgba_to_cpui(p.background))
                        .border(if selected { 2 } else { 1 }, border_col)
                        .rounded(8)
                        .children_with_response(|ui| {
                            ui.row().items_center().gap(6).children(|ui| {
                                ui.text(&p.name)
                                    .font_bold()
                                    .text_color(rgba_to_cpui(p.text));
                                ui.spacer();
                                ui.row()
                                    .w(16)
                                    .h(10)
                                    .bg(rgba_to_cpui(p.highlight_bg))
                                    .rounded(3);
                            });
                            ui.text(if selected { "当前选中" } else { "点击应用预设" })
                                .text_sm()
                                .text_color(rgba_to_cpui(p.comment_text));
                        });
                    if resp.clicked() {
                        self.cfg.theme_preset = p.id;
                        self.cfg.custom_background = None;
                        self.cfg.custom_highlight_bg = None;
                        self.cfg.custom_text = None;
                        self.sync_color_pickers_from_cfg();
                    }
                }
            });
        });

        // Layout, font & custom colors
        ui.card().children(|ui| {
            ui.heading("布局、字体与自定义配色");

            setting_row(ui, "候选框排列方式", None, |ui| {
                let opts = [
                    (CandidateLayout::Horizontal, "横排 (Horizontal)"),
                    (CandidateLayout::Vertical, "竖排 (Vertical)"),
                ];
                ui.select(&mut self.cfg.layout, &opts).w(190);
            });

            setting_row(
                ui,
                "候选窗顶部显示拼音栏",
                Some("默认关闭（极简单行候选框）；在不支援内嵌拼音的老软件/游戏中可开启"),
                |ui| {
                    ui.switch(&mut self.cfg.show_preedit_in_popup, "");
                },
            );

            setting_row(ui, "字体名称", None, |ui| {
                ui.text_input(&mut self.cfg.font_family)
                    .placeholder("如 Noto Sans CJK SC / PingFang SC / Microsoft YaHei UI")
                    .w(240);
            });

            setting_row(
                ui,
                &format!("字号 ({:.1} px)", self.cfg.font_size),
                None,
                |ui| {
                    ui.slider(&mut self.cfg.font_size, 11.0..=28.0)
                        .step(0.5)
                        .w(200);
                },
            );

            setting_row(
                ui,
                &format!("圆角半径 ({:.0} px)", self.cfg.corner_radius),
                None,
                |ui| {
                    ui.slider(&mut self.cfg.corner_radius, 0.0..=20.0)
                        .step(1.0)
                        .w(200);
                },
            );

            setting_row(
                ui,
                "自定义覆盖色",
                Some("修改立即在上方预览，点击「清除覆盖」可恢复预设色"),
                |ui| {
                    ui.flow().gap(10).items_center().children(|ui| {
                        ui.row().gap(6).items_center().children(|ui| {
                            ui.text("背景").text_sm();
                            if ui.color_picker(&mut self.color_bg).changed() {
                                self.cfg.custom_background = Some(cpui_to_hex(self.color_bg));
                            }
                        });
                        ui.row().gap(6).items_center().children(|ui| {
                            ui.text("高亮").text_sm();
                            if ui.color_picker(&mut self.color_hl).changed() {
                                self.cfg.custom_highlight_bg = Some(cpui_to_hex(self.color_hl));
                            }
                        });
                        ui.row().gap(6).items_center().children(|ui| {
                            ui.text("文字").text_sm();
                            if ui.color_picker(&mut self.color_tx).changed() {
                                self.cfg.custom_text = Some(cpui_to_hex(self.color_tx));
                            }
                        });
                        if ui.button("清除覆盖").outline().small().clicked() {
                            self.cfg.custom_background = None;
                            self.cfg.custom_highlight_bg = None;
                            self.cfg.custom_text = None;
                            self.sync_color_pickers_from_cfg();
                        }
                    });
                },
            );
        });
    }

    fn render_tab_general(&mut self, ui: &mut Ui<'_>) {
        ui.card().children(|ui| {
            ui.heading("拼音设置");

            setting_row(
                ui,
                "自动拼音纠错",
                Some("自动纠正快打常见误拼、重击与邻键换位（如 zhonngguo → 中国、xainzai → 现在）"),
                |ui| {
                    ui.switch(&mut self.cfg.enable_auto_correct, "");
                },
            );
            setting_row(
                ui,
                "超级简拼 / 全简混拼",
                Some("如 nh → 你好、zgrm → 中国人民、wmen → 我们、zhguo → 中国"),
                |ui| {
                    ui.switch(&mut self.cfg.enable_jianpin, "");
                },
            );
            setting_row(
                ui,
                "中英混输与驼峰标识保留",
                Some("如 yongrustxie → 用 Rust 写、baGitHubshang → 把 GitHub 上"),
                |ui| {
                    ui.switch(&mut self.cfg.enable_mixed_english, "");
                },
            );
            setting_row(
                ui,
                "中英文之间自动插入空格",
                Some("例如「用 Rust 写一个输入法」"),
                |ui| {
                    ui.switch(&mut self.cfg.auto_space_cn_en, "");
                },
            );
            setting_row(
                ui,
                "数字后自动保持半角标点",
                Some("中文标点模式下紧跟数字输入 . : , / 自动保持半角（如 3.14、192.168.1.1）"),
                |ui| {
                    ui.switch(&mut self.cfg.auto_halfwidth_punct_after_digit, "");
                },
            );
            setting_row(
                ui,
                "拼音伴随常用表情与符号",
                Some("仅在候选第 4–5 位推荐常用 Emoji/科学符号（如 duigou → ✅、sheshidu → ℃）"),
                |ui| {
                    ui.switch(&mut self.cfg.enable_emoji_suggestions, "");
                },
            );
        });

        ui.card().children(|ui| {
            ui.heading("默认模式与状态记忆（根治切窗口乱跳中英文）");

            setting_row(
                ui,
                "中英文状态记忆范围",
                Some("推荐「按窗口独立记忆」；Linux Wayland 部分应用若重建上下文可切换「按应用记忆」"),
                |ui| {
                    let opts = [
                        (StateScope::PerWindow, "按窗口独立记忆 (推荐)"),
                        (StateScope::PerApp, "按应用程序记忆"),
                        (StateScope::Global, "全局共享"),
                    ];
                    ui.select(&mut self.cfg.state_scope, &opts).w(210);
                },
            );
            setting_row(
                ui,
                "选择输入法默认模式",
                Some("未命中应用规则的新窗口初始语言"),
                |ui| {
                    let opts = [
                        (LanguageMode::Chinese, "中文"),
                        (LanguageMode::English, "英语"),
                    ];
                    ui.select(&mut self.cfg.default_language, &opts).w(140);
                },
            );

            let mut punct_en = self.cfg.default_punctuation == PunctuationMode::English;
            setting_row(
                ui,
                "中文输入时使用英文标点",
                Some("可随时用快捷键（默认 Ctrl+.）切换"),
                |ui| {
                    if ui.switch(&mut punct_en, "").changed() {
                        self.cfg.default_punctuation = if punct_en {
                            PunctuationMode::English
                        } else {
                            PunctuationMode::Chinese
                        };
                    }
                },
            );

            setting_row(
                ui,
                "默认输出繁体中文",
                Some("也可随时按快捷键（默认 Ctrl+Shift+F）或托盘/菜单栏即时切换"),
                |ui| {
                    ui.switch(&mut self.cfg.default_traditional, "");
                },
            );

            setting_row(
                ui,
                "繁体转换风格（OpenCC）",
                Some("通用繁体保留大陆用词；台湾正体自动转换地域用词（软件→軟體、内存→記憶體）"),
                |ui| {
                    let opts = [
                        (TraditionalStyle::Standard, "通用繁体 (OpenCC s2t)"),
                        (TraditionalStyle::Taiwan, "台湾正体 + 惯用词 (OpenCC s2tw)"),
                    ];
                    ui.select(&mut self.cfg.traditional_style, &opts).w(250);
                },
            );

            let mut ps = self.cfg.page_size as u8;
            setting_row(ui, &format!("每页候选词数量 ({ps})"), Some("建议 5~7 个"), |ui| {
                if ui.slider(&mut ps, 3..=9).step(1).w(180).changed() {
                    self.cfg.page_size = ps as usize;
                }
            });
        });

        ui.card().children(|ui| {
            ui.heading("应用程序初始模式规则");
            ui.text("命中下方列表的应用（默认含常见终端与 IDE）会优先按规则初始为英文。支持进程名、macOS Bundle ID 或 Linux 应用名。")
                .text_sm()
                .muted();

            let mut remove_idx = None;
            let mode_opts = [("en".to_string(), "默认英文"), ("zh".to_string(), "默认中文")];
            for (idx, (app_id, mode)) in self.app_rules_rows.iter_mut().enumerate() {
                ui.key(idx, |ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.text_input(app_id)
                            .placeholder("进程名 / Bundle ID / Linux 应用名（如 kitty, code）")
                            .w_fill();
                        ui.select(mode, &mode_opts).w(120);
                        if ui.button("删除").danger().small().clicked() {
                            remove_idx = Some(idx);
                        }
                    });
                });
            }
            if let Some(i) = remove_idx {
                self.app_rules_rows.remove(i);
            }

            ui.row().gap(8).children(|ui| {
                if ui.button("+ 添加应用规则").outline().small().clicked() {
                    self.app_rules_rows
                        .push((String::new(), "en".to_string()));
                }
                if ui.button("清空全部规则").outline().small().clicked() {
                    self.app_rules_rows.clear();
                }
            });
        });
    }

    fn render_tab_keymap(&mut self, ui: &mut Ui<'_>) {
        ui.card().children(|ui| {
            ui.heading("模式切换");

            setting_row(
                ui,
                "中/英文模式切换",
                Some("支持多选；Linux Fcitx5 推荐单按 Shift（Ctrl+Space 默认留给 Fcitx5 切引擎），macOS 推荐 Ctrl+Shift"),
                |ui| {
                    ui.flow().gap(12).children(|ui| {
                        ui.checkbox(&mut self.cfg.toggle_lang_ctrl_space, "Ctrl + 空格键");
                        ui.checkbox(&mut self.cfg.toggle_lang_ctrl_shift, "Ctrl + Shift");
                        ui.checkbox(&mut self.cfg.toggle_lang_shift, "单按 Shift");
                        ui.checkbox(&mut self.cfg.toggle_lang_ctrl, "单按 Ctrl");
                    });
                },
            );

            setting_row(
                ui,
                "全/半角切换",
                Some("开启后启用 Shift + 空格（也可在系统托盘 / 状态栏菜单快速切换）"),
                |ui| {
                    ui.switch(&mut self.cfg.toggle_fullwidth_shift_space, "");
                },
            );

            setting_row(
                ui,
                "简/繁体中文切换",
                Some("默认留空以免与 IDE/浏览器全局搜索 Ctrl+Shift+F 冲突；可按需手动绑定如 Ctrl+Alt+Shift+F"),
                |ui| {
                    ui.text_input(&mut self.cfg.key_toggle_traditional)
                        .placeholder("留空表示仅从托盘/菜单栏切换")
                        .w(210);
                },
            );

            setting_row(
                ui,
                "中/英文标点切换",
                Some("例如 Ctrl+.（清空表示禁用）"),
                |ui| {
                    ui.text_input(&mut self.cfg.key_toggle_punctuation)
                        .placeholder("Ctrl+.")
                        .w(180);
                },
            );
        });

        ui.card().children(|ui| {
            ui.heading("候选字词导航（默认始终支持 PgUp / PgDn）");

            let minus_locked = self.cfg.word_to_char_mode == "minus_equal";
            let brackets_locked = self.cfg.word_to_char_mode == "brackets";

            setting_row(
                ui,
                "翻页按键",
                Some("仅在输入候选中生效；与「以词定字」冲突的按键会自动禁用"),
                |ui| {
                    ui.flow().gap(12).children(|ui| {
                        ui.checkbox(&mut self.cfg.page_comma_period, "逗号/句号 (, .)");
                        ui.checkbox(&mut self.cfg.page_minus_equal, "减号/等号 (- =)")
                            .disabled(minus_locked);
                        ui.checkbox(&mut self.cfg.page_brackets, "左/右方括号 ([ ])")
                            .disabled(brackets_locked);
                    });
                },
            );

            setting_row(
                ui,
                "以词定字",
                Some("分别上屏当前高亮词的「首字」和「尾字」（如 输入法 → 输 / 法）"),
                |ui| {
                    let opts = [
                        ("minus_equal".to_string(), "减号/等号 (- / =)"),
                        ("brackets".to_string(), "左/右方括号 ([ / ])"),
                        ("none".to_string(), "无"),
                    ];
                    if ui
                        .select(&mut self.cfg.word_to_char_mode, &opts)
                        .w(190)
                        .changed()
                    {
                        self.enforce_paging_mutex();
                    }
                },
            );

            setting_row(
                ui,
                "删除当前选中的误造词",
                Some("默认 Ctrl+Delete（macOS 同时支持 Ctrl+Backspace）"),
                |ui| {
                    ui.text_input(&mut self.cfg.key_delete_candidate)
                        .placeholder("Ctrl+Delete")
                        .w(180);
                },
            );
        });
    }

    fn render_tab_fuzzy(&mut self, ui: &mut Ui<'_>) {
        ui.card().children(|ui| {
            ui.row().w_fill().items_center().children(|ui| {
                ui.heading("模糊拼音规则（精确拼音永远优先）");
            });

            ui.flow().gap(8).children(|ui| {
                if ui.button("川渝").outline().small().clicked() {
                    self.cfg.fuzzy = FuzzyConfig {
                        z_zh: true,
                        c_ch: true,
                        s_sh: true,
                        l_n: true,
                        f_h: true,
                        an_ang: true,
                        en_eng: true,
                        in_ing: true,
                        ..FuzzyConfig::none()
                    };
                }
                if ui.button("两湖").outline().small().clicked() {
                    self.cfg.fuzzy = FuzzyConfig {
                        z_zh: true,
                        c_ch: true,
                        s_sh: true,
                        l_n: true,
                        f_h: true,
                        r_l: true,
                        en_eng: true,
                        in_ing: true,
                        ..FuzzyConfig::none()
                    };
                }
                if ui.button("江浙沪").outline().small().clicked() {
                    self.cfg.fuzzy = FuzzyConfig {
                        z_zh: true,
                        c_ch: true,
                        s_sh: true,
                        an_ang: true,
                        en_eng: true,
                        in_ing: true,
                        ..FuzzyConfig::none()
                    };
                }
                if ui.button("广东").outline().small().clicked() {
                    self.cfg.fuzzy = FuzzyConfig {
                        z_zh: true,
                        c_ch: true,
                        s_sh: true,
                        l_n: true,
                        an_ang: true,
                        en_eng: true,
                        in_ing: true,
                        ..FuzzyConfig::none()
                    };
                }
                if ui.button("闽台").outline().small().clicked() {
                    self.cfg.fuzzy = FuzzyConfig {
                        z_zh: true,
                        c_ch: true,
                        s_sh: true,
                        f_h: true,
                        en_eng: true,
                        in_ing: true,
                        ..FuzzyConfig::none()
                    };
                }
                if ui.button("常用").outline().small().clicked() {
                    self.cfg.fuzzy = FuzzyConfig {
                        z_zh: true,
                        c_ch: true,
                        s_sh: true,
                        an_ang: true,
                        en_eng: true,
                        in_ing: true,
                        ..FuzzyConfig::none()
                    };
                }
                if ui.button("全部关闭").outline().small().clicked() {
                    self.cfg.fuzzy = FuzzyConfig::none();
                }
            });

            ui.grid(165).gap(10).children(|ui| {
                ui.checkbox(&mut self.cfg.fuzzy.z_zh, "z ↔ zh");
                ui.checkbox(&mut self.cfg.fuzzy.c_ch, "c ↔ ch");
                ui.checkbox(&mut self.cfg.fuzzy.s_sh, "s ↔ sh");
                ui.checkbox(&mut self.cfg.fuzzy.l_n, "l ↔ n");
                ui.checkbox(&mut self.cfg.fuzzy.f_h, "f ↔ h");
                ui.checkbox(&mut self.cfg.fuzzy.r_l, "r ↔ l");
                ui.checkbox(&mut self.cfg.fuzzy.an_ang, "an ↔ ang");
                ui.checkbox(&mut self.cfg.fuzzy.en_eng, "en ↔ eng");
                ui.checkbox(&mut self.cfg.fuzzy.in_ing, "in ↔ ing");
                ui.checkbox(&mut self.cfg.fuzzy.ian_iang, "ian ↔ iang");
                ui.checkbox(&mut self.cfg.fuzzy.uan_uang, "uan ↔ uang");
            });
        });
    }

    fn render_tab_lexicon(&mut self, ui: &mut Ui<'_>) {
        let dl: GramDownloadSnapshot = backend::gram_download_snapshot();
        if self.last_dl_active && !dl.active && dl.finished {
            self.refresh_grams();
            let reloaded = AppConfig::load_or_default(&self.config_path);
            self.cfg.gram_model = reloaded.gram_model;
            if !dl.error.is_empty() {
                self.toast_err(dl.error.clone());
            } else if !dl.message.is_empty() {
                self.toast_ok(dl.message.clone());
            }
        }
        self.last_dl_active = dl.active;

        let ui_theme = ui.theme();
        let waker = ui.waker();

        // 1. Gram language model card
        ui.card().children(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.heading("语法语言模型（万象 .gram · 零拷贝 mmap）");
                ui.spacer();
                let mirror_opts = [
                    (MirrorOption::Direct, "GitHub 直连"),
                    (MirrorOption::GhProxy, "gh-proxy 镜像"),
                    (MirrorOption::GhFast, "ghfast 镜像"),
                ];
                ui.select(&mut self.gram_mirror, &mirror_opts).w(150).small();
                if ui.button("刷新列表").outline().small().clicked() {
                    self.refresh_grams();
                }
            });

            let active_name =
                backend::resolve_active_gram_name(&self.cfg.gram_model, &self.discovered_grams);
            let active_hint = if self.cfg.gram_model.eq_ignore_ascii_case("none")
                || self.cfg.gram_model.eq_ignore_ascii_case("off")
            {
                "已关闭语法模型（仅使用静态词典与自学习）".to_string()
            } else if active_name.is_empty() {
                "当前未检测到本地 .gram 模型，点击下方一键下载即可启用".to_string()
            } else {
                format!("当前实际生效：{active_name}")
            };

            let mut model_opts: Vec<(String, String)> = vec![
                ("auto".to_string(), "自动选择（推荐）".to_string()),
                ("none".to_string(), "关闭语法模型".to_string()),
            ];
            for g in self.discovered_grams.values() {
                model_opts.push((
                    g.filename.clone(),
                    format!("{} ({})", g.filename, format_mb(g.size_bytes)),
                ));
            }
            if !model_opts.iter().any(|(v, _)| v == &self.cfg.gram_model) {
                model_opts.push((self.cfg.gram_model.clone(), self.cfg.gram_model.clone()));
            }

            setting_row(ui, "当前使用语言模型", Some(&active_hint), |ui| {
                if ui.select(&mut self.cfg.gram_model, &model_opts).w(260).changed() {
                    let _ = backend::save_config_and_reload(&self.cfg, &self.config_path);
                    self.toast_ok(format!("已切换语言模型设置：{}", self.cfg.gram_model));
                }
            });

            // Active or recent download progress box
            if dl.active || (!dl.message.is_empty() || !dl.error.is_empty()) {
                ui.column()
                    .w_fill()
                    .p(10)
                    .gap(6)
                    .bg(ui_theme.accent.alpha(0.08))
                    .border(1, ui_theme.border)
                    .rounded(8)
                    .children(|ui| {
                        ui.row().w_fill().items_center().gap(8).children(|ui| {
                            if !dl.error.is_empty() {
                                ui.text(&dl.error).text_sm().text_color(ui_theme.danger);
                            } else {
                                ui.text(&dl.message).text_sm();
                            }
                            ui.spacer();
                            if dl.active {
                                if ui.button("取消下载").danger().small().clicked() {
                                    backend::cancel_active_gram_download();
                                }
                            } else if ui.button("关闭提示").ghost().small().clicked() {
                                backend::clear_finished_gram_status();
                            }
                        });
                        if dl.active {
                            let frac = if dl.approx_bytes > 0 {
                                Some(
                                    (dl.downloaded_bytes as f64 / dl.approx_bytes as f64)
                                        .clamp(0.0, 0.99),
                                )
                            } else {
                                None
                            };
                            ui.progress(frac);
                        }
                    });
            }

            // Built-in catalog entries
            for item in GRAM_CATALOG {
                let installed = self.discovered_grams.get(item.filename).cloned();
                let is_active = active_name == item.filename;
                ui.key(item.id, |ui| {
                    ui.row()
                        .w_fill()
                        .p(10)
                        .gap(10)
                        .items_center()
                        .bg(ui_theme.muted)
                        .border(1, ui_theme.border)
                        .rounded(8)
                        .children(|ui| {
                            ui.column().w_fill().gap(3).children(|ui| {
                                ui.row().gap(8).items_center().children(|ui| {
                                    ui.text(item.name).font_bold();
                                    if is_active {
                                        ui.text("使用中")
                                            .text_sm()
                                            .text_color(ui_theme.success)
                                            .font_bold();
                                    } else if let Some(ref inst) = installed {
                                        ui.text(format!("已下载 · {}", format_mb(inst.size_bytes)))
                                            .text_sm()
                                            .text_color(ui_theme.accent);
                                    } else {
                                        ui.text(format!("约 {}", format_mb(item.approx_bytes)))
                                            .text_sm()
                                            .muted();
                                    }
                                });
                                ui.text(item.desc).text_sm().muted();
                            });

                            ui.row().gap(6).children(|ui| {
                                if installed.is_some() && !is_active {
                                    if ui.button("启用").primary().small().clicked() {
                                        self.cfg.gram_model = item.filename.to_string();
                                        let _ = backend::save_config_and_reload(
                                            &self.cfg,
                                            &self.config_path,
                                        );
                                        self.toast_ok(format!("已热切换至 {}", item.filename));
                                    }
                                }
                                let dl_label = if installed.is_some() {
                                    "重新下载"
                                } else {
                                    "一键下载"
                                };
                                if ui
                                    .button(dl_label)
                                    .outline()
                                    .small()
                                    .disabled(dl.active)
                                    .clicked()
                                {
                                    let url = self.gram_mirror.apply(item.url);
                                    let wk = waker.clone();
                                    if let Err(e) = backend::start_gram_download(
                                        &self.config_path,
                                        item.filename,
                                        &url,
                                        item.approx_bytes,
                                        Some(Arc::new(move || wk.wake())),
                                    ) {
                                        self.toast_err(e);
                                    }
                                }
                                if installed.as_ref().is_some_and(|i| i.removable) {
                                    if ui
                                        .button("删除")
                                        .danger()
                                        .small()
                                        .disabled(dl.active)
                                        .clicked()
                                    {
                                        match backend::delete_local_gram(
                                            &self.config_path,
                                            item.filename,
                                        ) {
                                            Ok(()) => {
                                                self.refresh_grams();
                                                self.cfg.gram_model =
                                                    AppConfig::load_or_default(&self.config_path)
                                                        .gram_model;
                                                self.toast_ok(format!("已删除 {}", item.filename));
                                            }
                                            Err(e) => self.toast_err(e),
                                        }
                                    }
                                }
                            });
                        });
                });
            }

            // Custom URL download
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text_input(&mut self.gram_custom_url)
                    .placeholder("自定义 .gram 下载直链（https://.../xxx.gram）")
                    .w_fill();
                if ui
                    .button("从链接下载")
                    .outline()
                    .small()
                    .disabled(dl.active)
                    .clicked()
                {
                    let raw_url = self.gram_custom_url.trim().to_string();
                    let fname = raw_url
                        .split('?')
                        .next()
                        .unwrap_or("")
                        .rsplit('/')
                        .next()
                        .unwrap_or("")
                        .to_string();
                    let final_url = self.gram_mirror.apply(&raw_url);
                    let wk = waker.clone();
                    if let Err(e) = backend::start_gram_download(
                        &self.config_path,
                        &fname,
                        &final_url,
                        0,
                        Some(Arc::new(move || wk.wake())),
                    ) {
                        self.toast_err(e);
                    }
                }
            });

            let models_dir = backend::user_models_dir(&self.config_path);
            ui.text(format!(
                "模型目录：{}（手动放入 .gram 后点击「刷新列表」即可选用）",
                models_dir.display()
            ))
            .text_sm()
            .muted();
        });

        // 2. Dynamic rank & self-learning
        ui.card().children(|ui| {
            ui.heading("动态排名与自学习");
            setting_row(
                ui,
                "动态词频调整",
                Some("根据个人选词频率与近因动态优化候选排序"),
                |ui| {
                    ui.switch(&mut self.cfg.enable_dynamic_rank, "");
                },
            );
            setting_row(
                ui,
                "自学习",
                Some("自动记忆常用词组与上下文搭配；刚上屏立刻按 Backspace 自动撤销本次学习"),
                |ui| {
                    ui.switch(&mut self.cfg.enable_self_learning, "");
                },
            );

            ui.flow().gap(8).children(|ui| {
                if ui.button("导出自学习词汇").outline().small().clicked() {
                    ui.show_file_dialog(
                        "export_ud",
                        FileDialog::save_file()
                            .title("导出自学习词库")
                            .file_name("user_dict_export.tsv")
                            .filter("TSV 词库", &["tsv", "txt"]),
                    );
                }
                if ui.button("导入自学习词汇").outline().small().clicked() {
                    ui.show_file_dialog(
                        "import_ud",
                        FileDialog::open_file()
                            .title("导入自学习词库")
                            .filter("TSV 词库", &["tsv", "txt"]),
                    );
                }
                if ui.button("清除输入历史记录").danger().small().clicked() {
                    let _ = std::fs::remove_file(&self.user_dict_path);
                    let _ = send_ipc_request(&DaemonRequest::ReloadConfig);
                    self.refresh_user_dict();
                    self.toast_ok("已清除全部自学习词库与输入历史记录");
                }
            });
        });

        // 3. User dict & deleted words manager
        ui.card().children(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.heading("自学习词库 & 屏蔽词管理");
                ui.spacer();
                ui.text_input(&mut self.ud_search)
                    .placeholder("搜索词条或拼音...")
                    .w(170);
                if ui.button("刷新").outline().small().clicked() {
                    self.refresh_user_dict();
                }
            });

            ui.row().gap(8).children(|ui| {
                let l_btn = ui.button(format!("已学习 ({})", self.learned_rows.len())).small();
                let l_clicked = if self.ud_tab == UserDictTab::Learned {
                    l_btn.primary().clicked()
                } else {
                    l_btn.outline().clicked()
                };
                if l_clicked {
                    self.ud_tab = UserDictTab::Learned;
                }

                let d_btn = ui.button(format!("已屏蔽 ({})", self.deleted_rows.len())).small();
                let d_clicked = if self.ud_tab == UserDictTab::Deleted {
                    d_btn.primary().clicked()
                } else {
                    d_btn.outline().clicked()
                };
                if d_clicked {
                    self.ud_tab = UserDictTab::Deleted;
                }
            });

            let q = self.ud_search.trim().to_ascii_lowercase();
            let mut del_learned: Option<(String, String)> = None;
            let mut restore_deleted: Option<(String, String)> = None;

            ui.scroll()
                .w_fill()
                .h(210)
                .p(8)
                .gap(4)
                .bg(ui_theme.muted)
                .border(1, ui_theme.border)
                .rounded(8)
                .children(|ui| match self.ud_tab {
                    UserDictTab::Learned => {
                        let mut shown = 0usize;
                        for (idx, row) in self.learned_rows.iter().enumerate() {
                            if !q.is_empty()
                                && !row.text.to_ascii_lowercase().contains(&q)
                                && !row.pinyin.to_ascii_lowercase().contains(&q)
                            {
                                continue;
                            }
                            shown += 1;
                            ui.key(("l", idx), |ui| {
                                ui.row().w_fill().py(3).gap(10).items_center().children(|ui| {
                                    ui.text(&row.text).font_bold();
                                    ui.text(&row.pinyin).text_sm().muted().mono();
                                    ui.spacer();
                                    ui.text(format!("{} 次", row.count)).text_sm().muted();
                                    if ui.button("删除").danger().small().clicked() {
                                        del_learned =
                                            Some((row.pinyin.clone(), row.text.clone()));
                                    }
                                });
                            });
                        }
                        if shown == 0 {
                            ui.text("暂无匹配的自学习词条").text_sm().muted();
                        }
                    }
                    UserDictTab::Deleted => {
                        let mut shown = 0usize;
                        for (idx, (py, txt)) in self.deleted_rows.iter().enumerate() {
                            if !q.is_empty()
                                && !txt.to_ascii_lowercase().contains(&q)
                                && !py.to_ascii_lowercase().contains(&q)
                            {
                                continue;
                            }
                            shown += 1;
                            ui.key(("d", idx), |ui| {
                                ui.row().w_fill().py(3).gap(10).items_center().children(|ui| {
                                    ui.text(txt).font_bold();
                                    ui.text(py).text_sm().muted().mono();
                                    ui.spacer();
                                    if ui.button("恢复").outline().small().clicked() {
                                        restore_deleted = Some((py.clone(), txt.clone()));
                                    }
                                });
                            });
                        }
                        if shown == 0 {
                            ui.text("暂无已屏蔽词条").text_sm().muted();
                        }
                    }
                });

            if let Some((py, txt)) = del_learned {
                let mut ud: UserDict = backend::load_user_dict(&self.user_dict_path);
                ud.remove_learned_only(&py, &txt);
                let _ = ud.save_tsv(&self.user_dict_path);
                let _ = send_ipc_request(&DaemonRequest::ReloadConfig);
                self.refresh_user_dict();
                self.toast_ok(format!("已移除自学习词条：{txt}"));
            }
            if let Some((py, txt)) = restore_deleted {
                let mut ud: UserDict = backend::load_user_dict(&self.user_dict_path);
                ud.restore_deleted(&py, &txt);
                let _ = ud.save_tsv(&self.user_dict_path);
                let _ = send_ipc_request(&DaemonRequest::ReloadConfig);
                self.refresh_user_dict();
                self.toast_ok(format!("已恢复屏蔽词条：{txt}"));
            }
        });

        // 4. Custom phrases
        ui.card().children(|ui| {
            ui.heading("用户自定义短语（普通拼音下直接输入编码即置顶候选）");
            let mut remove_idx = None;
            for (idx, (code, val)) in self.custom_phrases_rows.iter_mut().enumerate() {
                ui.key(("cp", idx), |ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.text_input(code).placeholder("编码（如 azpy）").w(160);
                        ui.text_input(val).placeholder("短语内容").w_fill();
                        if ui.button("删除").danger().small().clicked() {
                            remove_idx = Some(idx);
                        }
                    });
                });
            }
            if let Some(i) = remove_idx {
                self.custom_phrases_rows.remove(i);
            }
            if ui.button("+ 添加自定义短语").outline().small().clicked() {
                self.custom_phrases_rows
                    .push((String::new(), String::new()));
            }
        });
    }

    fn render_tab_advanced(&mut self, ui: &mut Ui<'_>) {
        ui.card().children(|ui| {
            ui.heading("V 模式输入");
            setting_row(
                ui,
                "启用 V 模式",
                Some("输入中文数字/金融大写金额、日期时间、表达式求值与符号"),
                |ui| {
                    ui.switch(&mut self.cfg.enable_vmode, "");
                },
            );
            ui.column().gap(4).children(|ui| {
                ui.text("• v1234.56  →  一千二百三十四点五六 / 壹仟贰佰叁拾肆元伍角陆分")
                    .text_sm()
                    .muted();
                ui.text("• v(12+34)*5  →  230 / (12+34)*5=230")
                    .text_sm()
                    .muted();
                ui.text("• vrq / vsj / vxq / v2026n12y26r  →  日期、时间、星期")
                    .text_sm()
                    .muted();
                ui.text("• vfh / vxl / vjt / vdw  →  常用符号、希腊字母、箭头、单位")
                    .text_sm()
                    .muted();
            });
        });

        ui.card().children(|ui| {
            ui.heading("V 模式自定义短语（输入 v + 触发词）");
            let mut remove_idx = None;
            for (idx, (code, val)) in self.vmode_snippets_rows.iter_mut().enumerate() {
                ui.key(("vs", idx), |ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.text_input(code).placeholder("触发词（不含 v）").w(160);
                        ui.text_input(val).placeholder("展开文本").w_fill();
                        if ui.button("删除").danger().small().clicked() {
                            remove_idx = Some(idx);
                        }
                    });
                });
            }
            if let Some(i) = remove_idx {
                self.vmode_snippets_rows.remove(i);
            }
            if ui.button("+ 添加 V 模式短语").outline().small().clicked() {
                self.vmode_snippets_rows
                    .push((String::new(), String::new()));
            }
        });
    }

    fn render_tab_about(&mut self, ui: &mut Ui<'_>) {
        let ui_theme = ui.theme();
        ui.card().children(|ui| {
            ui.row().w_fill().items_center().gap(10).children(|ui| {
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.row().gap(8).items_center().children(|ui| {
                        ui.heading("azpinyin 中文拼音输入法");
                        ui.text(format!("v{}", self.about.version))
                            .text_sm()
                            .text_color(ui_theme.accent)
                            .font_bold();
                    });
                    ui.text("用 Rust 与原生系统前端（Windows TSF / macOS IMKit / Linux Fcitx5）构建的极速离线中文拼音输入法：零云端上传、零广告弹窗、零浏览器依赖、零本地端口监听。")
                        .text_sm()
                        .muted();
                });
                if ui.button("刷新状态").outline().small().clicked() {
                    self.refresh_about();
                    self.toast_ok("已刷新运行状态");
                }
            });
        });

        ui.card().children(|ui| {
            ui.heading("版本与运行环境");
            info_row(ui, "当前版本", &format!("v{}", self.about.version));
            info_row(ui, "构建提交 (Git Commit)", &self.about.git_commit);
            info_row(ui, "运行平台", &self.about.platform);
            setting_row(
                ui,
                "后台引擎状态",
                Some("通过本地原生 IPC 与 azpinyin-daemon 通信"),
                |ui| {
                    let (label, color) = if self.about.daemon_online {
                        ("运行中（在线）", ui_theme.success)
                    } else {
                        ("未连接（离线）", ui_theme.danger)
                    };
                    ui.text(label).font_bold().text_color(color);
                },
            );
        });

        ui.card().children(|ui| {
            ui.heading("本地配置文件与词库路径");
            info_row(ui, "配置文件 (config.toml)", &self.about.config_path);
            info_row(ui, "自学习词库 (user_dict.tsv)", &self.about.user_dict_path);
        });

        ui.card().children(|ui| {
            ui.heading("开源协议与项目主页");
            info_row(ui, "开源许可证", self.about.license);
            setting_row(ui, "GitHub 仓库", None, |ui| {
                ui.row().gap(8).items_center().children(|ui| {
                    ui.text(self.about.repo_url).mono().text_sm();
                    if ui.button("复制").outline().small().clicked() {
                        ui.copy_text(self.about.repo_url);
                        self.toast_ok("已复制仓库地址");
                    }
                });
            });
        });
    }
}

impl App for SettingsApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.handle_file_dialogs(ui);

        if let Some((msg, is_err)) = self.pending_toast.take() {
            if is_err {
                ui.toast(msg).danger();
            } else {
                ui.toast(msg).success();
            }
        }

        let theme = ui.theme();
        ui.row()
            .fill()
            .bg(theme.background)
            .children(|ui| {
                self.render_sidebar(ui);

                ui.scroll()
                    .fill()
                    .p(20)
                    .gap(16)
                    .children(|ui| match self.tab {
                        Tab::Theme => self.render_tab_theme(ui),
                        Tab::General => self.render_tab_general(ui),
                        Tab::Keymap => self.render_tab_keymap(ui),
                        Tab::Fuzzy => self.render_tab_fuzzy(ui),
                        Tab::Lexicon => self.render_tab_lexicon(ui),
                        Tab::Advanced => self.render_tab_advanced(ui),
                        Tab::About => self.render_tab_about(ui),
                    });
            });
    }
}

fn setting_row(
    ui: &mut Ui<'_>,
    title: &str,
    subtitle: Option<&str>,
    control: impl FnOnce(&mut Ui<'_>),
) {
    ui.row().w_fill().gap(16).items_center().children(|ui| {
        ui.column().w_fill().gap(2).children(|ui| {
            ui.text(title);
            if let Some(sub) = subtitle {
                ui.text(sub).text_sm().muted();
            }
        });
        control(ui);
    });
}

fn info_row(ui: &mut Ui<'_>, label: &str, value: &str) {
    setting_row(ui, label, None, |ui| {
        ui.text(value).mono().text_sm().selectable();
    });
}

fn rgba_to_cpui(c: ColorRgba) -> Color {
    Color {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a: c.a as f32 / 255.0,
    }
}

fn cpui_to_hex(c: Color) -> String {
    let r = (c.r.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let g = (c.g.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let b = (c.b.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn format_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

pub fn run_cpui_settings(config_path: PathBuf) -> Result<(), cpui::Error> {
    let app = SettingsApp::new(config_path);
    let options = Options::new("azpinyin 设置中心")
        .size(980, 680)
        .min_size(780, 540)
        .centered();
    cpui::run(options, app)
}

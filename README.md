# azpinyin

一款用 Rust 从零设计的跨平台中文拼音输入法引擎与框架（面向 Windows / macOS，预留 Linux 适配），主打**全拼 + 部分简拼、模糊音、中英混输、微软拼音风格 V 模式、窗口级中英文/标点状态记忆、全自定义快捷键**。

## 为什么做 azpinyin

- **根治切窗口乱切回中文**：独立状态管理器按窗口（`PerWindow`）/ 应用（`PerApp`）记忆中英文与标点状态，支持终端/IDE 默认英文规则。
- **中文模式默认英文标点 + 稳定快捷键**：`Ctrl+.` 切换中英标点、单按 `Shift` 切换中英文（与 `Shift+字母` 严格隔离）、支持自定义快捷键绑定。
- **更聪明的整句与中英混输**：基于统一音节格（DAG）+ Bigram N-gram Beam Search 解码，原生支持全拼、纯简拼、全简混拼、模糊音、中英混输及自动中英空格。
- **低磁盘占用**：单一根目录 Cargo Workspace，`[profile.dev]` 关闭增量冗余并精简调试信息，Phase 1 核心 crate 为纯 Rust 标准库（0 外部依赖）。

## Workspace 结构

- `crates/azpinyin-lm`：紧凑二进制词典（`.azdict`）、首字母简拼索引、Bigram 语言模型、人类可读且易同步的用户动态词库（TSV + 删词墓碑）、Rime `.dict.yaml` 与 KenLM `.arpa` 导入器。
- `crates/azpinyin-core`：
  - `pinyin.rs`：全量普通话音节表、`v`/`ü` 兼容、可逐项开关的模糊音展开
  - `lattice.rs`：全拼 + 简拼（含音系剪枝）+ 英文词统一音节格
  - `decoder.rs`：N-gram Beam Search 整句解码、渐进式局部选词、中英混输自动空格
  - `vmode.rs`：数字中文大小写/金融金额、日期时间（`vrq`/`vsj`/`vxq`/`v2026n12y26r`）、安全算式求值（`v(12+34)*5`）、符号/希腊字母/箭头/单位与自定义短语
  - `state.rs`：窗口/应用级中英文与标点状态记忆 + 成对中文引号追踪
  - `keymap.rs`：自定义快捷键解析与单按 `Shift` 状态机
  - `engine.rs`：前端无关的统一 `Engine` 接口（供 CLI / Daemon / Windows TSF / macOS IMKit 复用）
- `crates/azpinyin-config`：统一 `config.toml` 配置读写（零外部依赖）、4 套内置主题（`Fluent Dark` / `Fluent Light` / `Tokyo Night` / `Catppuccin Latte`）与引擎热应用。
- `crates/azpinyin-proto`：零外部依赖操作系统原生 IPC 协议（Windows Named Pipe `\\.\pipe\azpinyin-ipc` / macOS & Linux Unix Domain Socket `/tmp/azpinyin-<user>.sock`，零 TCP 端口）。
- `crates/azpinyin-settings`：按需启动的系统内置 WebView2 原生窗口设置中心（`NavigateToString` + `postMessage` 双向桥接，**零 HTTP、零 TCP 端口**，顶部自带所见即所得候选框主题实时预览，保存后经 Named Pipe 通知后台热重载）。
- `crates/azpinyin-ui-win`：Windows 原生 `Direct2D / DirectWrite` 硬件加速非抢焦点悬浮候选窗（`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST`、Per-Monitor DPI v2、Win11 DWM 原生圆角、智能防屏幕遮挡与不抢焦点鼠标点选/翻页）。
- `crates/azpinyin-daemon`：常驻后台服务（持有 91 万词库 + `.gram` 模型 + 用户词库 + 窗口级状态记忆 + Direct2D 悬浮候选窗 + 系统托盘菜单 + UWP 兼容 Named Pipe / Unix Domain Socket）。
- `frontends/windows-tsf`：极薄 Rust Windows TSF COM DLL（`azpinyin_tsf.dll`，~232 KB，只转发按键/焦点/光标与组合文本，零词库零渲染，永不拖垮宿主程序），附带 `scripts/register-tsf.ps1` 与 `scripts/unregister-tsf.ps1`。
- `frontends/macos-imkit`：极薄 macOS 原生 Swift `IMKInputController` + 原生 AppKit/CoreGraphics 非激活悬浮 `NSPanel` 候选窗（支持全主题/横竖排/鼠标点选/翻页箭头/Mode Toast/光标前上下文/菜单栏快捷菜单）+ 原生 `WKWebView` 设置中心（复用同一份 `ui.html`），附带 `scripts/install-macos.sh` 与 `scripts/uninstall-macos.sh`。
- `crates/azpinyin-dict-builder`：将 Rime 雾凇拼音（`rime-ice` `.dict.yaml`）、英文词表和 Bigram TSV / `.arpa` 编译为紧凑 `.azdict` 文件。
- `crates/azpinyin-cli`：交互式打字测试台与准确率/延迟基准评测工具。

## 快速运行

```powershell
# 运行全量单元测试
cargo test --workspace

# 运行准确率与延迟基准评测
cargo run -p azpinyin-cli -- --bench

# 运行 40 条真实大词库 + N-gram 实战评测
cargo run -p azpinyin-cli -- --dict data/azpinyin.azdict --gram data/raw/zh-hans-t-essay-bgw.gram --real-bench

# 启动交互测试台（支持 /fuzzy on|off, /space on|off, /punct, /lang, /focus <app> <id>）
cargo run -p azpinyin-cli -- --dict data/azpinyin.azdict --gram data/raw/zh-hans-t-essay-bgw.gram

# 编译外部 Rime 雾凇拼音词库为紧凑 .azdict
cargo run -p azpinyin-dict-builder -- --seed --rime data/raw/rime-ice/cn_dicts/8105.dict.yaml --rime data/raw/rime-ice/cn_dicts/base.dict.yaml --rime data/raw/rime-ice/cn_dicts/ext.dict.yaml --en data/raw/rime-ice/en_dicts/en.dict.yaml --en data/raw/rime-ice/en_dicts/en_ext.dict.yaml --out data/azpinyin.azdict
```

> **Windows 提示**：如果系统 `PATH` 中 `coreutils\bin\link.exe` 排在 MSVC `link.exe` 之前，请在 Visual Studio Developer PowerShell 中运行，或在当前终端将 MSVC `bin\Hostx64\x64` 放到 `PATH` 最前面。

## 后续路线

- **Phase 2**：接入完整开源中文词库（如雾凇拼音 `rime-ice` + 现代 N-gram 模型）+ GPUI 非抢焦点悬浮候选窗 Spike 与主题配色系统。
- **Phase 3**：Windows 极薄 Rust TSF COM DLL + 后台常驻 `azpinyin-daemon`（Named Pipe IPC），达到 Windows 日常主力可用。
- **Phase 4**：macOS IMKit 薄壳接入，复用全部核心引擎、词库、快捷键与主题配置。

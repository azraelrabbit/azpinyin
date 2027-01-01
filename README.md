# azpinyin

一款用 Rust 从零构建的轻量、离线、跨平台中文拼音输入法（已支持 Windows TSF、macOS IMKit 与 Linux Fcitx5，三端共享纯 Rust 原生设置中心），专注**全拼 + 部分简拼、模糊音、中英混输、微软拼音风格 V 模式、窗口级状态记忆、自定义快捷键与极低资源占用**。

---

## 快速下载（Latest Release 固定直链）

各平台拥有**独立的 GitHub Actions 发版流水线**（`Release Windows` / `Release macOS` / `Release Linux`），任一平台单独发版时会自动同步更新下方 `latest` 固定直链且互不影响；如需历史版本或校验码可前往 [GitHub Releases](https://github.com/azraelrabbit/azpinyin/releases)。

| 平台 | 发行版 / 架构 | 安装包直链（始终指向最新稳定版） | 安装方式 |
| :--- | :--- | :--- | :--- |
| **Windows** | Windows 10 / 11 (x64) | [azpinyin-latest-windows-x64-setup.exe](https://github.com/azraelrabbit/azpinyin/releases/download/latest/azpinyin-latest-windows-x64-setup.exe) | 双击图形向导安装 |
| **macOS** | Apple Silicon (arm64) | [azpinyin-latest-macos-arm64.pkg](https://github.com/azraelrabbit/azpinyin/releases/download/latest/azpinyin-latest-macos-arm64.pkg) | 推荐终端一键安装（免 Gatekeeper 拦截，见下文） |
| **Linux (Debian / Ubuntu)** | x86_64 (`.deb`) | [azpinyin-latest-linux-amd64.deb](https://github.com/azraelrabbit/azpinyin/releases/download/latest/azpinyin-latest-linux-amd64.deb) | `sudo apt install ./azpinyin-latest-linux-amd64.deb` |
| **Linux (Fedora / RHEL)** | x86_64 (`.rpm`) | [azpinyin-latest-linux-x86_64.rpm](https://github.com/azraelrabbit/azpinyin/releases/download/latest/azpinyin-latest-linux-x86_64.rpm) | `sudo dnf install ./azpinyin-latest-linux-x86_64.rpm` |
| **Linux (Arch / Manjaro)** | x86_64 / aarch64 (`PKGBUILD`) | [PKGBUILD](https://github.com/azraelrabbit/azpinyin/releases/download/latest/PKGBUILD) | 下载后运行 `makepkg -si` 本机编译安装 |

> 提示：精简安装包内置 **195 万万象词库**；安装后打开 **azpinyin 设置中心 → 词库与自学习** 可一键下载并热切换 **万象 LTS `.gram` 语法模型**（支持国内镜像加速）。

---

## 核心特性与实测指标

- **极致轻量（零拷贝 `mmap`）**
  - 采用自研扁平只读格式 `azdict v3` + 原生纯 Rust `Rime::Grammar/1.0`（`.gram`）零拷贝内存映射（Windows `CreateFileMappingW + MapViewOfFile` / macOS & Linux `mmap`，**零额外第三方依赖**）。
  - 挂载 **195.2 万万象词库** + **366.2 MB 万象 LTS `.gram`（9,600 万 DA 节点）** 实测：
    - 加载耗时：词典 **0.23 ms** + 语言模型 **0.15 ms**（亚毫秒冷启动）
    - 引擎私有内存：**1.64 MB**（打字后 **3.72 MB**，整进程 `azpinyin-daemon` 约 **6–9 MB**）
    - 40 句实战评测：**Top-1 40/40 (100.0%)**，平均单键延迟 **~3–4 ms**
- **根治切窗口乱切中英文 & 开发者输入细节**
  - 独立状态管理器支持按窗口（`PerWindow`）/ 按应用（`PerApp`）/ 全局记忆中英文与标点状态，内置常见终端与 IDE 默认英文规则（可在设置中心自由增删）。
  - **数字后自动半角标点**：即使开启中文标点模式，紧跟数字输入 `.` `:` `,` `/` 仍自动保持半角（`3.14`、`12:30`、`192.168.1.1`、`1/2`）。
  - **`im-select` 双向兼容**：Windows TSF 实时双向同步 `GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION`，无缝兼容 Vim / Neovim / VSCodeVim 自动切换中英文而不破坏窗口级状态记忆。
  - **密码框自动停学保护**：Windows TSF（`GUID_COMPARTMENT_EMPTYCONTEXT` / `EM_GETPASSWORDCHAR`）与 macOS（`IsSecureEventInputEnabled()`）自动识别安全输入框，静默停用自学习与 Emoji 旁路，确保敏感内容零落盘；个人词库落盘强制 `fsync` 原子替换防掉电损坏。
  - 中文模式默认英文标点，`Ctrl + .` 切换中英标点，`Ctrl + Shift + F` 切换简/繁体中文，`Ctrl + Space` / 单按 `Shift` / 单按 `Ctrl` 切换中英文，可选 `Shift + Space` 切换全/半角；切换时在光标旁轻闪 850 ms 模式提示气泡（Mode Toast）。
- **内置零依赖 OpenCC 简繁转换 & 全角字符转换**：
  - 内置官方 Apache-2.0 OpenCC 字词表（3,881 单字 + 10,506 消歧词组 + 830 台湾惯用词 + 38 台湾异体字，懒加载 0 字节简体态内存开销），支持 **通用繁体（`s2t`）** 与 **台湾正体 + 惯用词（`s2tw`：软件→軟體、内存→記憶體、鼠标→滑鼠）**，简繁自学习词库自动互通。
  - 完整支持全角字符转换（中英文与空格/数字/标点均可一键切换全角），并在 Windows 托盘与 macOS 菜单栏提供实时勾选状态与快捷开关。
- **高准确度整句与真实上文消歧**
  - 统一音节格（DAG）+ 增量前缀缓存 `DecodeCache` + `.gram` Beam Search 解码；支持全拼、单声母、多字简拼、全简混拼（带鼻音尾与韵母内部拆分保护，杜绝 `yuansheng`→「与啊女生」、`hunjl`→「湖南就了」等异常切分）、11 项模糊音（含川渝 / 两湖 / 江浙沪 / 广东 / 闽台一键预设）、快打拼写纠错（重击塌缩 `zhonngguo`、元音/韵母换位 `xainzai`/`yaun`、声母换位 `hsiqing`）、中英混输与驼峰标识符保留（`baGitHubshang`、`yongMyServicexie`）自动空格、`-`/`=` 或 `[`/`]` 以词定字、`,`/`. ` 翻页（支持 100+ 候选深度翻页）。
  - **零干扰彩色 Emoji 与科学符号伴随推荐**：Direct2D 启用 `ENABLE_COLOR_FONT` 彩色渲染，仅在候选第 4–5 位提供常用 Emoji 与单位/数学符号（如 `duigou`→✅、`xiaoku`→😂、`sheshidu`→℃），绝不抢占 Top-3 汉字词。
  - **光标前真实上文（`CTX`）**：Windows TSF 与 macOS IMKit 起打时均会读取光标前最多 12 个真实字符送入 `.gram` 消歧，点击旧句子中间改字同样精准。
  - **自学习与防误触**：本地 UTF-8 TSV 记录个人高频词与上下文搭配，刚选错上屏立即按 `Backspace` 自动撤销该次学习；支持删除/屏蔽误造词。
- **V 模式 & 实用快捷输入**
  - `v` 开头支持中文数字/大写金融金额（`v2223442`）、安全算式（`v(12+34)*5`）、日期时间（`vrq`/`vsj`/`vxq`/`v2026n12y26r`）、符号/希腊字母/箭头/单位与自定义 V 短语；数字/算式/日期态自动切换为 **`a / b / c ...` 字母直选**（同微软拼音，与日期 `n/y/r` 零冲突）。
  - 支持免 `v` 快捷输入 `rq` / `sj` / `xq` 附带当天日期、当前时间与星期。
- **零 TCP 端口原生跨平台架构**
  - 100% OS 原生 IPC（Windows Named Pipe `\\.\pipe\azpinyin-ipc` / macOS `/tmp/azpinyin-<user>.sock` / Linux `$XDG_RUNTIME_DIR/azpinyin/ipc.sock`，权限 `0600`/`0700`），**无 HTTP 服务器、无监听端口**。
  - **原生悬浮候选框与系统栏贴合**：
    - **Windows 11**：Direct2D / DirectWrite 候选窗（跨屏多 DPI 精确适配、Win11 DWM 圆角）+ TSF 原生任务栏双格 **`[中] [拼]`**（`GUID_LBI_INPUTMODE` 自动跟随浅/深色任务栏显示 `中`/`繁`/`英`，左键切中/英、右键干净选项菜单、无桌面浮条与推广项）。
    - **macOS**：AppKit + `NSVisualEffectView` 磨砂玻璃 `NSPanel` 候选窗（全屏/Spotlight 置顶、进程内免辅助功能权限鼠标点选）+ 原生系统菜单栏 Retina 模板图标 `拼`（自动适配浅/深色菜单栏，零冗余刘海占位图标）+ SF Symbols 快捷菜单与 HIG 圆角 `.icns` 应用图标。
    - **Linux (Wayland / X11)**：极薄 **Fcitx5** 原生插件（`frontends/linux-fcitx5`），候选框交由 Fcitx5 `classicui` / KDE `kimpanel` 原生渲染以 100% 免疫 Wayland 光标定位与分数缩放问题；支持 `CapabilityFlag::Preedit` 自动回退、`CapabilityFlag::Password` 密码框停学、UTF-8 安全的 `SurroundingText` 上文提取、850 ms 原生 `AuxUp` Mode Toast、Fcitx5 `StatusArea` 快捷菜单与配色同步。
    - 三端共用 4 套预设主题（`Fluent Dark` / `Fluent Light` / `Tokyo Night` / `Catppuccin Latte`）、自定义配色与横/竖排布局。
  - **三端统一纯 Rust 原生设置中心（零浏览器 / 零 WebView）**：基于纯 CPU 脏区渲染的 `cpui` 实现（Windows / macOS / Linux 100% 共享同一套 Rust 代码，彻底去除 WebView2 / WKWebView / WebKitGTK 依赖与 GPU 驱动兼容风险），关窗即退出零常驻内存；内置 7 大分页、实时候选框主题预览、原生文件选择框（导入/导出 TSV）以及**万象 `.gram` 语言模型在线下载（支持镜像加速、实时进度条与自定义直链）与热切换**。
- **严格控制磁盘空间**
  - 单一根目录 Cargo Workspace，统一 `windows` 依赖特性集，`[profile.dev]` 采用 `opt-level = 2`、`incremental = false`、`debug = "line-tables-only"`，避免重复编译产物膨胀。

---

## 默认快捷键与常用操作速查

| 功能 | 默认按键 | 说明 |
| :--- | :--- | :--- |
| 切换中 / 英文 | `Ctrl + Space`（Windows）<br>单按 `Shift`（macOS 默认开启） | 可在设置中心自由启用/组合 `Ctrl + Space`、单按 `Shift`、单按 `Ctrl` |
| 切换中 / 英标点 | `Ctrl + .` | 中文模式下默认英文标点，随时一键切换并弹出 Mode Toast |
| 切换简 / 繁体中文 | 托盘 / 菜单栏（快捷键默认留空防误触） | 支持 OpenCC 通用繁体（`s2t`）与台湾正体惯用词（`s2tw`），可在设置中心自定义快捷键 |
| 切换全 / 半角字符 | `Shift + Space`（设置中心开启）或托盘/菜单栏 | 中英文态均支持 ASCII 与空格转全角字符，角标附带 `全` 提示 |
| 上屏候选词 | `Space` / `1`–`9` / 鼠标点击 | 空格上屏高亮项；数字/算式/日期 V 模式自动切换 `a`–`i` 直选 |
| 原文上屏 / 清空 | `Enter` 或 `Shift + Enter` / `Esc` | 回车原样输出当前拼音或英文；`Esc` 取消组合 |
| 移动高亮 / 翻页 | `←` `→` `↑` `↓` / `,` `.` / `PgUp` `PgDn` | 支持候选窗右上角 `‹` `›` 鼠标点击翻页；可选 `-` `=` 或 `[` `]` 翻页 |
| 以词定字 | `-`（首字） / `=`（尾字） | 可在设置中心改为 `[` / `]` 或关闭 |
| 删除 / 屏蔽候选词 | `Ctrl + Delete`（Windows）<br>`Ctrl + Backspace` 或 `Ctrl + Fn + Delete`（macOS） | 从自学习或候选列表中屏蔽误造词，可在设置中心随时恢复 |
| 撤销误学 | 选错上屏后立刻按 `Backspace` | 自动回退刚写入 `user_dict.tsv` 的词频与上下文搭配加成 |
| V 模式 / 日期时间 | `v1234`、`v(12+34)*5`、`vrq`、`vsj`、`rq`/`sj`/`xq` | 支持自定义短语（拼音模式直出）与自定义 V 模式片段 |

---

## 架构与目录结构

| 路径 | 职责 |
| :--- | :--- |
| `crates/azpinyin-lm` | 零依赖只读 `mmap` 封装、`azdict v3` 扁平词典、原生 `.gram` Double-Array Trie 读取器、UTF-8 TSV 用户词库（含退格撤销与删词墓碑）、Rime/万象（含声调与辅码清洗）/搜狗 `.scel` / KenLM `.arpa` 导入器 |
| `crates/azpinyin-core` | 音节表与模糊音 (`pinyin.rs`)、统一音节格 (`lattice.rs`)、带增量前缀缓存的 Beam Search 解码器 (`decoder.rs`)、V 模式 (`vmode.rs`)、状态记忆 (`state.rs`)、快捷键状态机 (`keymap.rs`)、可插拔 `Reranker` 接口 (`reranker.rs`) 与统一 `Engine` (`engine.rs`) |
| `crates/azpinyin-config` | 零依赖 `config.toml` 配置读写、4 套内置主题与引擎热重载 |
| `crates/azpinyin-proto` | 零依赖单行 IPC 协议（Windows Named Pipe / Unix Domain Socket，含 `FOCUS`/`BLUR`/`CTX`/`TESTKEY`/`KEY`/`GETPOPUP`/`GETTHEME`/`SETTHEME`/`TOGGLE_LANG`/`TOGGLE_PUNCT`/`RELOAD`） |
| `crates/azpinyin-ui-win` | Windows 原生 Direct2D / DirectWrite 非抢焦点悬浮候选框（跨屏多 DPI 自适应、防屏幕裁切、鼠标点选与翻页） |
| `crates/azpinyin-settings` | 三端统一纯 Rust 原生设置中心（基于 `cpui` 纯 CPU 渲染，零浏览器/零 WebView/零 GPU 依赖，含 7 大分页、实时候选框预览、万象 `.gram` 在线下载/校验/热切换、自学习/屏蔽词表格管理、原生 TSV 导入导出与方言模糊音预设） |
| `crates/azpinyin-daemon` | 单实例后台引擎（Windows `CreateMutexW` + Direct2D UI + 托盘 + `WH_KEYBOARD_LL` + UWP/LPAC Named Pipe；macOS/Linux `flock` 单实例锁 + XDG/Unix Socket + `catch_unwind` + `SIGHUP`/`SIGTERM`/`SIGINT` 优雅落盘） |
| `crates/azpinyin-dict-builder` | 词库编译工具，支持合并 `--seed`、`--rime`（万象/雾凇）、`--scel`（搜狗细胞词库）、`--en`、`--bigram` 输出 `azdict v3` |
| `crates/azpinyin-cli` | 命令行交互式打字测试台与 40 句实战准确率/延迟评测工具 |
| `frontends/windows-tsf` | 极薄 Rust Windows TSF COM DLL（`azpinyin_tsf.dll`，~270 KB，支持 `TF_ES_ASYNCDONTCARE` 兼容 Windows 终端/UWP/WinUI3、读取光标前上下文、监听 `OPENCLOSE`/`INPUTMODE_CONVERSION` Compartment） |
| `frontends/macos-imkit` | macOS 原生 Swift `IMKInputController` + 非激活 `NSPanel` 候选窗（全主题/横竖排/鼠标点选/翻页/Mode Toast/光标前上下文/菜单栏菜单） |
| `frontends/linux-fcitx5` | Linux 极薄 C++ Fcitx5 插件（Wayland/X11 原生光标锚定、非阻塞 daemon 自愈、防 `Reset` 误上屏、过滤 `NumLock`/Dead keys、密码框停学、UTF-8 上文与 `StatusArea` 状态栏菜单） |
| `scripts/` | Windows / macOS / Linux 一键构建、安装、卸载与打包脚本 |

---

## 词库与语言模型准备

仓库已通过 `.gitignore` 排除 `/data/`（大体积词库与模型文件不入 Git）。若未准备外部词库，`azpinyin-daemon` 会自动回退到内置精简词库保证可运行；**推荐搭配万象词库 + 万象增强 `.gram` 模型**获得最佳整句体验：

1. **语法语言模型（`.gram`）**：打开 **azpinyin 设置中心 → 词库与自学习 → 语法语言模型**，即可直接一键下载并启用万象 LTS 简体 / 繁体或 Rime 轻量 `.gram`（支持 GitHub 镜像加速、实时进度条、二进制校验与 `< 1 ms` 后台热切换，Windows 与 macOS 均无需管理员权限）；也可手动放置到 `data/raw/wanxiang-lts-zh-hans.gram` 或用户 `models/` 目录。
2. 使用 `azpinyin-dict-builder` 将万象原生核心词库编译为紧凑零拷贝的 `data/azpinyin.azdict`（与 `wanxiang-lts-zh-hans.gram` 同源配套，100% CC BY 4.0）：

```bash
# 推荐：采用万象官方 wanxiang.dict.yaml 核心词表（字表 + 基础 + 多音 + 错音 + 地名 + 名人 + 艺人 + 英文），配合 --seed-en 注入常用开发英文词
cargo run -p azpinyin-dict-builder -- --seed-en \
  --rime data/raw/wanxiang/dicts/dicts/zi.dict.yaml@1.0 \
  --rime data/raw/wanxiang/dicts/dicts/jichu.dict.yaml@1.0 \
  --rime data/raw/wanxiang/dicts/dicts/duoyin.dict.yaml@1.0 \
  --rime data/raw/wanxiang/dicts/dicts/cuoyin.dict.yaml@0.5 \
  --rime data/raw/wanxiang/dicts/dicts/diming.dict.yaml@1.0 \
  --rime data/raw/wanxiang/dicts/dicts/mingren.dict.yaml@0.8 \
  --rime data/raw/wanxiang/dicts/dicts/yiren.dict.yaml@0.6 \
  --en data/raw/wanxiang/dicts/dicts/en.dict.yaml \
  --out data/azpinyin.azdict
```

---

## Windows 安装包制作与安装 / 卸载

### 1. 正规图形安装包（推荐给最终用户）

项目提供零 PowerShell 依赖的 **NSIS 64 位中文图形安装包**（支持 UAC 提权、LZMA Solid 压缩、开始菜单置顶 `uiAccess` 原生 CryptoAPI 自签与自动回退、UWP/LPAC 权限、Windows「设置 → 应用」标准卸载项与重启清理锁定 DLL）：

```powershell
# 生成精简离线安装包（内置程序 + 209 万词典，默认按 Cargo.toml + Git 提交数自动递增版本号，如 0.1.0.8）
powershell -ExecutionPolicy Bypass -File scripts\build-windows-installer.ps1

# 递增语义化版本号（自动同步 Cargo.toml 与 macOS Info.plist）并打包：
powershell -ExecutionPolicy Bypass -File scripts\build-windows-installer.ps1 -Bump patch

# 如需附带 366 MB 万象 .gram 生成全量离线安装包，或启用 LTO + strip：
powershell -ExecutionPolicy Bypass -File scripts\build-windows-installer.ps1 -Release -IncludeGram
```

> **GitHub Actions 分平台独立发版**：在仓库 Actions 页面可按需单独触发 **Release Windows**（`win-v*`）、**Release macOS**（`macos-v*`）或 **Release Linux**（`linux-v*`），单平台迭代无需重编全平台，发版后会自动同步更新 `latest` 汇总直链；大版本里程碑也可触发 **Release All Platforms**（或推送 `v*` Tag）一次编齐三端全部安装包。

双击生成的 `azpinyin-Setup-0.1.0-x64.exe` 按中文向导完成安装，安装后按 **`Win + Space`** 切换到 **azpinyin 中文拼音**；卸载可直接从 **Windows 设置 → 应用 → 已安装的应用** 或开始菜单「卸载 azpinyin」完成（默认询问是否保留个人配置与自学习词库）。

### 2. 开发期命令行快速部署 / 卸载

> 供本地开发调试使用，安装前请确保已编译 `target\debug\` 产物及 `data\azpinyin.azdict`。

以**管理员身份**打开 PowerShell：

```powershell
# 1. 编译 Windows 所需产物
cargo build -p azpinyin-daemon -p azpinyin-settings -p azpinyin-tsf

# 2. 一键安装到 C:\Program Files\azpinyin（含本机自签 uiAccess=true 支持开始菜单搜索框置顶、
#    UWP/Windows 终端/LPAC 权限、开机静默自启、开始菜单快捷方式，自动迁移并注销旧开发注册）
powershell -ExecutionPolicy Bypass -File scripts\install-windows.ps1

# 一键卸载（默认保留 %APPDATA%\azpinyin 中的个人配置和自学习词库）
powershell -ExecutionPolicy Bypass -File scripts\uninstall-windows.ps1

# 彻底卸载（同时清除个人配置和自学习词库）
powershell -ExecutionPolicy Bypass -File scripts\uninstall-windows.ps1 -PurgeUserData
```

安装完成后：
- 按 **`Win + Space`** 切换到 **azpinyin 中文拼音** 即可使用；
- 右键右下角系统托盘图标或在开始菜单打开 **azpinyin 设置中心** 可调整快捷键、应用默认语言规则、主题预览与自学习词库。

> **开发调试模式**：若不安装到 `Program Files`，也可用管理员 PowerShell 运行 `scripts\register-tsf.ps1` 直接注册 `target\debug\azpinyin_tsf.dll` 并启动 `target\debug\azpinyin-daemon.exe`（此时配置读写根目录 `data/`）；注销可使用 `scripts\unregister-tsf.ps1`。

---

## macOS 安装包制作与安装 / 卸载

### 1. 直接安装预编译 Release（推荐，免 `xattr` / Gatekeeper 拦截）

由于开源版暂未购买付费 Apple Developer ID（99 美元/年）进行苹果公证，浏览器直接下载 `.pkg` 会被系统写入 `com.apple.quarantine` 隔离属性并触发 Gatekeeper 拦截。推荐通过终端一键脚本安装（`curl` 下载不带隔离属性，自动校验 `SHA256SUMS.txt` 并完成安装）：

```bash
# 一键下载最新 Release 并完成系统级安装（免手动 xattr）
curl -fsSL https://raw.githubusercontent.com/azraelrabbit/azpinyin/master/scripts/install-macos-release.sh | bash

# 如更偏好原生图形安装向导（同样无 Gatekeeper 拦截）：
curl -fsSL https://raw.githubusercontent.com/azraelrabbit/azpinyin/master/scripts/install-macos-release.sh | bash -s -- --gui

# 国内网络可使用 GitHub 镜像加速：
curl -fsSL https://raw.githubusercontent.com/azraelrabbit/azpinyin/master/scripts/install-macos-release.sh | bash -s -- --mirror https://ghfast.top/
```

如果选择从浏览器手动下载 `.pkg`：双击提示「Apple 无法验证」后点击 **完成**，前往 **系统设置 → 隐私与安全性** 最底部点击 **仍要打开** 即可图形化继续安装（无需敲 `xattr` 命令）。

### 2. 本地制作原生 `.pkg` 图形安装包

> 需在 macOS 主机运行，仅依赖 Rust 工具链与系统自带 Xcode Command Line Tools（提供 `swiftc`、`codesign`、`pkgbuild`、`productbuild`，零第三方打包工具依赖）。

```bash
# 生成双击即可安装的原生 macOS 中文图形安装包（dist/azpinyin-0.1.0-macos-<arch>.pkg）
./scripts/build-macos-pkg.sh

# 启用 LTO + strip 优化并附带 366 MB 万象 .gram 生成全量离线包：
./scripts/build-macos-pkg.sh --release --include-gram

# 正式发布签名（可选，支持 Apple Developer ID Application / Installer 证书）：
./scripts/build-macos-pkg.sh --release --sign-app "Developer ID Application: ..." --sign-pkg "Developer ID Installer: ..."
```

`.pkg` 安装器会将输入法部署到系统级 `/Library/Input Methods/AzPinyin.app` 与 `/Library/Application Support/azpinyin/`，写入系统级 `/Library/LaunchAgents/dev.azpinyin.daemon.plist`（在每个登录用户的 Aqua 桌面会话中自动启动并由 `launchd` `KeepAlive=true` 服务级保活，且 IMKit 端自带断连自愈拉起），安装结束时自动调用 `TISRegisterInputSource` 注册并启用输入法（免注销），各用户个人配置与自学习词库仍独立保存在 `~/Library/Application Support/azpinyin/`。卸载命令：`sudo "/Library/Application Support/azpinyin/uninstall.sh"`（加 `--purge` 同时清除个人数据）。

### 3. 开发期一键编译、安装与卸载（用户级目录）

```bash
# 一键编译并安装（默认 dev profile 已启用 opt-level=2 节省磁盘；加 --release 可启用 LTO + strip）
./scripts/install-macos.sh
# ./scripts/install-macos.sh --release

# 一键卸载（默认保留 ~/Library/Application Support/azpinyin/ 中的 config.toml 和 user_dict.tsv）
./scripts/uninstall-macos.sh

# 彻底卸载（连同清除个人配置与自学习词库）
./scripts/uninstall-macos.sh --purge
```

安装脚本会自动完成：
1. 编译 `azpinyin-daemon`、`azpinyin-settings` 并部署到 `~/Library/Application Support/azpinyin/bin/`（同时复制 `data/azpinyin.azdict` 与 `.gram` 模型，保留已有用户配置与自学习词库）；
2. 编译原生 Swift IMKit 输入法 `~/Library/Input Methods/AzPinyin.app` 与独立 `WKWebView` 设置中心 `AzPinyin.app/Contents/Helpers/AzPinyinSettings.app`，并执行 Apple Silicon 必需的 ad-hoc `codesign`；
3. 写入并加载 `~/Library/LaunchAgents/dev.azpinyin.daemon.plist` 实现开机自启与崩溃保活（日志输出到 `~/Library/Logs/azpinyin-daemon.log`）。

首次启用与使用提示：
- 打开 **系统设置 → 键盘 → 输入法 → 编辑 → `+`**，在 **简体中文** 下添加 **azpinyin 中文拼音**（首次安装如列表未刷新，注销重登一次即可）；
- 点击顶部菜单栏输入法图标可直接切换中/英文、中/英标点、4 套候选框主题、打开设置中心或重载配置；
- 默认已开启**单按 `Shift`** 切换中英文；若希望用 `Ctrl + Space` 切换，请在 **系统设置 → 键盘 → 键盘快捷键 → 输入法** 中关闭系统默认的 `Ctrl + Space` 占用。

---

## Linux (Fcitx5 · Wayland / X11) 安装与卸载

### 1. 直接安装预编译发行版包（推荐）

- **Ubuntu / Debian (`.deb`)**：
  ```bash
  curl -fLO https://github.com/azraelrabbit/azpinyin/releases/download/latest/azpinyin-latest-linux-amd64.deb
  sudo apt install ./azpinyin-latest-linux-amd64.deb
  systemctl --user enable --now azpinyin-daemon.service
  fcitx5-remote -r
  ```
- **Fedora / RHEL (`.rpm`)**：
  ```bash
  curl -fLO https://github.com/azraelrabbit/azpinyin/releases/download/latest/azpinyin-latest-linux-x86_64.rpm
  sudo dnf install ./azpinyin-latest-linux-x86_64.rpm
  systemctl --user enable --now azpinyin-daemon.service
  fcitx5-remote -r
  ```
- **Arch Linux / Manjaro (`PKGBUILD`)**：
  ```bash
  curl -fLO https://github.com/azraelrabbit/azpinyin/releases/download/latest/PKGBUILD
  makepkg -si
  systemctl --user enable --now azpinyin-daemon.service
  fcitx5-remote -r
  ```

### 2. 本地制作 `.deb` / `.rpm` 或源码一键安装

构建依赖（纯 Rust 设置中心零 GTK/Qt/WebKit 依赖，仅 Fcitx5 前端插件需要 CMake 与 `Fcitx5Core` 头文件）：

```bash
# Debian / Ubuntu:
sudo apt install build-essential cmake pkg-config libfcitx5core-dev dpkg-dev fcitx5
# Arch Linux:
sudo pacman -S base-devel cmake fcitx5
# Fedora:
sudo dnf install gcc-c++ cmake fcitx5-devel rpm-build fcitx5
```

本地打包或源码一键编译安装：

```bash
# 本地生成 .deb / .rpm 安装包（产物位于 dist/）
./scripts/build-linux-deb.sh --release
./scripts/build-linux-rpm.sh --release

# 或直接源码编译安装（默认用户级 ~/.local/；加 --system 安装到 /usr/local）
./scripts/install-linux.sh --release
# sudo ./scripts/install-linux.sh --system --release

# 一键卸载（默认保留 ~/.config/azpinyin 与 ~/.local/share/azpinyin/user_dict.tsv；加 --purge 彻底清除）
./scripts/uninstall-linux.sh
```

安装完成后：
- 打开 `fcitx5-configtool` 搜索并添加 **azpinyin 中文拼音**；
- Linux 默认开启**单按 `Shift`** 在 azpinyin 内部切换中/英文（保留窗口级状态记忆），将 `Ctrl + Space` 留给 Fcitx5 管理系统引擎切换；
- 通过 Fcitx5 状态栏菜单点击 **设置中心** 或直接运行 `azpinyin-settings` 打开纯 Rust 原生设置窗口。

---

## 配置文件与用户数据路径

| 运行模式 | `config.toml` 与 `user_dict.tsv` 路径 | 词典 / `.gram` 路径 |
| :--- | :--- | :--- |
| Windows 安装版（`Program Files`） | `%APPDATA%\azpinyin\` | `C:\Program Files\azpinyin\data\` |
| macOS 安装版（`.pkg` 系统级 / 开发版） | `~/Library/Application Support/azpinyin/` | `/Library/Application Support/azpinyin/data/` |
| Linux 安装版（XDG 标准） | `~/.config/azpinyin/config.toml`<br>`~/.local/share/azpinyin/user_dict.tsv` | `~/.local/share/azpinyin/data/` 或 `/usr/local/share/azpinyin/data/` |
| 本地开发运行（`target/debug/`） | `<repo>/data/` | `<repo>/data/` |

---

## 开发、测试与基准评测

```powershell
# 运行全量单元测试（40 项测试）
cargo test --workspace

# 编译全量核心组件与工具
cargo build -p azpinyin-daemon -p azpinyin-settings -p azpinyin-tsf -p azpinyin-dict-builder -p azpinyin-cli

# 运行内置精简词库基准评测
cargo run -p azpinyin-cli -- --bench

# 运行 40 句真实大词库 + 万象 .gram 实战评测
cargo run -p azpinyin-cli -- --dict data/azpinyin.azdict --gram data/raw/wanxiang-lts-zh-hans.gram --real-bench

# 启动命令行交互测试台（支持 /fuzzy on|off, /space on|off, /punct, /lang, /focus <app> <id>）
cargo run -p azpinyin-cli -- --dict data/azpinyin.azdict --gram data/raw/wanxiang-lts-zh-hans.gram
```

> **Windows 编译环境提示**：如果系统 `PATH` 中 `coreutils\bin\link.exe` 排在 MSVC `link.exe` 之前，请在 Visual Studio Developer PowerShell 中构建，或将 MSVC `bin\Hostx64\x64` 与 Windows SDK `bin\<ver>\x64`（含 `mt.exe`）放到 `PATH` 最前面。

---

## 后续规划与演进

- **Linux 版测试与前端适配（下一阶段重点）**：基于已就绪的 Linux `mmap` 零拷贝词库/模型加载与 Unix Domain Socket 后台守护进程，推进 Linux 实机测试与 Fcitx5 / IBus 输入法前端集成、Wayland/X11 候选窗体验及发行版打包。
- **可选端侧轻量神经重排插件**：基于已预留的 `Reranker` trait，以“默认关闭 + 80–120 ms 防抖异步 + 纯 CPU INT8 + 空闲自动卸载”方式接入轻量本地 ONNX 重排模型。

---

## 许可协议与第三方声明

- **程序本体代码**：采用 **MIT + NO CLAUDE License (`MITNC-1.0`, `SPDX-License-Identifier: LicenseRef-MITNC-1.0`)**，完整条款见 [LICENSE](LICENSE)。
- **第三方词表、词典、语言模型与依赖**：严格遵循各自上游原始协议，不受 `MITNC-1.0` 附加排他条款约束（详见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)）：
  - **OpenCC 简繁词表**：Apache-2.0（`BYVoid/OpenCC`）
  - **万象原生词库与 `.gram` 模型**：CC BY 4.0（`amzxyz/rime-wanxiang-data`、`amzxyz/RIME-LMDG`）
  - **Rime 官方轻量 `.gram`（设置中心按需直链下载）**：LGPL-3.0（`lotem/rime-octagram-data`）

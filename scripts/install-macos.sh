#!/usr/bin/env bash
set -euo pipefail

# 一键编译并安装 azpinyin 中文拼音输入法到 macOS：
# - 后台引擎与词库 -> ~/Library/Application Support/azpinyin/
# - 原生 IMKit 输入法与 WKWebView 设置中心 -> ~/Library/Input Methods/AzPinyin.app
# - 开机自启与崩溃保活 -> ~/Library/LaunchAgents/dev.azpinyin.daemon.plist
#
# 用法：
#   ./scripts/install-macos.sh            # 默认使用 dev (已开 opt-level=2，省磁盘)
#   ./scripts/install-macos.sh --release  # 启用 LTO + strip 全量发布优化

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
SUPPORT_DIR="$HOME/Library/Application Support/azpinyin"
APP_DIR="$HOME/Library/Input Methods/AzPinyin.app"
SETTINGS_APP="$APP_DIR/Contents/Helpers/AzPinyinSettings.app"
LAUNCH_DIR="$HOME/Library/LaunchAgents"
PLIST_PATH="$LAUNCH_DIR/dev.azpinyin.daemon.plist"
LOG_DIR="$HOME/Library/Logs"
UID_NUM="$(id -u)"

CARGO_PROFILE_ARGS=()
TARGET_SUBDIR="debug"
for arg in "$@"; do
  case "$arg" in
    --release)
      CARGO_PROFILE_ARGS+=(--release)
      TARGET_SUBDIR="release"
      ;;
  esac
done

echo "=== [1/7] 编译 Rust 引擎 (azpinyin-daemon & azpinyin-settings) ==="
cargo build --manifest-path "$ROOT_DIR/Cargo.toml" "${CARGO_PROFILE_ARGS[@]}" -p azpinyin-daemon -p azpinyin-settings

BIN_DIR="$ROOT_DIR/target/$TARGET_SUBDIR"
if [[ ! -x "$BIN_DIR/azpinyin-daemon" || ! -x "$BIN_DIR/azpinyin-settings" ]]; then
  echo "错误：未找到编译产物 ($BIN_DIR)" >&2
  exit 1
fi

echo "=== [2/7] 停止旧版后台引擎与输入法进程 ==="
launchctl bootout "gui/$UID_NUM" "$PLIST_PATH" 2>/dev/null || true
pkill -x azpinyin-daemon 2>/dev/null || true
pkill -x AzPinyinSettings 2>/dev/null || true
pkill -x AzPinyin 2>/dev/null || true
sleep 0.3

echo "=== [3/7] 安装引擎二进制与词库到 $SUPPORT_DIR ==="
mkdir -p "$SUPPORT_DIR/bin" "$SUPPORT_DIR/data/raw" "$LOG_DIR"
cp -f "$BIN_DIR/azpinyin-daemon" "$SUPPORT_DIR/bin/azpinyin-daemon"
cp -f "$BIN_DIR/azpinyin-settings" "$SUPPORT_DIR/bin/azpinyin-settings"
chmod +x "$SUPPORT_DIR/bin/azpinyin-daemon" "$SUPPORT_DIR/bin/azpinyin-settings"

if [[ -f "$ROOT_DIR/data/azpinyin.azdict" ]]; then
  cp -f "$ROOT_DIR/data/azpinyin.azdict" "$SUPPORT_DIR/data/azpinyin.azdict"
  echo "  已安装词典: azpinyin.azdict"
else
  echo "  警告：未找到 data/azpinyin.azdict，将回退使用内置小词库。"
fi

if [[ -f "$ROOT_DIR/data/raw/wanxiang-lts-zh-hans.gram" ]]; then
  cp -f "$ROOT_DIR/data/raw/wanxiang-lts-zh-hans.gram" "$SUPPORT_DIR/data/raw/wanxiang-lts-zh-hans.gram"
  echo "  已安装万象增强语言模型: wanxiang-lts-zh-hans.gram (零拷贝 mmap)"
elif [[ -f "$ROOT_DIR/data/raw/zh-hans-t-essay-bgw.gram" ]]; then
  cp -f "$ROOT_DIR/data/raw/zh-hans-t-essay-bgw.gram" "$SUPPORT_DIR/data/raw/zh-hans-t-essay-bgw.gram"
  echo "  已安装语言模型: zh-hans-t-essay-bgw.gram"
fi

# 迁移开发目录的个人配置与自学习词库（仅当目标不存在时，避免覆盖已有数据）
for uf in config.toml user_dict.tsv; do
  if [[ -f "$ROOT_DIR/data/$uf" && ! -f "$SUPPORT_DIR/$uf" ]]; then
    cp -f "$ROOT_DIR/data/$uf" "$SUPPORT_DIR/$uf"
    echo "  已迁移用户文件: $SUPPORT_DIR/$uf"
  fi
done

echo "=== [4/7] 编译原生 Swift IMKit 输入法 (AzPinyin.app) ==="
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS"
cp -f "$ROOT_DIR/frontends/macos-imkit/Info.plist" "$APP_DIR/Contents/Info.plist"
swiftc \
  -O \
  -framework Cocoa \
  -framework InputMethodKit \
  "$ROOT_DIR/frontends/macos-imkit/Sources/AzPinyinController.swift" \
  "$ROOT_DIR/frontends/macos-imkit/Sources/CandidatePanel.swift" \
  -o "$APP_DIR/Contents/MacOS/AzPinyin"

echo "=== [5/7] 编译原生 WKWebView 设置中心 (AzPinyinSettings.app) ==="
mkdir -p "$SETTINGS_APP/Contents/MacOS" "$SETTINGS_APP/Contents/Resources"
cp -f "$ROOT_DIR/frontends/macos-imkit/SettingsInfo.plist" "$SETTINGS_APP/Contents/Info.plist"
cp -f "$ROOT_DIR/crates/azpinyin-settings/src/ui.html" "$SETTINGS_APP/Contents/Resources/ui.html"
swiftc \
  -O \
  -framework Cocoa \
  -framework WebKit \
  "$ROOT_DIR/frontends/macos-imkit/Sources/SettingsApp.swift" \
  -o "$SETTINGS_APP/Contents/MacOS/AzPinyinSettings"

echo "=== [6/7] 执行 Apple Silicon / macOS 本机 ad-hoc 代码签名 ==="
codesign --force --deep --sign - "$APP_DIR"

echo "=== [7/7] 配置并启动 LaunchAgent 开机自启保活 ==="
mkdir -p "$LAUNCH_DIR"
cat > "$PLIST_PATH" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>dev.azpinyin.daemon</string>
    <key>ProgramArguments</key>
    <array>
        <string>$SUPPORT_DIR/bin/azpinyin-daemon</string>
    </array>
    <key>WorkingDirectory</key>
    <string>$SUPPORT_DIR</string>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
    <key>StandardOutPath</key>
    <string>$LOG_DIR/azpinyin-daemon.log</string>
    <key>StandardErrorPath</key>
    <string>$LOG_DIR/azpinyin-daemon.log</string>
</dict>
</plist>
EOF

launchctl bootstrap "gui/$UID_NUM" "$PLIST_PATH" 2>/dev/null || launchctl load -w "$PLIST_PATH"

echo ""
echo "安装完成！"
echo "  输入法包 : $APP_DIR"
echo "  后台数据 : $SUPPORT_DIR (config.toml / user_dict.tsv)"
echo "  后台日志 : $LOG_DIR/azpinyin-daemon.log"
echo ""
echo "首次安装步骤："
echo "  1. 打开「系统设置 -> 键盘 -> 输入法 -> 编辑 -> +」，在简体中文下添加「azpinyin 中文拼音」（如列表未刷新，请注销重登一次）。"
echo "  2. 默认已开启「单按 Shift」切换中英文，并支持顶部菜单栏图标快速切换主题 / 打开设置中心。"
echo "  3. 若希望用 Ctrl+Space 切换中英文，请在「系统设置 -> 键盘 -> 键盘快捷键 -> 输入法」中关闭系统默认的 Ctrl+Space 占用。"

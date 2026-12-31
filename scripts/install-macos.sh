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

BASE_VERSION="$(grep -m1 '^version' "$ROOT_DIR/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/')"
BASE_VERSION="${BASE_VERSION:-0.1.0}"
BUILD_NUM="$(git -C "$ROOT_DIR" rev-list --count HEAD 2>/dev/null || echo 1)"
VERSION="${BASE_VERSION}.${BUILD_NUM}"
GIT_COMMIT="$(git -C "$ROOT_DIR" rev-parse --short HEAD 2>/dev/null || echo dev)"

echo "=== [1/7] 编译 Rust 引擎 (azpinyin-daemon & azpinyin-settings, v$VERSION) ==="
AZPINYIN_VERSION="$VERSION" AZPINYIN_GIT_COMMIT="$GIT_COMMIT" \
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
mkdir -p \
  "$APP_DIR/Contents/MacOS" \
  "$APP_DIR/Contents/Resources/Base.lproj" \
  "$APP_DIR/Contents/Resources/zh-Hans.lproj" \
  "$APP_DIR/Contents/Resources/en.lproj"
cp -f "$ROOT_DIR/frontends/macos-imkit/Info.plist" "$APP_DIR/Contents/Info.plist"
if [[ -x /usr/libexec/PlistBuddy ]]; then
  /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP_DIR/Contents/Info.plist" || true
  /usr/libexec/PlistBuddy -c "Set :CFBundleVersion $BUILD_NUM" "$APP_DIR/Contents/Info.plist" || true
fi
cat > "$APP_DIR/Contents/Resources/Base.lproj/InfoPlist.strings" <<'EOF'
"CFBundleDisplayName" = "azpinyin 中文拼音";
"CFBundleName" = "azpinyin";
"dev.azpinyin.inputmethod.AzPinyin" = "azpinyin 中文拼音";
"dev.azpinyin.inputmethod.AzPinyin.Hans" = "azpinyin 中文拼音";
EOF
cat > "$APP_DIR/Contents/Resources/zh-Hans.lproj/InfoPlist.strings" <<'EOF'
"CFBundleDisplayName" = "azpinyin 中文拼音";
"CFBundleName" = "azpinyin";
"dev.azpinyin.inputmethod.AzPinyin" = "azpinyin 中文拼音";
"dev.azpinyin.inputmethod.AzPinyin.Hans" = "azpinyin 中文拼音";
EOF
cat > "$APP_DIR/Contents/Resources/en.lproj/InfoPlist.strings" <<'EOF'
"CFBundleDisplayName" = "azpinyin Pinyin";
"CFBundleName" = "azpinyin";
"dev.azpinyin.inputmethod.AzPinyin" = "azpinyin Pinyin";
"dev.azpinyin.inputmethod.AzPinyin.Hans" = "azpinyin Pinyin";
EOF
if command -v plutil >/dev/null 2>&1; then
  plutil -lint "$APP_DIR/Contents/Info.plist"
  for sf in \
    "$APP_DIR/Contents/Resources/Base.lproj/InfoPlist.strings" \
    "$APP_DIR/Contents/Resources/zh-Hans.lproj/InfoPlist.strings" \
    "$APP_DIR/Contents/Resources/en.lproj/InfoPlist.strings"; do
    plutil -lint "$sf"
    plutil -convert binary1 "$sf"
  done
fi

# 安装 macOS 原生矢量模板菜单栏图标 (AzPinyinMenuIconTemplate.pdf，配合 TISIconIsTemplate 自动适配浅/深色菜单栏)
if [[ -f "$ROOT_DIR/assets/icons/AzPinyinMenuIconTemplate.pdf" ]]; then
  cp -f "$ROOT_DIR/assets/icons/AzPinyinMenuIconTemplate.pdf" \
    "$APP_DIR/Contents/Resources/AzPinyinMenuIconTemplate.pdf"
else
  echo "错误：未找到矢量菜单栏模板图标 assets/icons/AzPinyinMenuIconTemplate.pdf" >&2
  exit 1
fi

# 生成标准 macOS HIG 多分辨率应用图标 (.icns，带 10% 画布边距圆角矩形)
ICON_TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$ICON_TMP_DIR"' EXIT
ICNS_OUT="$ICON_TMP_DIR/AzPinyin.icns"
if [[ -f "$ROOT_DIR/assets/icons/macos_app_icon_512.png" ]] && command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
  ICONSET_DIR="$ICON_TMP_DIR/AzPinyin.iconset"
  mkdir -p "$ICONSET_DIR"
  SRC_ICON="$ROOT_DIR/assets/icons/macos_app_icon_512.png"
  sips -z 16 16     "$SRC_ICON" --out "$ICONSET_DIR/icon_16x16.png"      >/dev/null
  sips -z 32 32     "$SRC_ICON" --out "$ICONSET_DIR/icon_16x16@2x.png"   >/dev/null
  sips -z 32 32     "$SRC_ICON" --out "$ICONSET_DIR/icon_32x32.png"      >/dev/null
  sips -z 64 64     "$SRC_ICON" --out "$ICONSET_DIR/icon_32x32@2x.png"   >/dev/null
  sips -z 128 128   "$SRC_ICON" --out "$ICONSET_DIR/icon_128x128.png"    >/dev/null
  sips -z 256 256   "$SRC_ICON" --out "$ICONSET_DIR/icon_128x128@2x.png" >/dev/null
  sips -z 256 256   "$SRC_ICON" --out "$ICONSET_DIR/icon_256x256.png"    >/dev/null
  sips -z 512 512   "$SRC_ICON" --out "$ICONSET_DIR/icon_256x256@2x.png" >/dev/null
  cp -f "$SRC_ICON" "$ICONSET_DIR/icon_512x512.png"
  iconutil -c icns "$ICONSET_DIR" -o "$ICNS_OUT"
  cp -f "$ICNS_OUT" "$APP_DIR/Contents/Resources/AzPinyin.icns"
fi

swiftc \
  -O \
  -framework Carbon \
  -framework Cocoa \
  -framework InputMethodKit \
  -framework QuartzCore \
  "$ROOT_DIR/frontends/macos-imkit/Sources/AzPinyinController.swift" \
  "$ROOT_DIR/frontends/macos-imkit/Sources/CandidatePanel.swift" \
  -o "$APP_DIR/Contents/MacOS/AzPinyin"

echo "=== [5/7] 编译原生 WKWebView 设置中心 (AzPinyinSettings.app) ==="
mkdir -p "$SETTINGS_APP/Contents/MacOS" "$SETTINGS_APP/Contents/Resources"
cp -f "$ROOT_DIR/frontends/macos-imkit/SettingsInfo.plist" "$SETTINGS_APP/Contents/Info.plist"
if [[ -x /usr/libexec/PlistBuddy ]]; then
  /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$SETTINGS_APP/Contents/Info.plist" || true
  /usr/libexec/PlistBuddy -c "Set :CFBundleVersion $BUILD_NUM" "$SETTINGS_APP/Contents/Info.plist" || true
fi
cp -f "$ROOT_DIR/crates/azpinyin-settings/src/ui.html" "$SETTINGS_APP/Contents/Resources/ui.html"
if [[ -f "$ICNS_OUT" ]]; then
  cp -f "$ICNS_OUT" "$SETTINGS_APP/Contents/Resources/AzPinyinSettings.icns"
fi
swiftc \
  -O \
  -parse-as-library \
  -framework Cocoa \
  -framework WebKit \
  "$ROOT_DIR/frontends/macos-imkit/Sources/SettingsApp.swift" \
  -o "$SETTINGS_APP/Contents/MacOS/AzPinyinSettings"

echo "=== [6/7] 执行 Apple Silicon / macOS 本机 ad-hoc 代码签名 ==="
codesign --force --sign - "$SUPPORT_DIR/bin/azpinyin-daemon"
codesign --force --sign - "$SUPPORT_DIR/bin/azpinyin-settings"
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

LSREG="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
touch "$HOME/Library/Input Methods" "$APP_DIR" "$APP_DIR/Contents/Info.plist" >/dev/null 2>&1 || true
"$LSREG" -u "$APP_DIR" >/dev/null 2>&1 || true
"$LSREG" -f "$APP_DIR" >/dev/null 2>&1 || true
launchctl bootstrap "gui/$UID_NUM" "$PLIST_PATH" 2>/dev/null || launchctl load -w "$PLIST_PATH"
"$APP_DIR/Contents/MacOS/AzPinyin" --register --enable >/dev/null 2>&1 || true
pkill -x AzPinyin 2>/dev/null || true
killall TextInputMenuAgent TextInputSwitcher >/dev/null 2>&1 || true
sleep 0.3
/usr/bin/open -g "$APP_DIR" >/dev/null 2>&1 || true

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

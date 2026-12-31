#!/usr/bin/env bash
set -euo pipefail

# 一键打包 macOS 原生双击图形安装包：dist/azpinyin-<version>-macos-<arch>.pkg
# 依赖：仅需 macOS 自带 Xcode Command Line Tools（swiftc / codesign / pkgbuild / productbuild），零第三方依赖。
#
# 用法：
#   ./scripts/build-macos-pkg.sh                  # 默认精简离线包（含程序 + 词典，.gram 在设置中心下载）
#   ./scripts/build-macos-pkg.sh --release        # LTO + strip 优化编译
#   ./scripts/build-macos-pkg.sh --include-gram   # 附带 366 MB 万象 .gram 打全量离线包
#   ./scripts/build-macos-pkg.sh --sign-app "Developer ID Application: ..." --sign-pkg "Developer ID Installer: ..."

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
ARCH="$(uname -m)"
BASE_VERSION="$(grep -m1 '^version' "$ROOT_DIR/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/')"
BASE_VERSION="${BASE_VERSION:-0.1.0}"
BUILD_NUM="$(git -C "$ROOT_DIR" rev-list --count HEAD 2>/dev/null || echo 1)"
VERSION=""

CARGO_PROFILE_ARGS=()
TARGET_SUBDIR="debug"
INCLUDE_GRAM=0
SKIP_BUILD=0
SIGN_APP="-"
SIGN_PKG=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --release)
      CARGO_PROFILE_ARGS+=(--release)
      TARGET_SUBDIR="release"
      ;;
    --include-gram)
      INCLUDE_GRAM=1
      ;;
    --skip-build)
      SKIP_BUILD=1
      ;;
    --sign-app)
      SIGN_APP="$2"
      shift
      ;;
    --sign-pkg)
      SIGN_PKG="$2"
      shift
      ;;
    --version)
      VERSION="$2"
      shift
      ;;
    *)
      echo "未知参数: $1" >&2
      exit 1
      ;;
  esac
  shift
done

if [[ -z "$VERSION" ]]; then
  VERSION="${BASE_VERSION}.${BUILD_NUM}"
fi
GIT_COMMIT="$(git -C "$ROOT_DIR" rev-parse --short HEAD 2>/dev/null || echo dev)"
echo "打包版本号: $VERSION (Bundle build: $BUILD_NUM, commit: $GIT_COMMIT)"

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  echo "=== [1/5] 编译 Rust 引擎 ($TARGET_SUBDIR) ==="
  AZPINYIN_VERSION="$VERSION" AZPINYIN_GIT_COMMIT="$GIT_COMMIT" \
    cargo build --manifest-path "$ROOT_DIR/Cargo.toml" "${CARGO_PROFILE_ARGS[@]}" -p azpinyin-daemon -p azpinyin-settings
fi

BIN_DIR="$ROOT_DIR/target/$TARGET_SUBDIR"
if [[ ! -x "$BIN_DIR/azpinyin-daemon" || ! -x "$BIN_DIR/azpinyin-settings" ]]; then
  echo "错误：未找到编译产物 ($BIN_DIR)" >&2
  exit 1
fi

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

PKG_ROOT="$WORK_DIR/root"
PKG_SCRIPTS="$WORK_DIR/scripts"
PKG_RES="$WORK_DIR/resources"
APP_DIR="$PKG_ROOT/Library/Input Methods/AzPinyin.app"
SETTINGS_APP="$APP_DIR/Contents/Helpers/AzPinyinSettings.app"
SUPPORT_DIR="$PKG_ROOT/Library/Application Support/azpinyin"
LAUNCH_DIR="$PKG_ROOT/Library/LaunchAgents"

mkdir -p \
  "$APP_DIR/Contents/MacOS" \
  "$APP_DIR/Contents/Resources" \
  "$SETTINGS_APP/Contents/MacOS" \
  "$SETTINGS_APP/Contents/Resources" \
  "$SUPPORT_DIR/bin" \
  "$SUPPORT_DIR/data/raw" \
  "$LAUNCH_DIR" \
  "$PKG_SCRIPTS" \
  "$PKG_RES"

echo "=== [2/5] 组装 AzPinyin.app、AzPinyinSettings.app 与词典资源 ==="
cp -f "$BIN_DIR/azpinyin-daemon" "$SUPPORT_DIR/bin/azpinyin-daemon"
cp -f "$BIN_DIR/azpinyin-settings" "$SUPPORT_DIR/bin/azpinyin-settings"
chmod 755 "$SUPPORT_DIR/bin/azpinyin-daemon" "$SUPPORT_DIR/bin/azpinyin-settings"

if [[ -f "$ROOT_DIR/data/azpinyin.azdict" ]]; then
  cp -f "$ROOT_DIR/data/azpinyin.azdict" "$SUPPORT_DIR/data/azpinyin.azdict"
  echo "  已纳入词典: azpinyin.azdict"
fi

SUFFIX=""
if [[ "$INCLUDE_GRAM" -eq 1 ]]; then
  if [[ -f "$ROOT_DIR/data/raw/wanxiang-lts-zh-hans.gram" ]]; then
    cp -f "$ROOT_DIR/data/raw/wanxiang-lts-zh-hans.gram" "$SUPPORT_DIR/data/raw/wanxiang-lts-zh-hans.gram"
    SUFFIX="-full"
    echo "  已纳入全量模型: wanxiang-lts-zh-hans.gram"
  elif [[ -f "$ROOT_DIR/data/raw/zh-hans-t-essay-bgw.gram" ]]; then
    cp -f "$ROOT_DIR/data/raw/zh-hans-t-essay-bgw.gram" "$SUPPORT_DIR/data/raw/zh-hans-t-essay-bgw.gram"
    SUFFIX="-full"
    echo "  已纳入全量模型: zh-hans-t-essay-bgw.gram"
  fi
fi

# 内置系统级卸载脚本与协议声明
cp -f "$ROOT_DIR/scripts/uninstall-macos.sh" "$SUPPORT_DIR/uninstall.sh"
cp -f "$ROOT_DIR/LICENSE" "$SUPPORT_DIR/LICENSE"
cp -f "$ROOT_DIR/THIRD_PARTY_NOTICES.md" "$SUPPORT_DIR/THIRD_PARTY_NOTICES.md"
chmod 755 "$SUPPORT_DIR/uninstall.sh"

# 图标生成与中英文输入模式名称本地化（确保 macOS 系统设置「简体中文」下准确显示）
cp -f "$ROOT_DIR/frontends/macos-imkit/Info.plist" "$APP_DIR/Contents/Info.plist"
if [[ -x /usr/libexec/PlistBuddy ]]; then
  /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP_DIR/Contents/Info.plist" || true
  /usr/libexec/PlistBuddy -c "Set :CFBundleVersion $BUILD_NUM" "$APP_DIR/Contents/Info.plist" || true
fi
mkdir -p \
  "$APP_DIR/Contents/Resources/Base.lproj" \
  "$APP_DIR/Contents/Resources/zh-Hans.lproj" \
  "$APP_DIR/Contents/Resources/en.lproj"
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
if [[ -f "$ROOT_DIR/assets/icons/AzPinyinMenuIconTemplate.pdf" ]]; then
  cp -f "$ROOT_DIR/assets/icons/AzPinyinMenuIconTemplate.pdf" \
    "$APP_DIR/Contents/Resources/AzPinyinMenuIconTemplate.pdf"
else
  echo "错误：未找到矢量菜单栏模板图标 assets/icons/AzPinyinMenuIconTemplate.pdf" >&2
  exit 1
fi

ICNS_OUT="$WORK_DIR/AzPinyin.icns"
if [[ -f "$ROOT_DIR/assets/icons/macos_app_icon_512.png" ]] && command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
  ICONSET_DIR="$WORK_DIR/AzPinyin.iconset"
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
  cp -f "$ICNS_OUT" "$SETTINGS_APP/Contents/Resources/AzPinyinSettings.icns"
fi

echo "=== [3/5] 编译原生 Swift IMKit 与 WKWebView 设置中心 ==="
swiftc \
  -O \
  -framework Carbon \
  -framework Cocoa \
  -framework InputMethodKit \
  -framework QuartzCore \
  "$ROOT_DIR/frontends/macos-imkit/Sources/AzPinyinController.swift" \
  "$ROOT_DIR/frontends/macos-imkit/Sources/CandidatePanel.swift" \
  -o "$APP_DIR/Contents/MacOS/AzPinyin"

cp -f "$ROOT_DIR/frontends/macos-imkit/SettingsInfo.plist" "$SETTINGS_APP/Contents/Info.plist"
if [[ -x /usr/libexec/PlistBuddy ]]; then
  /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$SETTINGS_APP/Contents/Info.plist" || true
  /usr/libexec/PlistBuddy -c "Set :CFBundleVersion $BUILD_NUM" "$SETTINGS_APP/Contents/Info.plist" || true
fi
cp -f "$ROOT_DIR/crates/azpinyin-settings/src/ui.html" "$SETTINGS_APP/Contents/Resources/ui.html"
swiftc \
  -O \
  -parse-as-library \
  -framework Cocoa \
  -framework WebKit \
  "$ROOT_DIR/frontends/macos-imkit/Sources/SettingsApp.swift" \
  -o "$SETTINGS_APP/Contents/MacOS/AzPinyinSettings"

# 代码签名（默认 ad-hoc，可传 --sign-app 使用 Developer ID Application 证书签名；由内向外逐层签名）
if [[ "$SIGN_APP" == "-" ]]; then
  codesign --force --sign - "$SUPPORT_DIR/bin/azpinyin-daemon"
  codesign --force --sign - "$SUPPORT_DIR/bin/azpinyin-settings"
  codesign --force --sign - "$SETTINGS_APP"
  codesign --force --sign - "$APP_DIR"
else
  codesign --force --options runtime --timestamp --sign "$SIGN_APP" "$SUPPORT_DIR/bin/azpinyin-daemon"
  codesign --force --options runtime --timestamp --sign "$SIGN_APP" "$SUPPORT_DIR/bin/azpinyin-settings"
  codesign --force --options runtime --timestamp --sign "$SIGN_APP" "$SETTINGS_APP"
  codesign --force --options runtime --timestamp --sign "$SIGN_APP" "$APP_DIR"
fi

# 写入系统级 LaunchAgent（每个登录用户独立在 Aqua 桌面会话运行 + KeepAlive 崩溃自启）
cat > "$LAUNCH_DIR/dev.azpinyin.daemon.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>dev.azpinyin.daemon</string>
    <key>ProgramArguments</key>
    <array>
        <string>/Library/Application Support/azpinyin/bin/azpinyin-daemon</string>
    </array>
    <key>WorkingDirectory</key>
    <string>/Library/Application Support/azpinyin</string>
    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
EOF
chmod 644 "$LAUNCH_DIR/dev.azpinyin.daemon.plist"

echo "=== [4/5] 生成安装脚本与组件包 (pkgbuild) ==="
cat > "$PKG_SCRIPTS/preinstall" <<'EOF'
#!/usr/bin/env bash
set -e
CONSOLE_USER="$(echo "show State:/Users/ConsoleUser" | scutil 2>/dev/null | awk '/Name :/ && !/loginwindow/ {print $3; exit}')"
if [[ -z "$CONSOLE_USER" ]]; then
  CONSOLE_USER="$(stat -f%Su /dev/console 2>/dev/null || true)"
fi
if [[ -n "$CONSOLE_USER" && "$CONSOLE_USER" != "root" && "$CONSOLE_USER" != "loginwindow" ]]; then
  CONSOLE_UID="$(id -u "$CONSOLE_USER" 2>/dev/null || true)"
  if [[ -n "$CONSOLE_UID" ]]; then
    launchctl bootout "gui/$CONSOLE_UID/dev.azpinyin.daemon" 2>/dev/null || true
    # 清理早期用户级 LaunchAgent 与用户级 Input Methods 副本，避免双份 Bundle ID 冲突
    USER_HOME="$(dscl . -read "/Users/$CONSOLE_USER" NFSHomeDirectory 2>/dev/null | awk '{print $2}')"
    if [[ -n "$USER_HOME" ]]; then
      rm -f "$USER_HOME/Library/LaunchAgents/dev.azpinyin.daemon.plist"
      rm -rf "$USER_HOME/Library/Input Methods/AzPinyin.app"
    fi
  fi
fi
pkill -x azpinyin-daemon 2>/dev/null || true
pkill -x AzPinyinSettings 2>/dev/null || true
pkill -x AzPinyin 2>/dev/null || true
# 彻底清除旧版系统输入法包，避免覆盖安装残留旧图标/旧签名/失效资源导致 TextInputMenuAgent 读出空白
rm -rf "/Library/Input Methods/AzPinyin.app"
exit 0
EOF

cat > "$PKG_SCRIPTS/postinstall" <<'EOF'
#!/usr/bin/env bash
set -e
PLIST="/Library/LaunchAgents/dev.azpinyin.daemon.plist"
APP="/Library/Input Methods/AzPinyin.app"
SUPPORT="/Library/Application Support/azpinyin"

chown root:wheel "$PLIST"
chmod 644 "$PLIST"
chmod -R a+rX "$APP" "$SUPPORT"
xattr -rd com.apple.quarantine "$APP" "$SUPPORT" >/dev/null 2>&1 || true
touch "/Library/Input Methods" "$APP" "$APP/Contents/Info.plist" >/dev/null 2>&1 || true

# 刷新 LaunchServices 缓存（先注销旧记录再强制注册，防止沿用旧版 Info.plist / 图标缓存）
LSREG="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
"$LSREG" -u "$APP" >/dev/null 2>&1 || true
"$LSREG" -f "$APP" >/dev/null 2>&1 || true

# 立即在当前登录用户的 GUI 会话 + 用户身份下启动 LaunchAgent、注册/启用 TIS 输入源并重启菜单栏代理（免注销立即刷新图标与名称）
# 注意：launchctl asuser 仅切换 Mach 会话，不会切换 EUID，必须配合 sudo -u 才能写入当前用户的 HIToolbox 偏好！
CONSOLE_USER="$(echo "show State:/Users/ConsoleUser" | scutil 2>/dev/null | awk '/Name :/ && !/loginwindow/ {print $3; exit}')"
if [[ -z "$CONSOLE_USER" ]]; then
  CONSOLE_USER="$(stat -f%Su /dev/console 2>/dev/null || true)"
fi
if [[ -n "$CONSOLE_USER" && "$CONSOLE_USER" != "root" && "$CONSOLE_USER" != "loginwindow" ]]; then
  CONSOLE_UID="$(id -u "$CONSOLE_USER" 2>/dev/null || true)"
  if [[ -n "$CONSOLE_UID" ]]; then
    launchctl bootout "gui/$CONSOLE_UID/dev.azpinyin.daemon" 2>/dev/null || true
    launchctl bootstrap "gui/$CONSOLE_UID" "$PLIST" 2>/dev/null || true
    launchctl asuser "$CONSOLE_UID" sudo -H -u "$CONSOLE_USER" "$LSREG" -u "$APP" >/dev/null 2>&1 || true
    launchctl asuser "$CONSOLE_UID" sudo -H -u "$CONSOLE_USER" "$LSREG" -f "$APP" >/dev/null 2>&1 || true
    launchctl asuser "$CONSOLE_UID" sudo -H -u "$CONSOLE_USER" \
      "$APP/Contents/MacOS/AzPinyin" --register --enable >/tmp/azpinyin-postinstall.log 2>&1 || true
    chmod 644 /tmp/azpinyin-postinstall.log 2>/dev/null || true
    # 重启 TextInputMenuAgent / TextInputSwitcher，强制丢弃旧 CFBundle / InfoPlist.strings / 图标缓存
    pkill -x AzPinyin 2>/dev/null || true
    launchctl asuser "$CONSOLE_UID" sudo -H -u "$CONSOLE_USER" \
      killall TextInputMenuAgent TextInputSwitcher >/dev/null 2>&1 || true
    # 后台预热 AzPinyin.app（仅 -g，禁止 -j），避免首次切换出现 2-4 秒冷启动延迟
    sleep 0.3
    launchctl asuser "$CONSOLE_UID" sudo -H -u "$CONSOLE_USER" \
      /usr/bin/open -g "$APP" >/dev/null 2>&1 || true
  fi
fi
exit 0
EOF
chmod 755 "$PKG_SCRIPTS/preinstall" "$PKG_SCRIPTS/postinstall"

# 禁用 pkgbuild 默认的 BundleIsRelocatable 与 BundleIsVersionChecked：
# 确保 AzPinyin.app / AzPinyinSettings.app 每次安装都精准覆写到 /Library/Input Methods/，
# 不会被 Installer 重定向到磁盘其他副本或因版本比对跳过写入
COMPONENT_PLIST="$WORK_DIR/components.plist"
pkgbuild --analyze --root "$PKG_ROOT" "$COMPONENT_PLIST"
if [[ -x /usr/libexec/PlistBuddy ]]; then
  idx=0
  while /usr/libexec/PlistBuddy -c "Print :$idx:RootRelativeBundlePath" "$COMPONENT_PLIST" >/dev/null 2>&1; do
    /usr/libexec/PlistBuddy -c "Set :$idx:BundleIsRelocatable false" "$COMPONENT_PLIST"
    /usr/libexec/PlistBuddy -c "Set :$idx:BundleIsVersionChecked false" "$COMPONENT_PLIST" || true
    idx=$((idx + 1))
  done
fi

pkgbuild \
  --root "$PKG_ROOT" \
  --component-plist "$COMPONENT_PLIST" \
  --scripts "$PKG_SCRIPTS" \
  --identifier "dev.azpinyin.pkg" \
  --version "$VERSION" \
  --install-location "/" \
  "$WORK_DIR/azpinyin-component.pkg"

echo "=== [5/5] 封装带中文向导的原生 .pkg 安装包 (productbuild) ==="
cp -f "$ROOT_DIR/packaging/macos/welcome.html" "$PKG_RES/welcome.html"
cp -f "$ROOT_DIR/packaging/macos/conclusion.html" "$PKG_RES/conclusion.html"
cp -f "$ROOT_DIR/LICENSE" "$PKG_RES/LICENSE"
sed "s/__VERSION__/$VERSION/g" "$ROOT_DIR/packaging/macos/distribution.xml" > "$WORK_DIR/distribution.xml"

mkdir -p "$ROOT_DIR/dist"
OUT_PKG="$ROOT_DIR/dist/azpinyin-$VERSION-macos-$ARCH$SUFFIX.pkg"

PB_ARGS=(
  --distribution "$WORK_DIR/distribution.xml"
  --package-path "$WORK_DIR"
  --resources "$PKG_RES"
)
if [[ -n "$SIGN_PKG" ]]; then
  PB_ARGS+=(--sign "$SIGN_PKG")
fi

productbuild "${PB_ARGS[@]}" "$OUT_PKG"

echo ""
echo "打包完成！"
echo "  安装包路径 : $OUT_PKG"
ls -lh "$OUT_PKG"
shasum -a 256 "$OUT_PKG"

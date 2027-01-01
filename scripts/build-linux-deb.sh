#!/usr/bin/env bash
set -euo pipefail

# Build a native Debian / Ubuntu .deb package for azpinyin (Fcitx5 + daemon + cpui settings).
#
# Usage:
#   ./scripts/build-linux-deb.sh [--release] [--version 0.1.0] [--include-gram]

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
BUILD_PROFILE="release"
TARGET_SUBDIR="release"
VERSION=""
INCLUDE_GRAM=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dev)
      BUILD_PROFILE="dev"
      TARGET_SUBDIR="debug"
      ;;
    --release)
      BUILD_PROFILE="release"
      TARGET_SUBDIR="release"
      ;;
    --version)
      VERSION="${2#v}"
      shift
      ;;
    --include-gram)
      INCLUDE_GRAM=1
      ;;
    -h|--help)
      echo "Usage: $0 [--release|--dev] [--version <semver>] [--include-gram]"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
  shift
done

if [[ "$(uname -s)" != "Linux" ]]; then
  echo "Error: build-linux-deb.sh must run on Linux." >&2
  exit 1
fi

for tool in cargo cmake g++ dpkg-deb dpkg; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "Error: required tool '$tool' not found." >&2
    exit 1
  fi
done

if [[ -z "$VERSION" ]]; then
  VERSION="$(grep -m1 '^version' "$ROOT_DIR/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/')"
  VERSION="${VERSION:-0.1.0}"
fi

ARCH="$(dpkg --print-architecture)"
MULTIARCH="$(dpkg-architecture -qDEB_HOST_MULTIARCH 2>/dev/null || echo x86_64-linux-gnu)"

echo "=== [1/4] Building Rust binaries ($BUILD_PROFILE, v$VERSION) ==="
cd "$ROOT_DIR"
export AZPINYIN_VERSION="$VERSION"
if [[ "$BUILD_PROFILE" == "release" ]]; then
  cargo build --release -p azpinyin-daemon -p azpinyin-settings
else
  cargo build -p azpinyin-daemon -p azpinyin-settings
fi

BIN_DIR="$ROOT_DIR/target/$TARGET_SUBDIR"
if [[ ! -x "$BIN_DIR/azpinyin-daemon" || ! -x "$BIN_DIR/azpinyin-settings" ]]; then
  echo "Error: Rust build outputs missing in $BIN_DIR" >&2
  exit 1
fi

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

STAGE="$WORK_DIR/pkg"
FCITX_BUILD="$WORK_DIR/fcitx-build"

echo "=== [2/4] Building Linux Fcitx5 addon (CMake) ==="
cmake -S "$ROOT_DIR/frontends/linux-fcitx5" -B "$FCITX_BUILD" \
  -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_INSTALL_PREFIX=/usr \
  -DCMAKE_INSTALL_LIBDIR="lib/${MULTIARCH}"
cmake --build "$FCITX_BUILD" -j"$(nproc 2>/dev/null || echo 4)"
DESTDIR="$STAGE" cmake --install "$FCITX_BUILD"

echo "=== [3/4] Staging .deb filesystem tree ==="
mkdir -p \
  "$STAGE/DEBIAN" \
  "$STAGE/usr/bin" \
  "$STAGE/usr/share/azpinyin/data/raw" \
  "$STAGE/usr/share/applications" \
  "$STAGE/usr/lib/systemd/user" \
  "$STAGE/usr/share/doc/azpinyin"

install -m 755 "$BIN_DIR/azpinyin-daemon" "$STAGE/usr/bin/azpinyin-daemon"
install -m 755 "$BIN_DIR/azpinyin-settings" "$STAGE/usr/bin/azpinyin-settings"
install -m 644 "$ROOT_DIR/packaging/linux/azpinyin-settings.desktop" \
  "$STAGE/usr/share/applications/azpinyin-settings.desktop"
sed 's|^ExecStart=.*|ExecStart=/usr/bin/azpinyin-daemon|' \
  "$ROOT_DIR/packaging/linux/azpinyin-daemon.service" \
  > "$STAGE/usr/lib/systemd/user/azpinyin-daemon.service"
chmod 644 "$STAGE/usr/lib/systemd/user/azpinyin-daemon.service"

install -m 644 "$ROOT_DIR/LICENSE" "$STAGE/usr/share/doc/azpinyin/LICENSE"
install -m 644 "$ROOT_DIR/THIRD_PARTY_NOTICES.md" "$STAGE/usr/share/doc/azpinyin/THIRD_PARTY_NOTICES.md"

if [[ -f "$ROOT_DIR/data/azpinyin.azdict" ]]; then
  install -m 644 "$ROOT_DIR/data/azpinyin.azdict" "$STAGE/usr/share/azpinyin/data/azpinyin.azdict"
  echo "  Bundled dictionary: azpinyin.azdict"
fi

SUFFIX=""
if [[ "$INCLUDE_GRAM" -eq 1 ]]; then
  if [[ -f "$ROOT_DIR/data/raw/wanxiang-lts-zh-hans.gram" ]]; then
    install -m 644 "$ROOT_DIR/data/raw/wanxiang-lts-zh-hans.gram" \
      "$STAGE/usr/share/azpinyin/data/raw/wanxiang-lts-zh-hans.gram"
    SUFFIX="-full"
  elif [[ -f "$ROOT_DIR/data/raw/zh-hans-t-essay-bgw.gram" ]]; then
    install -m 644 "$ROOT_DIR/data/raw/zh-hans-t-essay-bgw.gram" \
      "$STAGE/usr/share/azpinyin/data/raw/zh-hans-t-essay-bgw.gram"
    SUFFIX="-full"
  fi
fi

# Detect exact installed libfcitx5core runtime package name (e.g. libfcitx5core7)
FCITX_CORE_PKG="$(dpkg-query -W -f='${Package}\n' 'libfcitx5core*' 2>/dev/null | grep -E '^libfcitx5core[0-9]+' | head -n1 || true)"
DEPENDS="fcitx5, libc6, libstdc++6"
if [[ -n "$FCITX_CORE_PKG" ]]; then
  DEPENDS="${DEPENDS}, ${FCITX_CORE_PKG}"
fi

INSTALLED_KB="$(du -sk "$STAGE" | awk '{print $1}')"

cat > "$STAGE/DEBIAN/control" <<EOF
Package: azpinyin
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_KB}
Depends: ${DEPENDS}
Recommends: curl
Maintainer: azpinyin contributors <azraelrabbit@gmail.com>
Homepage: https://github.com/azraelrabbit/azpinyin
Description: Lightweight offline Chinese Pinyin IME (Rust + Fcitx5)
 Offline Chinese Pinyin input method built in Rust with zero-copy mmap
 dictionary/Octagram LM loading, per-window CN/EN state memory, V-mode,
 OpenCC Simplified/Traditional conversion, native Fcitx5 frontend, and a
 browser-free pure-Rust CPU-rendered settings UI.
EOF

cat > "$STAGE/DEBIAN/postinst" <<'EOF'
#!/usr/bin/env bash
set -e
if command -v systemctl >/dev/null 2>&1; then
  systemctl --global enable azpinyin-daemon.service >/dev/null 2>&1 || true
fi
echo ""
echo "azpinyin 已安装完成！"
echo "  1. 重启或刷新 Fcitx5（fcitx5-remote -r），并在 fcitx5-configtool 中添加「azpinyin 中文拼音」。"
echo "  2. 如后台引擎尚未启动，可运行：systemctl --user start azpinyin-daemon.service"
echo "  3. 运行 azpinyin-settings 或在应用菜单打开「azpinyin 设置中心」即可配置主题与下载万象 .gram 模型。"
EOF
chmod 755 "$STAGE/DEBIAN/postinst"

cat > "$STAGE/DEBIAN/prerm" <<'EOF'
#!/usr/bin/env bash
set -e
if [[ "$1" == "remove" || "$1" == "purge" ]]; then
  if command -v systemctl >/dev/null 2>&1; then
    systemctl --global disable azpinyin-daemon.service >/dev/null 2>&1 || true
  fi
  pkill -x azpinyin-daemon >/dev/null 2>&1 || true
  pkill -x azpinyin-settings >/dev/null 2>&1 || true
fi
EOF
chmod 755 "$STAGE/DEBIAN/prerm"

echo "=== [4/4] Packing .deb archive ==="
mkdir -p "$ROOT_DIR/dist"
OUT_DEB="$ROOT_DIR/dist/azpinyin_${VERSION}_${ARCH}${SUFFIX}.deb"
dpkg-deb --root-owner-group --build "$STAGE" "$OUT_DEB"
echo "Built: $OUT_DEB ($(du -h "$OUT_DEB" | awk '{print $1}'))"

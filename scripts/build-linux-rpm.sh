#!/usr/bin/env bash
set -euo pipefail

# Build a native Fedora / RHEL .rpm package for azpinyin (Fcitx5 + daemon + cpui settings).
#
# Usage:
#   ./scripts/build-linux-rpm.sh [--release|--dev] [--version 0.1.0] [--include-gram]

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
  echo "Error: build-linux-rpm.sh must run on Linux." >&2
  exit 1
fi

for tool in cargo cmake g++ rpmbuild; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "Error: required tool '$tool' not found." >&2
    exit 1
  fi
done

if [[ -z "$VERSION" ]]; then
  VERSION="$(grep -m1 '^version' "$ROOT_DIR/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/')"
  VERSION="${VERSION:-0.1.0}"
fi
# RPM Version cannot contain '-'
RPM_VERSION="${VERSION//-/_}"

echo "=== [1/4] Building Rust binaries ($BUILD_PROFILE, v$VERSION) ==="
cd "$ROOT_DIR"
export AZPINYIN_VERSION="$VERSION"
if [[ "$BUILD_PROFILE" == "release" ]]; then
  cargo build --release -p azpinyin-daemon -p azpinyin-settings
else
  cargo build -p azpinyin-daemon -p azpinyin-settings
fi

BIN_DIR="$ROOT_DIR/target/$TARGET_SUBDIR"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

RPMTOP="$WORK_DIR/rpmbuild"
FCITX_BUILD="$WORK_DIR/fcitx-build"
mkdir -p "$RPMTOP"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}

echo "=== [2/4] Building Linux Fcitx5 addon (CMake) ==="
cmake -S "$ROOT_DIR/frontends/linux-fcitx5" -B "$FCITX_BUILD" \
  -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_INSTALL_PREFIX=/usr
cmake --build "$FCITX_BUILD" -j"$(nproc 2>/dev/null || echo 4)"

echo "=== [3/4] Staging RPM sources ==="
cp -f "$BIN_DIR/azpinyin-daemon" "$RPMTOP/SOURCES/"
cp -f "$BIN_DIR/azpinyin-settings" "$RPMTOP/SOURCES/"
cp -f "$FCITX_BUILD/azpinyin.so" "$RPMTOP/SOURCES/"
cp -f "$ROOT_DIR/frontends/linux-fcitx5/data/azpinyin-addon.conf" "$RPMTOP/SOURCES/"
cp -f "$ROOT_DIR/frontends/linux-fcitx5/data/azpinyin.conf" "$RPMTOP/SOURCES/"
cp -f "$ROOT_DIR/packaging/linux/azpinyin-settings.desktop" "$RPMTOP/SOURCES/"
sed 's|^ExecStart=.*|ExecStart=/usr/bin/azpinyin-daemon|' \
  "$ROOT_DIR/packaging/linux/azpinyin-daemon.service" \
  > "$RPMTOP/SOURCES/azpinyin-daemon.service"
cp -f "$ROOT_DIR/LICENSE" "$RPMTOP/SOURCES/"
cp -f "$ROOT_DIR/THIRD_PARTY_NOTICES.md" "$RPMTOP/SOURCES/"

if [[ -f "$ROOT_DIR/data/azpinyin.azdict" ]]; then
  cp -f "$ROOT_DIR/data/azpinyin.azdict" "$RPMTOP/SOURCES/"
fi
SUFFIX=""
if [[ "$INCLUDE_GRAM" -eq 1 && -f "$ROOT_DIR/data/raw/wanxiang-lts-zh-hans.gram" ]]; then
  cp -f "$ROOT_DIR/data/raw/wanxiang-lts-zh-hans.gram" "$RPMTOP/SOURCES/"
  SUFFIX="-full"
fi

cp -f "$ROOT_DIR/packaging/linux/azpinyin.spec" "$RPMTOP/SPECS/azpinyin.spec"

echo "=== [4/4] Running rpmbuild ==="
rpmbuild -bb \
  --define "_topdir $RPMTOP" \
  --define "az_version $RPM_VERSION" \
  "$RPMTOP/SPECS/azpinyin.spec"

mkdir -p "$ROOT_DIR/dist"
RPM_BUILT="$(find "$RPMTOP/RPMS" -name '*.rpm' | head -n1)"
ARCH="$(uname -m)"
OUT_RPM="$ROOT_DIR/dist/azpinyin-${VERSION}-1.${ARCH}${SUFFIX}.rpm"
cp -f "$RPM_BUILT" "$OUT_RPM"
echo "Built: $OUT_RPM ($(du -h "$OUT_RPM" | awk '{print $1}'))"

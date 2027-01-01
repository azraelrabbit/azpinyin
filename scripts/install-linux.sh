#!/usr/bin/env bash
set -euo pipefail

# azpinyin Linux 一键编译与安装脚本（Fcitx5 前端 + 后台引擎 + 纯 Rust cpui 设置中心）
# 默认执行用户级安装（无需 sudo，写入 ~/.local/ 与 ~/.config/）；
# 传 --system 可安装到 /usr/local（需要 root/sudo），传 --release 可启用 LTO + strip 优化。

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
BUILD_PROFILE="dev"
TARGET_SUBDIR="debug"
SYSTEM_INSTALL=0

for arg in "$@"; do
  case "$arg" in
    --release)
      BUILD_PROFILE="release"
      TARGET_SUBDIR="release"
      ;;
    --system)
      SYSTEM_INSTALL=1
      ;;
    -h|--help)
      echo "用法: $0 [--release] [--system]"
      echo "  --release  使用 Cargo release profile (opt-level=3, LTO, strip)"
      echo "  --system   系统级安装到 /usr/local（需 sudo，默认用户级安装到 ~/.local）"
      exit 0
      ;;
    *)
      echo "未知参数: $arg" >&2
      exit 1
      ;;
  esac
done

if [[ "$(uname -s)" != "Linux" ]]; then
  echo "错误：此脚本仅用于 Linux 平台。" >&2
  exit 1
fi

for tool in cargo cmake g++; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "错误：未找到必需构建工具 '$tool'。" >&2
    echo "Debian/Ubuntu: sudo apt install build-essential cmake libfcitx5core-dev pkg-config" >&2
    echo "Arch Linux:    sudo pacman -S base-devel cmake fcitx5" >&2
    echo "Fedora:        sudo dnf install gcc-c++ cmake fcitx5-devel" >&2
    exit 1
  fi
done

if [[ "$SYSTEM_INSTALL" -eq 1 ]]; then
  PREFIX="/usr/local"
  DATA_INSTALL_DIR="/usr/local/share/azpinyin/data"
  DESKTOP_DIR="/usr/local/share/applications"
  if [[ "$EUID" -ne 0 ]]; then
    echo "错误：--system 模式需要 root 权限，请使用 sudo 运行。" >&2
    exit 1
  fi
else
  PREFIX="${HOME}/.local"
  DATA_INSTALL_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/azpinyin/data"
  DESKTOP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
fi

BIN_INSTALL_DIR="$PREFIX/bin"
USER_DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/azpinyin"
USER_CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/azpinyin"
SYSTEMD_USER_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"

echo "=== [1/5] 编译 azpinyin-daemon 与纯 Rust cpui 设置中心 ($BUILD_PROFILE) ==="
cd "$ROOT_DIR"
if [[ "$BUILD_PROFILE" == "release" ]]; then
  cargo build --release -p azpinyin-daemon -p azpinyin-settings
else
  cargo build -p azpinyin-daemon -p azpinyin-settings
fi

BIN_DIR="$ROOT_DIR/target/$TARGET_SUBDIR"
if [[ ! -x "$BIN_DIR/azpinyin-daemon" || ! -x "$BIN_DIR/azpinyin-settings" ]]; then
  echo "错误：未找到 Rust 编译产物 ($BIN_DIR)" >&2
  exit 1
fi

echo "=== [2/5] 停止旧版后台进程并部署二进制与词典 ==="
if command -v systemctl >/dev/null 2>&1 && [[ "$SYSTEM_INSTALL" -eq 0 ]]; then
  systemctl --user stop azpinyin-daemon.service 2>/dev/null || true
fi
pkill -x azpinyin-daemon 2>/dev/null || true
pkill -x azpinyin-settings 2>/dev/null || true

mkdir -p "$BIN_INSTALL_DIR" "$DATA_INSTALL_DIR/raw" "$DESKTOP_DIR"
install -m 755 "$BIN_DIR/azpinyin-daemon" "$BIN_INSTALL_DIR/azpinyin-daemon"
install -m 755 "$BIN_DIR/azpinyin-settings" "$BIN_INSTALL_DIR/azpinyin-settings"

if [[ -f "$ROOT_DIR/data/azpinyin.azdict" ]]; then
  install -m 644 "$ROOT_DIR/data/azpinyin.azdict" "$DATA_INSTALL_DIR/azpinyin.azdict"
  echo "  已安装词典: $DATA_INSTALL_DIR/azpinyin.azdict"
else
  echo "  警告：未找到 data/azpinyin.azdict，将回退使用内置精简词库。"
fi

if [[ -f "$ROOT_DIR/data/raw/wanxiang-lts-zh-hans.gram" ]]; then
  install -m 644 "$ROOT_DIR/data/raw/wanxiang-lts-zh-hans.gram" "$DATA_INSTALL_DIR/raw/wanxiang-lts-zh-hans.gram"
  echo "  已安装语言模型: wanxiang-lts-zh-hans.gram (零拷贝 mmap)"
elif [[ -f "$ROOT_DIR/data/raw/zh-hans-t-essay-bgw.gram" ]]; then
  install -m 644 "$ROOT_DIR/data/raw/zh-hans-t-essay-bgw.gram" "$DATA_INSTALL_DIR/raw/zh-hans-t-essay-bgw.gram"
  echo "  已安装语言模型: zh-hans-t-essay-bgw.gram"
fi

echo "=== [3/5] 编译并安装 Fcitx5 前端插件 (frontends/linux-fcitx5) ==="
FCITX_BUILD_DIR="$(mktemp -d)"
trap 'rm -rf "$FCITX_BUILD_DIR"' EXIT

CMAKE_ARGS=(-S "$ROOT_DIR/frontends/linux-fcitx5" -B "$FCITX_BUILD_DIR" -DCMAKE_BUILD_TYPE=Release)
if [[ "$SYSTEM_INSTALL" -eq 1 ]]; then
  CMAKE_ARGS+=(-DCMAKE_INSTALL_PREFIX="$PREFIX")
else
  # 用户级安装到 ~/.local/lib/fcitx5 与 ~/.local/share/fcitx5（Fcitx5 原生扫描 XDG_DATA_HOME 与 FCITX_ADDON_DIRS）
  CMAKE_ARGS+=(
    -DCMAKE_INSTALL_PREFIX="$PREFIX"
    -DFCITX_INSTALL_ADDONDIR="$PREFIX/lib/fcitx5"
    -DFCITX_INSTALL_ADDONCONFIGDIR="${XDG_DATA_HOME:-$HOME/.local/share}/fcitx5/addon"
    -DFCITX_INSTALL_DATADIR="${XDG_DATA_HOME:-$HOME/.local/share}"
  )
fi

cmake "${CMAKE_ARGS[@]}"
cmake --build "$FCITX_BUILD_DIR" -j"$(nproc 2>/dev/null || echo 4)"
cmake --install "$FCITX_BUILD_DIR"

echo "=== [4/5] 安装桌面入口与 systemd --user 守护服务 ==="
sed "s|^Exec=azpinyin-settings|Exec=$BIN_INSTALL_DIR/azpinyin-settings|" \
  "$ROOT_DIR/packaging/linux/azpinyin-settings.desktop" \
  > "$DESKTOP_DIR/azpinyin-settings.desktop"

if [[ "$SYSTEM_INSTALL" -eq 0 ]]; then
  mkdir -p "$USER_CONFIG_DIR" "$USER_DATA_DIR" "$SYSTEMD_USER_DIR"
  sed "s|^ExecStart=.*|ExecStart=$BIN_INSTALL_DIR/azpinyin-daemon|" \
    "$ROOT_DIR/packaging/linux/azpinyin-daemon.service" \
    > "$SYSTEMD_USER_DIR/azpinyin-daemon.service"

  if command -v systemctl >/dev/null 2>&1 && systemctl --user status >/dev/null 2>&1; then
    systemctl --user daemon-reload
    systemctl --user enable --now azpinyin-daemon.service
    echo "  已启用并启动 systemd --user 服务: azpinyin-daemon.service"
  else
    nohup "$BIN_INSTALL_DIR/azpinyin-daemon" >/dev/null 2>&1 &
    echo "  未检测到 systemd --user，已直接后台拉起 azpinyin-daemon"
  fi
fi

echo "=== [5/5] 刷新 Fcitx5 插件列表 ==="
if [[ "$SYSTEM_INSTALL" -eq 0 ]]; then
  echo "  提示：用户级安装插件位于 $PREFIX/lib/fcitx5；"
  echo "  若 Fcitx5 未扫描 ~/.local/lib/fcitx5，可在 ~/.config/environment.d/azpinyin.conf 中添加："
  echo "    FCITX_ADDON_DIRS=$PREFIX/lib/fcitx5:/usr/lib/fcitx5:/usr/lib64/fcitx5:/usr/lib/x86_64-linux-gnu/fcitx5"
  echo "  或者直接运行: sudo ./scripts/install-linux.sh --system --release"
fi

if command -v fcitx5-remote >/dev/null 2>&1 && [[ "$SYSTEM_INSTALL" -eq 0 ]]; then
  fcitx5-remote -r 2>/dev/null || true
fi

echo ""
echo "安装完成！"
echo "  1. 打开 Fcitx5 配置工具（fcitx5-configtool），搜索并添加「azpinyin 中文拼音」。"
echo "  2. Linux 下默认使用「单按 Shift」在 azpinyin 内部切换中/英文（保留窗口级状态记忆），"
echo "     Ctrl+Space 继续交由 Fcitx5 管理系统输入法切换。"
echo "  3. 可在 Fcitx5 状态栏菜单点击「设置中心」，或直接运行 azpinyin-settings 打开设置界面。"

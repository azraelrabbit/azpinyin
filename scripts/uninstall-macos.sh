#!/usr/bin/env bash
set -euo pipefail

# 一键彻底卸载 macOS 版 azpinyin 中文拼音输入法（同时兼容用户级 install-macos.sh 与系统级 .pkg 安装）。
# 用法：
#   ./scripts/uninstall-macos.sh                 # 卸载用户级安装并保留个人配置与自学习词库
#   sudo "/Library/Application Support/azpinyin/uninstall.sh"          # 卸载 .pkg 系统级安装
#   sudo "/Library/Application Support/azpinyin/uninstall.sh" --purge  # 连同个人配置与自学习词库一并删除

PURGE=0
for arg in "$@"; do
  case "$arg" in
    --purge) PURGE=1 ;;
  esac
done

TARGET_USER="${SUDO_USER:-${USER:-}}"
if [[ -n "$TARGET_USER" && "$TARGET_USER" != "root" ]]; then
  TARGET_HOME="$(dscl . -read "/Users/$TARGET_USER" NFSHomeDirectory 2>/dev/null | awk '{print $2}')"
  TARGET_HOME="${TARGET_HOME:-$HOME}"
  TARGET_UID="$(id -u "$TARGET_USER" 2>/dev/null || id -u)"
else
  TARGET_HOME="$HOME"
  TARGET_UID="$(id -u)"
fi

USER_SUPPORT_DIR="$TARGET_HOME/Library/Application Support/azpinyin"
USER_APP_DIR="$TARGET_HOME/Library/Input Methods/AzPinyin.app"
USER_PLIST_PATH="$TARGET_HOME/Library/LaunchAgents/dev.azpinyin.daemon.plist"
LOG_FILE="$TARGET_HOME/Library/Logs/azpinyin-daemon.log"

SYS_SUPPORT_DIR="/Library/Application Support/azpinyin"
SYS_APP_DIR="/Library/Input Methods/AzPinyin.app"
SYS_PLIST_PATH="/Library/LaunchAgents/dev.azpinyin.daemon.plist"

echo "=== [1/4] 停止 LaunchAgent 与运行中的进程 ==="
launchctl bootout "gui/$TARGET_UID/dev.azpinyin.daemon" 2>/dev/null || true
launchctl bootout "gui/$TARGET_UID" "$USER_PLIST_PATH" 2>/dev/null || launchctl unload -w "$USER_PLIST_PATH" 2>/dev/null || true
launchctl bootout "gui/$TARGET_UID" "$SYS_PLIST_PATH" 2>/dev/null || true
rm -f "$USER_PLIST_PATH"
if [[ -f "$SYS_PLIST_PATH" ]]; then
  rm -f "$SYS_PLIST_PATH" 2>/dev/null || echo "  提示：移除系统级 LaunchAgent ($SYS_PLIST_PATH) 需使用 sudo。"
fi
pkill -x azpinyin-daemon 2>/dev/null || true
pkill -x AzPinyinSettings 2>/dev/null || true
pkill -x AzPinyin 2>/dev/null || true
sleep 0.2

echo "=== [2/4] 移除 IMKit 输入法包 ==="
rm -rf "$USER_APP_DIR"
if [[ -d "$SYS_APP_DIR" ]]; then
  rm -rf "$SYS_APP_DIR" 2>/dev/null || echo "  提示：移除系统级输入法 ($SYS_APP_DIR) 需使用 sudo。"
fi
if [[ -n "$TARGET_USER" && "$TARGET_USER" != "root" && "$(id -u)" -eq 0 ]]; then
  launchctl asuser "$TARGET_UID" sudo -H -u "$TARGET_USER" \
    killall TextInputMenuAgent TextInputSwitcher >/dev/null 2>&1 || true
else
  killall TextInputMenuAgent TextInputSwitcher >/dev/null 2>&1 || true
fi

echo "=== [3/4] 清理 Unix Socket、锁文件、日志与 pkg 记录 ==="
USER_SAFE="$(printf '%s' "${TARGET_USER:-default}" | tr -cd 'A-Za-z0-9_-')"
USER_SAFE="${USER_SAFE:-default}"
rm -f "/tmp/azpinyin-${USER_SAFE}.sock" "/tmp/azpinyin-${USER_SAFE}.lock" "$LOG_FILE"
pkgutil --forget dev.azpinyin.pkg >/dev/null 2>&1 || true

echo "=== [4/4] 清理安装目录 ==="
if [[ -d "$SYS_SUPPORT_DIR" ]]; then
  rm -rf "$SYS_SUPPORT_DIR" 2>/dev/null || echo "  提示：移除系统级数据目录 ($SYS_SUPPORT_DIR) 需使用 sudo。"
fi
if [[ "$PURGE" -eq 1 ]]; then
  rm -rf "$USER_SUPPORT_DIR"
  echo "  已彻底删除程序、词库与用户数据: $USER_SUPPORT_DIR"
else
  rm -rf "$USER_SUPPORT_DIR/bin" "$USER_SUPPORT_DIR/data"
  echo "  已移除程序与词库，保留用户配置与自学习词库: $USER_SUPPORT_DIR (附加 --purge 可全部删除)"
fi

echo ""
echo "azpinyin macOS 版已卸载完成！如系统菜单栏仍显示旧条目，请在「系统设置 -> 键盘 -> 输入法」中移除「azpinyin 中文拼音」。"

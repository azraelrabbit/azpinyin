#!/usr/bin/env bash
set -euo pipefail

# 一键彻底卸载 macOS 版 azpinyin 中文拼音输入法。
# 用法：
#   ./scripts/uninstall-macos.sh          # 卸载程序并保留 config.toml / user_dict.tsv
#   ./scripts/uninstall-macos.sh --purge  # 连同个人配置与自学习词库一并删除

PURGE=0
for arg in "$@"; do
  case "$arg" in
    --purge) PURGE=1 ;;
  esac
done

SUPPORT_DIR="$HOME/Library/Application Support/azpinyin"
APP_DIR="$HOME/Library/Input Methods/AzPinyin.app"
PLIST_PATH="$HOME/Library/LaunchAgents/dev.azpinyin.daemon.plist"
LOG_FILE="$HOME/Library/Logs/azpinyin-daemon.log"
UID_NUM="$(id -u)"

echo "=== [1/4] 停止 LaunchAgent 与运行中的进程 ==="
launchctl bootout "gui/$UID_NUM" "$PLIST_PATH" 2>/dev/null || launchctl unload -w "$PLIST_PATH" 2>/dev/null || true
rm -f "$PLIST_PATH"
pkill -x azpinyin-daemon 2>/dev/null || true
pkill -x AzPinyinSettings 2>/dev/null || true
pkill -x AzPinyin 2>/dev/null || true
sleep 0.2

echo "=== [2/4] 移除 IMKit 输入法包 ==="
rm -rf "$APP_DIR"

echo "=== [3/4] 清理 Unix Socket、锁文件与日志 ==="
USER_SAFE="$(printf '%s' "${USER:-default}" | tr -cd 'A-Za-z0-9_-')"
USER_SAFE="${USER_SAFE:-default}"
rm -f "/tmp/azpinyin-${USER_SAFE}.sock" "/tmp/azpinyin-${USER_SAFE}.lock" "$LOG_FILE"

echo "=== [4/4] 清理安装目录 ==="
if [[ "$PURGE" -eq 1 ]]; then
  rm -rf "$SUPPORT_DIR"
  echo "  已彻底删除程序、词库与用户数据: $SUPPORT_DIR"
else
  rm -rf "$SUPPORT_DIR/bin" "$SUPPORT_DIR/data"
  echo "  已移除程序与词库，保留用户配置与自学习词库: $SUPPORT_DIR (附加 --purge 可全部删除)"
fi

echo ""
echo "azpinyin macOS 版已卸载完成！如系统菜单栏仍显示旧条目，请在「系统设置 -> 键盘 -> 输入法」中移除「azpinyin 中文拼音」。"

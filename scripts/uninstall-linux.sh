#!/usr/bin/env bash
set -euo pipefail

# azpinyin Linux 一键卸载脚本
# 默认保留用户配置 (~/.config/azpinyin) 与自学习词库 (~/.local/share/azpinyin/user_dict.tsv)；
# 传 --purge 可彻底清除个人数据，传 --system 可卸载 /usr/local 系统级安装。

PURGE=0
SYSTEM_UNINSTALL=0

for arg in "$@"; do
  case "$arg" in
    --purge) PURGE=1 ;;
    --system) SYSTEM_UNINSTALL=1 ;;
    -h|--help)
      echo "用法: $0 [--system] [--purge]"
      exit 0
      ;;
    *)
      echo "未知参数: $arg" >&2
      exit 1
      ;;
  esac
done

USER_CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/azpinyin"
USER_DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/azpinyin"
SYSTEMD_SERVICE="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/azpinyin-daemon.service"

echo "=== [1/3] 停止 azpinyin 后台服务 ==="
if command -v systemctl >/dev/null 2>&1 && [[ "$SYSTEM_UNINSTALL" -eq 0 ]]; then
  systemctl --user disable --now azpinyin-daemon.service 2>/dev/null || true
fi
pkill -x azpinyin-daemon 2>/dev/null || true
pkill -x azpinyin-settings 2>/dev/null || true

echo "=== [2/3] 移除二进制、Fcitx5 插件与桌面入口 ==="
if [[ "$SYSTEM_UNINSTALL" -eq 1 ]]; then
  rm -f /usr/local/bin/azpinyin-daemon /usr/local/bin/azpinyin-settings
  rm -f /usr/local/share/applications/azpinyin-settings.desktop
  rm -rf /usr/local/share/azpinyin
  rm -f /usr/local/lib/fcitx5/azpinyin.so /usr/local/lib64/fcitx5/azpinyin.so
  rm -f /usr/local/share/fcitx5/addon/azpinyin.conf /usr/local/share/fcitx5/inputmethod/azpinyin.conf
else
  rm -f "$HOME/.local/bin/azpinyin-daemon" "$HOME/.local/bin/azpinyin-settings"
  rm -f "${XDG_DATA_HOME:-$HOME/.local/share}/applications/azpinyin-settings.desktop"
  rm -f "$SYSTEMD_SERVICE"
  rm -f "$HOME/.local/lib/fcitx5/azpinyin.so"
  rm -f "${XDG_DATA_HOME:-$HOME/.local/share}/fcitx5/addon/azpinyin.conf"
  rm -f "${XDG_DATA_HOME:-$HOME/.local/share}/fcitx5/inputmethod/azpinyin.conf"
  rm -rf "$USER_DATA_DIR/data"
  if command -v systemctl >/dev/null 2>&1; then
    systemctl --user daemon-reload 2>/dev/null || true
  fi
fi

echo "=== [3/3] 清理用户数据 ==="
if [[ "$PURGE" -eq 1 ]]; then
  rm -rf "$USER_CONFIG_DIR" "$USER_DATA_DIR"
  echo "  已彻底清除个人配置与自学习词库。"
else
  echo "  已保留个人配置 ($USER_CONFIG_DIR) 与自学习词库 ($USER_DATA_DIR)。"
  echo "  如需彻底清除请重新运行：$0 --purge"
fi

if command -v fcitx5-remote >/dev/null 2>&1 && [[ "$SYSTEM_UNINSTALL" -eq 0 ]]; then
  fcitx5-remote -r 2>/dev/null || true
fi

echo "卸载完成。"

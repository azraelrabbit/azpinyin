#!/usr/bin/env bash
set -euo pipefail

# 兼容入口：直接调用完整的一键安装脚本 scripts/install-macos.sh
ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
exec "$ROOT_DIR/scripts/install-macos.sh" "$@"

#!/usr/bin/env bash
set -euo pipefail

# azpinyin macOS 一键下载并安装最新 GitHub Release (.pkg)
# 原理：通过终端 curl 下载的安装包不带浏览器写入的 com.apple.quarantine 隔离属性，
#      可直接完成系统级安装，无需手动敲 xattr，也不受 Gatekeeper 弹窗拦截。
#
# 用法：
#   curl -fsSL https://raw.githubusercontent.com/azraelrabbit/azpinyin/master/scripts/install-macos-release.sh | bash
#   curl -fsSL https://raw.githubusercontent.com/azraelrabbit/azpinyin/master/scripts/install-macos-release.sh | bash -s -- --version v0.1.0
#   curl -fsSL https://raw.githubusercontent.com/azraelrabbit/azpinyin/master/scripts/install-macos-release.sh | bash -s -- --mirror https://ghfast.top/
#   ./scripts/install-macos-release.sh --gui                # 下载后直接拉起原生图形安装向导
#   ./scripts/install-macos-release.sh --pkg ~/Downloads/azpinyin-*.pkg

REPO="${AZPINYIN_REPO:-azraelrabbit/azpinyin}"
MIRROR="${AZPINYIN_MIRROR:-}"
VERSION=""
INCLUDE_FULL=0
GUI_MODE=0
LOCAL_PKG=""

usage() {
  cat <<'EOF'
azpinyin macOS 一键安装脚本

用法:
  install-macos-release.sh [选项]

选项:
  --version <ver>   安装指定 Release 版本（例如 v0.1.0 或 0.1.0；默认最新）
  --full            优先下载内置 366 MB 万象 .gram 的全量离线包
  --gui, --open     下载后拉起 macOS 原生图形安装向导（默认终端静默安装）
  --mirror <url>    GitHub 下载镜像前缀（如 https://ghfast.top/，也可用环境变量 AZPINYIN_MIRROR）
  --pkg <path>      安装本地已下载的 .pkg 文件（自动清除隔离属性）
  --repo <o/r>      指定 GitHub 仓库（默认 azraelrabbit/azpinyin）
  -h, --help        显示帮助
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --version)
      [[ $# -ge 2 ]] || { echo "错误：--version 需要版本号参数" >&2; exit 1; }
      VERSION="$2"
      shift
      ;;
    --full)
      INCLUDE_FULL=1
      ;;
    --gui|--open)
      GUI_MODE=1
      ;;
    --mirror)
      [[ $# -ge 2 ]] || { echo "错误：--mirror 需要镜像地址参数" >&2; exit 1; }
      MIRROR="$2"
      shift
      ;;
    --pkg)
      [[ $# -ge 2 ]] || { echo "错误：--pkg 需要本地文件路径参数" >&2; exit 1; }
      LOCAL_PKG="$2"
      shift
      ;;
    --repo)
      [[ $# -ge 2 ]] || { echo "错误：--repo 需要 owner/repo 参数" >&2; exit 1; }
      REPO="$2"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "未知参数: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
  shift
done

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "错误：此脚本仅适用于 macOS。" >&2
  exit 1
fi

run_install() {
  local pkg_path="$1"
  xattr -d com.apple.quarantine "$pkg_path" >/dev/null 2>&1 || true
  if [[ "$GUI_MODE" -eq 1 ]]; then
    echo "正在打开 macOS 图形安装向导: $pkg_path"
    /usr/bin/open "$pkg_path"
    echo "请按向导完成安装（已自动清除隔离属性，不会触发 Gatekeeper 拦截）。"
  else
    echo "正在安装到系统目录（如提示请输入本机开机密码）..."
    sudo /usr/sbin/installer -pkg "$pkg_path" -target /
    echo ""
    echo "azpinyin 安装完成！"
    echo "  1. 打开「系统设置 → 键盘 → 输入法 → 编辑 → +」，在「简体中文」下添加「azpinyin 中文拼音」（首次安装如未出现，注销重登一次即可）。"
    echo "  2. 默认单按 Shift 切换中英文，点击顶部菜单栏「拼」图标可打开设置中心下载万象 .gram 模型。"
    echo "  3. 如需卸载：sudo \"/Library/Application Support/azpinyin/uninstall.sh\""
  fi
}

if [[ -n "$LOCAL_PKG" ]]; then
  if [[ ! -f "$LOCAL_PKG" ]]; then
    echo "错误：找不到本地安装包: $LOCAL_PKG" >&2
    exit 1
  fi
  run_install "$LOCAL_PKG"
  exit 0
fi

ARCH="$(uname -m)"
TOKEN="${GITHUB_TOKEN:-${GH_TOKEN:-}}"
CURL_AUTH_ARGS=()
if [[ -n "$TOKEN" ]]; then
  CURL_AUTH_ARGS+=(-H "Authorization: Bearer $TOKEN")
fi

if [[ -n "$VERSION" ]]; then
  if [[ "$VERSION" == "latest" || "$VERSION" == macos-v* || "$VERSION" == v* ]]; then
    TAG="$VERSION"
  else
    TAG="v${VERSION}"
  fi
  API_PATH="repos/${REPO}/releases/tags/${TAG}"
else
  TAG=""
  API_PATH="repos/${REPO}/releases/latest"
fi
API_URL="https://api.github.com/${API_PATH}"

echo "正在查询 ${REPO} 的 macOS (${ARCH}) 发布版本..."
USED_GH_CLI=0
RELEASE_JSON=""

if RELEASE_JSON="$(curl -fsSL -H "Accept: application/vnd.github+json" ${CURL_AUTH_ARGS[@]+"${CURL_AUTH_ARGS[@]}"} "$API_URL" 2>/dev/null)"; then
  :
elif command -v gh >/dev/null 2>&1 && gh auth status >/dev/null 2>&1; then
  USED_GH_CLI=1
  RELEASE_JSON="$(gh api "$API_PATH")"
else
  echo "错误：无法从 GitHub 获取 Release 信息（${API_URL}）。" >&2
  echo "  - 若为网络问题，请重试或配置代理；" >&2
  echo "  - 若仓库为私有仓库，请先设置 GITHUB_TOKEN 或运行 gh auth login。" >&2
  exit 1
fi

RESOLVED_TAG="$(printf '%s' "$RELEASE_JSON" | grep -oE '"tag_name"[[:space:]]*:[[:space:]]*"[^"]+"' | head -n1 | sed -E 's/.*"([^"]+)"$/\1/' || true)"
ALL_URLS="$(printf '%s' "$RELEASE_JSON" | grep -oE '"browser_download_url"[[:space:]]*:[[:space:]]*"[^"]+"' | sed -E 's/.*"([^"]+)"$/\1/' || true)"

PKG_URL=""
if [[ "$INCLUDE_FULL" -eq 1 ]]; then
  PKG_URL="$(printf '%s\n' "$ALL_URLS" | grep -E "azpinyin-.*-macos-${ARCH}-full\.pkg$" | head -n1 || true)"
  if [[ -z "$PKG_URL" ]]; then
    echo "提示：该版本未提供全量 -full.pkg，自动回退下载标准精简包（可在设置中心一键下载 .gram）。"
  fi
fi
if [[ -z "$PKG_URL" ]]; then
  PKG_URL="$(printf '%s\n' "$ALL_URLS" | grep -E "azpinyin-.*-macos-${ARCH}\.pkg$" | head -n1 || true)"
fi

if [[ -z "$PKG_URL" ]]; then
  echo "错误：在 ${RESOLVED_TAG:-最新 Release} 中未找到适用于 macOS ${ARCH} 的 .pkg 安装包。" >&2
  if [[ "$ARCH" == "x86_64" ]]; then
    echo "提示：官方预编译包目前针对 Apple Silicon (arm64)，Intel Mac 可克隆仓库运行 ./scripts/build-macos-pkg.sh --release 本地构建。" >&2
  fi
  exit 1
fi

SUMS_URL="$(printf '%s\n' "$ALL_URLS" | grep -E '/SHA256SUMS(-macos)?\.txt$' | head -n1 || true)"
SUMS_NAME="${SUMS_URL##*/}"
PKG_NAME="${PKG_URL##*/}"

WORK_DIR="$(mktemp -d)"
cleanup() {
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

if [[ "$GUI_MODE" -eq 1 ]]; then
  mkdir -p "$HOME/Downloads"
  PKG_DEST="$HOME/Downloads/$PKG_NAME"
else
  PKG_DEST="$WORK_DIR/$PKG_NAME"
fi

apply_mirror() {
  local raw_url="$1"
  if [[ -n "$MIRROR" ]]; then
    local prefix="${MIRROR%/}"
    printf '%s/%s' "$prefix" "$raw_url"
  else
    printf '%s' "$raw_url"
  fi
}

echo "正在下载 ${PKG_NAME} (${RESOLVED_TAG})..."
if [[ "$USED_GH_CLI" -eq 1 ]]; then
  gh release download "$RESOLVED_TAG" --repo "$REPO" --pattern "$PKG_NAME" --dir "$WORK_DIR" --clobber
  if [[ "$PKG_DEST" != "$WORK_DIR/$PKG_NAME" ]]; then
    mv -f "$WORK_DIR/$PKG_NAME" "$PKG_DEST"
  fi
  if [[ -n "$SUMS_URL" ]]; then
    gh release download "$RESOLVED_TAG" --repo "$REPO" --pattern "$SUMS_NAME" --dir "$WORK_DIR" --clobber >/dev/null 2>&1 || true
    if [[ "$SUMS_NAME" != "SHA256SUMS.txt" && -f "$WORK_DIR/$SUMS_NAME" ]]; then
      mv -f "$WORK_DIR/$SUMS_NAME" "$WORK_DIR/SHA256SUMS.txt"
    fi
  fi
else
  DL_URL="$(apply_mirror "$PKG_URL")"
  curl -fL --progress-bar --retry 3 ${CURL_AUTH_ARGS[@]+"${CURL_AUTH_ARGS[@]}"} -o "$PKG_DEST" "$DL_URL"
  if [[ -n "$SUMS_URL" ]]; then
    SUMS_DL_URL="$(apply_mirror "$SUMS_URL")"
    curl -fsSL --retry 2 ${CURL_AUTH_ARGS[@]+"${CURL_AUTH_ARGS[@]}"} -o "$WORK_DIR/SHA256SUMS.txt" "$SUMS_DL_URL" 2>/dev/null || true
  fi
fi

if [[ -f "$WORK_DIR/SHA256SUMS.txt" ]]; then
  EXPECTED_SHA="$(awk -v name="$PKG_NAME" '$2 == name || $2 == "*"name {print $1; exit}' "$WORK_DIR/SHA256SUMS.txt")"
  if [[ -n "$EXPECTED_SHA" ]]; then
    ACTUAL_SHA="$(shasum -a 256 "$PKG_DEST" | awk '{print $1}')"
    if [[ "$EXPECTED_SHA" != "$ACTUAL_SHA" ]]; then
      echo "错误：SHA256 校验失败！" >&2
      echo "  期望: $EXPECTED_SHA" >&2
      echo "  实际: $ACTUAL_SHA" >&2
      exit 1
    fi
    echo "SHA256 校验通过: ${ACTUAL_SHA:0:16}..."
  fi
fi

run_install "$PKG_DEST"

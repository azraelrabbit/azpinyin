#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_DIR="$HOME/Library/Input Methods/AzPinyin.app"

echo "[1/3] Building azpinyin-daemon (Rust)..."
cargo build --manifest-path "$ROOT_DIR/Cargo.toml" -p azpinyin-daemon

echo "[2/3] Compiling native Swift IMKit frontend..."
mkdir -p "$APP_DIR/Contents/MacOS"
cp "$ROOT_DIR/frontends/macos-imkit/Info.plist" "$APP_DIR/Contents/Info.plist"
swiftc \
  -O \
  -framework Cocoa \
  -framework InputMethodKit \
  "$ROOT_DIR/frontends/macos-imkit/Sources/AzPinyinController.swift" \
  "$ROOT_DIR/frontends/macos-imkit/Sources/CandidatePanel.swift" \
  -o "$APP_DIR/Contents/MacOS/AzPinyin"

echo "[3/3] Installed $APP_DIR"
echo "Start daemon: $ROOT_DIR/target/debug/azpinyin-daemon"
echo "Then add 'azpinyin 中文拼音' in System Settings -> Keyboard -> Input Sources (log out/in once if first install)."

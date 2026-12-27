#!/bin/bash
# Builds Red and puts it in ~/Applications.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH" CARGO_TARGET_DIR="$HOME/Library/Caches/red-build"
cargo build --release
app="$HOME/Applications/Red.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp Info.plist "$app/Contents/"
cp icon/Red.icns "$app/Contents/Resources/"
# Copy then rename, so a running Red is never overwritten in place.
cp "$CARGO_TARGET_DIR/release/red" "$app/Contents/MacOS/red.new"
mv "$app/Contents/MacOS/red.new" "$app/Contents/MacOS/red"
codesign --force --sign - "$app"
echo "Installed $app"

#!/bin/sh
# Builds every release file into dist/. With --publish [notes], also creates the
# GitHub release that installed copies update from.
set -e
cd "$(dirname "$0")"
for d in rustup llvm lld; do PATH="/opt/homebrew/opt/$d/bin:$PATH"; done
export PATH="$HOME/.cargo/bin:$PATH"
TARGET="${CARGO_TARGET_DIR:-target}"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
REPO=$(sed -n 's|^repository = "https://github.com/\(.*\)"|\1|p' Cargo.toml)

# The files are public: keep this computer's user name out of them.
REMAP="--remap-path-prefix=$HOME=/build"

[ "$(uname -m)" = arm64 ] && ARCH=arm64 || ARCH=x64
ZIP="dist/anysupply-tool-macos-$ARCH.zip"
RUSTFLAGS="$REMAP" ./build-macos.sh
rm -f "$ZIP"
ditto -c -k --keepParent "dist/ANYSUPPLY Tool.app" "$ZIP"

for t in x86_64:x64 aarch64:arm64; do
  RUSTFLAGS="-C target-feature=+crt-static $REMAP" cargo xwin build --release --locked \
    --target "${t%%:*}-pc-windows-msvc" --target-dir "$TARGET"
  cp "$TARGET/${t%%:*}-pc-windows-msvc/release/anysupply-tool.exe" "dist/anysupply-tool-${t##*:}.exe"
done
if grep -qaF "$HOME" "dist/ANYSUPPLY Tool.app/Contents/MacOS/anysupply-tool" dist/*.exe; then
  echo "The release files contain $HOME" >&2
  exit 1
fi
echo "Built version $VERSION"

if [ "$1" = --publish ]; then
  gh release create "v$VERSION" --repo "$REPO" --title "v$VERSION" --notes "${2:-}" \
    "$ZIP" dist/anysupply-tool-x64.exe dist/anysupply-tool-arm64.exe
fi

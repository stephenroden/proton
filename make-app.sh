#!/bin/bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
cd "$SCRIPT_DIR"

APP="Acorn Proton.app"
ICON_SRC="src/assets/images/proton.png"
ICONSET="Proton.iconset"
ARM64_TARGET="aarch64-apple-darwin"
X86_64_TARGET="x86_64-apple-darwin"
UNIVERSAL_BINARY="target/universal-apple-darwin/Proton"
SIGN_IDENTITY="${SIGN_IDENTITY:-}"
SIGN_APP="${SIGN_APP:-0}"

if ! command -v cargo >/dev/null 2>&1; then
    echo "cargo not found in PATH. Install Rust from https://rustup.rs and reopen your shell."
    exit 1
fi

has_rust_target() {
    local target="$1"
    command -v rustup >/dev/null 2>&1 && rustup target list --installed | grep -Fxq "$target"
}

ensure_rust_target() {
    local target="$1"
    if has_rust_target "$target"; then
        return 0
    fi

    if ! command -v rustup >/dev/null 2>&1; then
        return 1
    fi

    echo "Installing missing Rust target: $target"
    rustup target add "$target"
}

build_for_target() {
    local target="$1"
    echo "Building release binary for $target..."
    cargo build --release --target "$target"
}

sign_app_bundle() {
    if [ "$SIGN_APP" != "1" ]; then
        return 0
    fi

    if [ -z "$SIGN_IDENTITY" ]; then
        cat <<'EOF'
SIGN_APP=1 was requested, but SIGN_IDENTITY is not set.

Example:
  SIGN_APP=1 \
  SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" \
  ./make-app.sh
EOF
        exit 1
    fi

    echo "Signing $APP with: $SIGN_IDENTITY"
    codesign --force --deep --timestamp --options runtime \
        --sign "$SIGN_IDENTITY" \
        "$APP"
}

HOST_ARCH="$(uname -m)"
BINARY=""

UNIVERSAL_READY=0
if ensure_rust_target "$ARM64_TARGET" && ensure_rust_target "$X86_64_TARGET"; then
    UNIVERSAL_READY=1
fi

if [ "$UNIVERSAL_READY" -eq 1 ]; then
    build_for_target "$ARM64_TARGET"
    build_for_target "$X86_64_TARGET"

    echo "Creating universal binary..."
    mkdir -p "$(dirname "$UNIVERSAL_BINARY")"
    lipo -create \
        "target/$ARM64_TARGET/release/Proton" \
        "target/$X86_64_TARGET/release/Proton" \
        -output "$UNIVERSAL_BINARY"
    BINARY="$UNIVERSAL_BINARY"
elif ensure_rust_target "$X86_64_TARGET"; then
    build_for_target "$X86_64_TARGET"
    BINARY="target/$X86_64_TARGET/release/Proton"
elif [ "$HOST_ARCH" = "x86_64" ]; then
    echo "Building release binary for host architecture ($HOST_ARCH)..."
    cargo build --release
    BINARY="target/release/Proton"
else
    cat <<'EOF'
Unable to build Acorn Proton.app for x86_64 or universal macOS from this machine.

Install `rustup`, then rerun ./make-app.sh.
EOF
    exit 1
fi

echo "Assembling $APP..."
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
mkdir -p "$APP/Contents/Resources"

cp "$BINARY" "$APP/Contents/MacOS/Proton"
cp "packaging/Info.plist" "$APP/Contents/Info.plist"

echo "Converting icon..."
rm -rf "$ICONSET"
mkdir -p "$ICONSET"

for size in 16 32 128 256 512; do
    double=$((size * 2))
    sips -z $size $size "$ICON_SRC" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
    sips -z $double $double "$ICON_SRC" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done

iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/Proton.icns"
rm -rf "$ICONSET"
/usr/bin/touch "$APP"
sign_app_bundle

echo "Done — $APP is ready."
echo "Run with: open $APP"
echo "Or drag to /Applications."

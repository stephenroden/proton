#!/bin/bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
cd "$SCRIPT_DIR"

APP_NAME="Acorn Proton"
APP_BUNDLE="$APP_NAME.app"
DIST_DIR="dist"
STAGING_DIR="$DIST_DIR/dmg-staging"
VOLUME_NAME="$APP_NAME"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
SIGN_DMG="${SIGN_DMG:-0}"
NOTARIZE_DMG="${NOTARIZE_DMG:-0}"
NOTARY_PROFILE="${NOTARY_PROFILE:-}"

if [ -z "$VERSION" ]; then
    echo "Unable to determine version from Cargo.toml."
    exit 1
fi

if ! command -v hdiutil >/dev/null 2>&1; then
    echo "hdiutil not found. This script must be run on macOS."
    exit 1
fi

sign_dmg_if_requested() {
    local dmg_path="$1"
    if [ "$SIGN_DMG" != "1" ]; then
        return 0
    fi

    if [ -z "${SIGN_IDENTITY:-}" ]; then
        cat <<'EOF'
SIGN_DMG=1 was requested, but SIGN_IDENTITY is not set.

Example:
  SIGN_APP=1 SIGN_DMG=1 \
  SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" \
  ./make-dmg.sh
EOF
        exit 1
    fi

    echo "Signing DMG with: $SIGN_IDENTITY"
    codesign --force --timestamp --sign "$SIGN_IDENTITY" "$dmg_path"
}

notarize_dmg_if_requested() {
    local dmg_path="$1"
    if [ "$NOTARIZE_DMG" != "1" ]; then
        return 0
    fi

    if [ -z "$NOTARY_PROFILE" ]; then
        cat <<'EOF'
NOTARIZE_DMG=1 was requested, but NOTARY_PROFILE is not set.

Example:
  SIGN_APP=1 SIGN_DMG=1 NOTARIZE_DMG=1 \
  SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" \
  NOTARY_PROFILE="YOUR_NOTARY_PROFILE" \
  ./make-dmg.sh
EOF
        exit 1
    fi

    echo "Submitting DMG for notarization with profile: $NOTARY_PROFILE"
    xcrun notarytool submit "$dmg_path" --keychain-profile "$NOTARY_PROFILE" --wait
    echo "Stapling notarization ticket..."
    xcrun stapler staple "$dmg_path"
}

./make-app.sh

DMG_NAME="Acorn-Proton-${VERSION}-macOS.dmg"
DMG_PATH="$DIST_DIR/$DMG_NAME"

echo "Preparing DMG staging area..."
rm -rf "$STAGING_DIR"
mkdir -p "$STAGING_DIR"
cp -R "$APP_BUNDLE" "$STAGING_DIR/$APP_BUNDLE"
ln -s /Applications "$STAGING_DIR/Applications"

echo "Creating $DMG_NAME..."
mkdir -p "$DIST_DIR"
rm -f "$DMG_PATH"
hdiutil create \
    -volname "$VOLUME_NAME" \
    -srcfolder "$STAGING_DIR" \
    -ov \
    -format UDZO \
    "$DMG_PATH" >/dev/null

rm -rf "$STAGING_DIR"
sign_dmg_if_requested "$DMG_PATH"
notarize_dmg_if_requested "$DMG_PATH"

echo "Done — $DMG_PATH is ready."

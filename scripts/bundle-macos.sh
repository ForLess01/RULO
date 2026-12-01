#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PROFILE="${1:-release}"

echo "Building ReT (${PROFILE})..."
if [[ "${PROFILE}" == "release" ]]; then
    cargo build --manifest-path "${ROOT_DIR}/Cargo.toml" --release -p ret-app
    BIN_PATH="${ROOT_DIR}/target/release/ret"
else
    cargo build --manifest-path "${ROOT_DIR}/Cargo.toml" -p ret-app
    BIN_PATH="${ROOT_DIR}/target/debug/ret"
fi

APP_DIR="${ROOT_DIR}/dist/ReT.app"
rm -rf "${APP_DIR}"
mkdir -p "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Resources/Sounds" "${APP_DIR}/Contents/Resources/Fonts"

cp "${BIN_PATH}" "${APP_DIR}/Contents/MacOS/ret"
cp "${ROOT_DIR}/assets/Info.plist" "${APP_DIR}/Contents/Info.plist"

if [[ -f "${ROOT_DIR}/assets/AppIcon.icns" ]]; then
    cp "${ROOT_DIR}/assets/AppIcon.icns" "${APP_DIR}/Contents/Resources/AppIcon.icns"
fi

if [[ -f "${ROOT_DIR}/assets/Assets.car" ]]; then
    cp "${ROOT_DIR}/assets/Assets.car" "${APP_DIR}/Contents/Resources/Assets.car"
fi

if compgen -G "${ROOT_DIR}/assets/sounds/*.aiff" > /dev/null; then
    cp "${ROOT_DIR}/assets/sounds/"*.aiff "${APP_DIR}/Contents/Resources/Sounds/"
fi

if compgen -G "${ROOT_DIR}/assets/fonts/*.ttf" > /dev/null; then
    cp "${ROOT_DIR}/assets/fonts/"*.ttf "${APP_DIR}/Contents/Resources/Fonts/"
fi

# Ad-hoc sign so macOS grants UNUserNotificationCenter permissions cleanly
codesign --force --deep --sign - --identifier dev.rendo.ret "${APP_DIR}"

echo "Bundled & signed: ${APP_DIR}"
echo "Launch with: open \"${APP_DIR}\""

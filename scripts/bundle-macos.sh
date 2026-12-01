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
mkdir -p "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Resources/Sounds" "${APP_DIR}/Contents/Resources/Fonts" "${APP_DIR}/Contents/Resources/AgentIcons"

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

# Rasterize high-res 256x256 dark-badge PNG avatars for native macOS Communication Notifications
if command -v rsvg-convert >/dev/null 2>&1; then
    ICON_SRC="${ROOT_DIR}/crates/ret-app/assets/icons"
    ICON_DST="${APP_DIR}/Contents/Resources/AgentIcons"
    for pair in "claude:claude" "codex:codex" "agy:antigravity" "opencode:opencode" "gemini:gemini" "shell:shell"; do
        agent_id="${pair%%:*}"
        svg_name="${pair##*:}"
        svg_file="${ICON_SRC}/${svg_name}.svg"
        if [[ -f "${svg_file}" ]]; then
            b64="$(base64 < "${svg_file}" | tr -d '\n')"
            rsvg-convert -w 256 -h 256 -f png -o "${ICON_DST}/${agent_id}.png" <<EOF
<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 256 256">
  <rect width="256" height="256" fill="#14141D"/>
  <image x="48" y="48" width="160" height="160" href="data:image/svg+xml;base64,${b64}" preserveAspectRatio="xMidYMid meet"/>
</svg>
EOF
        fi
    done
fi

# Ad-hoc sign so macOS grants UNUserNotificationCenter permissions cleanly
codesign --force --deep --sign - --identifier dev.rendo.ret "${APP_DIR}"

echo "Bundled & signed: ${APP_DIR}"
echo "Launch with: open \"${APP_DIR}\""

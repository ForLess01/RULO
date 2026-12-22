#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PROFILE="${1:-release}"

echo "Building RULO (${PROFILE})..."
if [[ "${PROFILE}" == "release" ]]; then
    cargo build --manifest-path "${ROOT_DIR}/Cargo.toml" --release -p rulo-app
    BIN_PATH="${ROOT_DIR}/target/release/rulo"
else
    cargo build --manifest-path "${ROOT_DIR}/Cargo.toml" -p rulo-app
    BIN_PATH="${ROOT_DIR}/target/debug/rulo"
fi

APP_DIR="${ROOT_DIR}/dist/RULO.app"
rm -rf "${APP_DIR}"
mkdir -p "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Resources/Sounds" "${APP_DIR}/Contents/Resources/Fonts" "${APP_DIR}/Contents/Resources/AgentIcons"

cp "${BIN_PATH}" "${APP_DIR}/Contents/MacOS/rulo"
cp "${ROOT_DIR}/assets/Info.plist" "${APP_DIR}/Contents/Info.plist"

# Cargo.toml holds the version of the app; Info.plist only carries a placeholder.
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "${ROOT_DIR}/Cargo.toml" | head -n 1)"
for key in CFBundleShortVersionString CFBundleVersion; do
    /usr/libexec/PlistBuddy -c "Set :${key} ${VERSION}" "${APP_DIR}/Contents/Info.plist"
done

if [[ -f "${ROOT_DIR}/assets/AppIcon.icns" ]]; then
    cp "${ROOT_DIR}/assets/AppIcon.icns" "${APP_DIR}/Contents/Resources/AppIcon.icns"
fi

if compgen -G "${ROOT_DIR}/assets/sounds/*.aiff" > /dev/null; then
    cp "${ROOT_DIR}/assets/sounds/"*.aiff "${APP_DIR}/Contents/Resources/Sounds/"
fi

if compgen -G "${ROOT_DIR}/assets/fonts/*.ttf" > /dev/null; then
    cp "${ROOT_DIR}/assets/fonts/"*.ttf "${APP_DIR}/Contents/Resources/Fonts/"
fi

# Rasterize high-res 256x256 dark-card PNG badges for native macOS notification thumbnails
if command -v rsvg-convert >/dev/null 2>&1; then
    ICON_SRC="${ROOT_DIR}/crates/rulo-app/assets/icons"
    ICON_DST="${APP_DIR}/Contents/Resources/AgentIcons"
    for spec in \
        "claude:claude:#D97757" \
        "codex:codex:#E4E4E7" \
        "agy:antigravity:#60A5FA" \
        "opencode:opencode:#34D399" \
        "gemini:gemini:#A78BFA" \
        "shell:shell:#9CA3AF"
    do
        IFS=':' read -r agent_id svg_name accent <<< "${spec}"
        svg_file="${ICON_SRC}/${svg_name}.svg"
        if [[ -f "${svg_file}" ]]; then
            b64="$(base64 < "${svg_file}" | tr -d '\n')"
            rsvg-convert -w 256 -h 256 -f png -o "${ICON_DST}/${agent_id}.png" <<EOF
<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 256 256">
  <defs>
    <radialGradient id="glow" cx="50%" cy="35%" r="65%">
      <stop offset="0%" stop-color="${accent}" stop-opacity="0.24"/>
      <stop offset="100%" stop-color="#13141D" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="256" height="256" fill="#13141D"/>
  <rect width="256" height="256" fill="url(#glow)"/>
  <rect x="6" y="6" width="244" height="244" rx="44" fill="none" stroke="${accent}" stroke-opacity="0.32" stroke-width="6"/>
  <image x="38" y="38" width="180" height="180" href="data:image/svg+xml;base64,${b64}" preserveAspectRatio="xMidYMid meet"/>
</svg>
EOF
        fi
    done
fi

# Strip FinderInfo / provenance detritus before signing so codesign --verify stays clean
xattr -cr "${APP_DIR}"

# Prefer a stable local signing identity when available (preserves macOS notification permissions
# across rebuilds); otherwise fall back to ad-hoc signing.
SIGN_IDENTITY="${RULO_CODESIGN_IDENTITY:-}"
if [[ -z "${SIGN_IDENTITY}" ]] && command -v security >/dev/null 2>&1; then
    SIGN_IDENTITY="$(security find-identity -v -p codesigning 2>/dev/null \
        | sed -n 's/.*"\(RULO Dev\|Apple Development:[^"]*\|Developer ID Application:[^"]*\)".*/\1/p' \
        | head -n 1 || true)"
fi
if [[ -z "${SIGN_IDENTITY}" ]]; then
    SIGN_IDENTITY="-"
fi

codesign --force --deep --sign "${SIGN_IDENTITY}" --identifier dev.rendo.rulo "${APP_DIR}"
codesign --verify --deep --strict "${APP_DIR}"

# Refresh LaunchServices registration so usernoted sees the freshly signed bundle immediately
LSREG="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
if [[ -x "${LSREG}" ]]; then
    "${LSREG}" -f "${APP_DIR}" || true
fi

echo "Bundled & signed (${SIGN_IDENTITY}): ${APP_DIR}"
echo "Launch with: open \"${APP_DIR}\""

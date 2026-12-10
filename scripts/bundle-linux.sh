#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PROFILE="${1:-release}"

echo "Building RULO for Linux (${PROFILE})..."
if [[ "${PROFILE}" == "release" ]]; then
    cargo build --manifest-path "${ROOT_DIR}/Cargo.toml" --release -p rulo-app
    BIN_PATH="${ROOT_DIR}/target/release/rulo"
else
    cargo build --manifest-path "${ROOT_DIR}/Cargo.toml" -p rulo-app
    BIN_PATH="${ROOT_DIR}/target/debug/rulo"
fi

BUNDLE_DIR="${ROOT_DIR}/dist/rulo-linux"
rm -rf "${BUNDLE_DIR}"
mkdir -p "${BUNDLE_DIR}/bin" "${BUNDLE_DIR}/share/rulo/sounds" "${BUNDLE_DIR}/share/rulo/fonts" "${BUNDLE_DIR}/share/applications" "${BUNDLE_DIR}/share/icons/hicolor/512x512/apps"

cp "${BIN_PATH}" "${BUNDLE_DIR}/bin/rulo"
chmod +x "${BUNDLE_DIR}/bin/rulo"

if compgen -G "${ROOT_DIR}/assets/sounds/*.wav" > /dev/null; then
    cp "${ROOT_DIR}/assets/sounds/"*.wav "${BUNDLE_DIR}/share/rulo/sounds/"
fi

if compgen -G "${ROOT_DIR}/assets/fonts/*.ttf" > /dev/null; then
    cp "${ROOT_DIR}/assets/fonts/"*.ttf "${BUNDLE_DIR}/share/rulo/fonts/"
fi

if [[ -f "${ROOT_DIR}/assets/AppIcon.png" ]]; then
    cp "${ROOT_DIR}/assets/AppIcon.png" "${BUNDLE_DIR}/share/icons/hicolor/512x512/apps/rulo.png"
fi

cat > "${BUNDLE_DIR}/share/applications/rulo.desktop" <<'EOF'
[Desktop Entry]
Name=RULO
Comment=Native Rust Agent-First Terminal
Exec=rulo
Icon=rulo
Terminal=false
Type=Application
Categories=System;TerminalEmulator;Development;
StartupWMClass=rulo
EOF

echo "Bundled Linux package: ${BUNDLE_DIR}"
echo "Run with: ${BUNDLE_DIR}/bin/rulo"

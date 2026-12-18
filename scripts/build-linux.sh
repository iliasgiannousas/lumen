#!/usr/bin/env bash
set -euo pipefail

INSTALL=false
for arg in "$@"; do
    case "$arg" in
        --install)
            INSTALL=true
            ;;
        -h|--help)
            echo "Usage: $0 [--install]"
            exit 0
            ;;
        *)
            echo "Unknown option: $arg" >&2
            exit 1
            ;;
    esac
done

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

echo "==> Building lumen-ui (release)..."
cargo build --release -p lumen-ui

SVG_ICON="assets/lumen-icon.svg"
PNG_ICON="assets/lumen.png"

if [[ ! -f "$PNG_ICON" || "$SVG_ICON" -nt "$PNG_ICON" ]]; then
    if command -v magick >/dev/null 2>&1; then
        echo "==> Generating $PNG_ICON (256x256) with magick..."
        magick -background none "$SVG_ICON" -resize 256x256 "$PNG_ICON"
    elif command -v convert >/dev/null 2>&1; then
        echo "==> Generating $PNG_ICON (256x256) with convert..."
        convert -background none "$SVG_ICON" -resize 256x256 "$PNG_ICON"
    else
        echo "==> Skipping PNG icon generation (ImageMagick not found)."
    fi
fi

STAGE_DIR="$ROOT_DIR/dist/linux"
rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR/assets"

cp "$ROOT_DIR/target/release/lumen-ui" "$STAGE_DIR/lumen"
chmod +x "$STAGE_DIR/lumen"
cp "$ROOT_DIR/assets/lumen-mark.svg" "$STAGE_DIR/assets/lumen-mark.svg"
if [[ -f "$PNG_ICON" ]]; then
    cp "$PNG_ICON" "$STAGE_DIR/assets/lumen.png"
fi

cat > "$STAGE_DIR/lumen.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Lumen
Comment=Minimal, GPU-accelerated code editor
Exec=lumen %F
Icon=lumen
Terminal=false
Categories=Development;TextEditor;IDE;
EOF

if [[ "$INSTALL" == true ]]; then
    BIN_DIR="$HOME/.local/bin"
    ICON_DIR="$HOME/.local/share/icons"
    APP_DIR="$HOME/.local/share/applications"
    mkdir -p "$BIN_DIR" "$ICON_DIR" "$APP_DIR"

    cp "$STAGE_DIR/lumen" "$BIN_DIR/lumen"
    chmod +x "$BIN_DIR/lumen"

    ICON_TARGET="lumen"
    if [[ -f "$STAGE_DIR/assets/lumen.png" ]]; then
        cp "$STAGE_DIR/assets/lumen.png" "$ICON_DIR/lumen.png"
        ICON_TARGET="$ICON_DIR/lumen.png"
    fi

    cat > "$APP_DIR/lumen.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Lumen
Comment=Minimal, GPU-accelerated code editor
Exec=$BIN_DIR/lumen %F
Icon=$ICON_TARGET
Terminal=false
Categories=Development;TextEditor;IDE;
EOF
    echo "==> Installed to $BIN_DIR/lumen and $APP_DIR/lumen.desktop"
fi

BIN_SIZE=$(du -h "$STAGE_DIR/lumen" | cut -f1)
echo "==> Staged package in $STAGE_DIR (binary size: $BIN_SIZE)"

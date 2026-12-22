#!/usr/bin/env bash
set -euo pipefail

INSTALL=false
TAR=false
for arg in "$@"; do
    case "$arg" in
        --install)
            INSTALL=true
            ;;
        --tar)
            TAR=true
            ;;
        -h|--help)
            echo "Usage: $0 [--install] [--tar]"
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
StartupWMClass=lumen
EOF

if [[ "$INSTALL" == true ]]; then
    BIN_DIR="$HOME/.local/bin"
    ICON_DIR="$HOME/.local/share/icons"
    HICOLOR_PNG_DIR="$ICON_DIR/hicolor/256x256/apps"
    HICOLOR_SVG_DIR="$ICON_DIR/hicolor/scalable/apps"
    APP_DIR="$HOME/.local/share/applications"
    mkdir -p "$BIN_DIR" "$ICON_DIR" "$HICOLOR_PNG_DIR" "$HICOLOR_SVG_DIR" "$APP_DIR"

    install -m 755 "$STAGE_DIR/lumen" "$BIN_DIR/lumen"

    if [[ -f "$STAGE_DIR/assets/lumen.png" ]]; then
        cp "$STAGE_DIR/assets/lumen.png" "$ICON_DIR/lumen.png"
        cp "$STAGE_DIR/assets/lumen.png" "$HICOLOR_PNG_DIR/lumen.png"
    fi
    if [[ -f "$SVG_ICON" ]]; then
        cp "$SVG_ICON" "$HICOLOR_SVG_DIR/lumen.svg"
    fi

    cat > "$APP_DIR/lumen.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Lumen
Comment=Minimal, GPU-accelerated code editor
Exec=$BIN_DIR/lumen %F
Icon=lumen
Terminal=false
Categories=Development;TextEditor;IDE;
StartupWMClass=lumen
EOF
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -f -t "$ICON_DIR/hicolor" >/dev/null 2>&1 || true
    fi
    echo "==> Installed to $BIN_DIR/lumen and $APP_DIR/lumen.desktop"
fi

BIN_SIZE=$(du -h "$STAGE_DIR/lumen" | cut -f1)
echo "==> Staged package in $STAGE_DIR (binary size: $BIN_SIZE)"

if [[ "$TAR" == true ]]; then
    TAR_PATH="$ROOT_DIR/dist/lumen-linux-x64.tar.gz"
    tar -C "$ROOT_DIR/dist" -czf "$TAR_PATH" linux
    TAR_SIZE=$(du -h "$TAR_PATH" | cut -f1)
    echo "==> Created archive $TAR_PATH (size: $TAR_SIZE)"
fi

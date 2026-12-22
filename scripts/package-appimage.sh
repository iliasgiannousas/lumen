#!/usr/bin/env bash
set -euo pipefail

SKIP_BUILD=false
for arg in "$@"; do
    case "$arg" in
        --skip-build)
            SKIP_BUILD=true
            ;;
        -h|--help)
            cat <<EOF
Usage: $0 [--skip-build]

Build an AppImage for Lumen in dist/Lumen-<version>-<arch>.AppImage.

Environment variables:
  APPIMAGETOOL              Path to appimagetool binary.
  ARCH                      Target AppImage architecture (default: uname -m).
  APPIMAGE_EXTRACT_AND_RUN  Set to 1 in containers without FUSE support.

Options:
  --skip-build   Do not run ./scripts/build-linux.sh when dist/linux/lumen is missing.
  -h, --help     Show this help message and exit.
EOF
            exit 0
            ;;
        *)
            echo "Error: unknown option: $arg" >&2
            echo "Run '$0 --help' for usage." >&2
            exit 1
            ;;
    esac
done

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

TOOL="${APPIMAGETOOL:-}"
if [[ -z "$TOOL" ]]; then
    if command -v appimagetool >/dev/null 2>&1; then
        TOOL="$(command -v appimagetool)"
    fi
fi

if [[ -z "$TOOL" || ! -x "$TOOL" ]]; then
    cat >&2 <<'EOF'
Error: 'appimagetool' was not found.
Install appimagetool and make sure it is executable on PATH, or set APPIMAGETOOL=/path/to/appimagetool.
Official releases: https://github.com/AppImage/appimagetool/releases
On systems without FUSE (e.g. Docker/CI), run with:
  APPIMAGE_EXTRACT_AND_RUN=1 ./scripts/package-appimage.sh
EOF
    exit 1
fi

read_version() {
    if command -v python3 >/dev/null 2>&1; then
        python3 - <<'PY'
import pathlib, re, sys
content = pathlib.Path("Cargo.toml").read_text(encoding="utf-8")
try:
    import tomllib
    data = tomllib.loads(content)
    version = data.get("workspace", {}).get("package", {}).get("version")
    if version:
        print(version)
        sys.exit(0)
except Exception:
    pass
in_ws_pkg = False
for line in content.splitlines():
    stripped = line.strip()
    if stripped.startswith("[") and stripped.endswith("]"):
        in_ws_pkg = stripped == "[workspace.package]"
        continue
    if in_ws_pkg:
        m = re.match(r'^version\s*=\s*"([^"]+)"', stripped)
        if m:
            print(m.group(1))
            sys.exit(0)
sys.exit("Error: could not read [workspace.package].version from Cargo.toml")
PY
    else
        awk '
            /^\[workspace\.package\]/ { in_sec=1; next }
            /^\[/ { in_sec=0 }
            in_sec && $0 ~ /^[[:space:]]*version[[:space:]]*=/ {
                gsub(/.*=[[:space:]]*"|".*/, "")
                print
                found=1
                exit
            }
            END { if (!found) exit 1 }
        ' Cargo.toml
    fi
}

VERSION="$(read_version)"
if [[ -z "$VERSION" ]]; then
    echo "Error: failed to determine workspace version from Cargo.toml." >&2
    exit 1
fi

STAGE_BIN="$ROOT_DIR/dist/linux/lumen"
if [[ ! -f "$STAGE_BIN" ]]; then
    if [[ "$SKIP_BUILD" == true ]]; then
        echo "Error: $STAGE_BIN not found and --skip-build was specified." >&2
        echo "Run './scripts/build-linux.sh' first or omit --skip-build." >&2
        exit 1
    fi
    echo "==> $STAGE_BIN not found; running ./scripts/build-linux.sh..."
    "$ROOT_DIR/scripts/build-linux.sh"
fi

if [[ ! -f "$STAGE_BIN" ]]; then
    echo "Error: expected staged binary at $STAGE_BIN after build." >&2
    exit 1
fi

# NOTE: Intentionally do NOT bundle host glibc, Vulkan, or Mesa driver libraries.
APP_DIR="$ROOT_DIR/dist/AppDir"
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/usr/bin"

cat > "$APP_DIR/AppRun" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec "$HERE/usr/bin/lumen" "$@"
EOF
chmod 0755 "$APP_DIR/AppRun"

cat > "$APP_DIR/lumen.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Lumen
Comment=Minimal, GPU-accelerated code editor
Exec=lumen %F
Icon=lumen
Terminal=false
Categories=Development;IDE;
MimeType=text/plain;
StartupWMClass=lumen
EOF
chmod 0644 "$APP_DIR/lumen.desktop"

install -m 0755 "$STAGE_BIN" "$APP_DIR/usr/bin/lumen"

if [[ -f "$ROOT_DIR/assets/lumen.png" ]]; then
    install -m 0644 "$ROOT_DIR/assets/lumen.png" "$APP_DIR/lumen.png"
    ln -sf lumen.png "$APP_DIR/.DirIcon"
    mkdir -p "$APP_DIR/usr/share/icons/hicolor/256x256/apps"
    install -m 0644 "$ROOT_DIR/assets/lumen.png" "$APP_DIR/usr/share/icons/hicolor/256x256/apps/lumen.png"
fi

if [[ -f "$ROOT_DIR/assets/lumen-mark.svg" ]]; then
    mkdir -p "$APP_DIR/usr/share/icons/hicolor/scalable/apps"
    install -m 0644 "$ROOT_DIR/assets/lumen-mark.svg" "$APP_DIR/usr/share/icons/hicolor/scalable/apps/lumen-mark.svg"
fi

ARCH="${ARCH:-$(uname -m)}"
OUT_APPIMAGE="$ROOT_DIR/dist/Lumen-${VERSION}-${ARCH}.AppImage"
rm -f "$OUT_APPIMAGE"

echo "==> Building $OUT_APPIMAGE using $TOOL (ARCH=$ARCH)..."
if [[ -n "${APPIMAGE_EXTRACT_AND_RUN+x}" ]]; then
    ARCH="$ARCH" APPIMAGE_EXTRACT_AND_RUN="$APPIMAGE_EXTRACT_AND_RUN" "$TOOL" "$APP_DIR" "$OUT_APPIMAGE"
else
    ARCH="$ARCH" "$TOOL" "$APP_DIR" "$OUT_APPIMAGE"
fi

chmod 0755 "$OUT_APPIMAGE"
APPIMAGE_SIZE="$(du -h "$OUT_APPIMAGE" | cut -f1)"
echo "==> Created AppImage: $OUT_APPIMAGE (size: $APPIMAGE_SIZE)"

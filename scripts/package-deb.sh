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

Build a Debian package (.deb) for Lumen in dist/lumen_<version>_<arch>.deb.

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

if ! command -v dpkg-deb >/dev/null 2>&1; then
    cat >&2 <<'EOF'
Error: 'dpkg-deb' is not installed or not on PATH.
Install it using your distribution's package manager:
  - Debian / Ubuntu: sudo apt install dpkg
  - Fedora:          sudo dnf install dpkg
  - Arch Linux:      sudo pacman -S dpkg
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

ARCH="$(dpkg --print-architecture 2>/dev/null || echo amd64)"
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

DEB_ROOT="$ROOT_DIR/dist/deb-root"
rm -rf "$DEB_ROOT"
mkdir -p \
    "$DEB_ROOT/DEBIAN" \
    "$DEB_ROOT/usr/bin" \
    "$DEB_ROOT/usr/share/applications" \
    "$DEB_ROOT/usr/share/doc/lumen"

install -m 0755 "$STAGE_BIN" "$DEB_ROOT/usr/bin/lumen"

cat > "$DEB_ROOT/usr/share/applications/lumen.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Lumen
Comment=Minimal, GPU-accelerated code editor
Exec=/usr/bin/lumen %F
Icon=lumen
Terminal=false
Categories=Development;IDE;
MimeType=text/plain;
StartupWMClass=lumen
EOF
chmod 0644 "$DEB_ROOT/usr/share/applications/lumen.desktop"

if [[ -f "$ROOT_DIR/assets/lumen.png" ]]; then
    mkdir -p "$DEB_ROOT/usr/share/icons/hicolor/256x256/apps"
    install -m 0644 "$ROOT_DIR/assets/lumen.png" "$DEB_ROOT/usr/share/icons/hicolor/256x256/apps/lumen.png"
fi

if [[ -f "$ROOT_DIR/assets/lumen-mark.svg" ]]; then
    mkdir -p "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps"
    install -m 0644 "$ROOT_DIR/assets/lumen-mark.svg" "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps/lumen-mark.svg"
fi

if [[ -f "$ROOT_DIR/README.md" ]]; then
    install -m 0644 "$ROOT_DIR/README.md" "$DEB_ROOT/usr/share/doc/lumen/README.md"
fi

shopt -s nullglob
for license_file in "$ROOT_DIR"/LICENSE*; do
    install -m 0644 "$license_file" "$DEB_ROOT/usr/share/doc/lumen/$(basename "$license_file")"
done
shopt -u nullglob

cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: lumen
Version: $VERSION
Section: editors
Priority: optional
Architecture: $ARCH
Maintainer: Lumen Maintainers <maintainers@example.invalid>
Depends: libc6, libxkbcommon0, libwayland-client0, libx11-6, libvulkan1
Description: Minimal, GPU-accelerated code editor
 Lumen is a minimal, ultra-fast, GPU-accelerated code editor written in Rust
 with tree-sitter syntax highlighting, LSP support, multi-cursor editing,
 and an embedded terminal.
EOF

cat > "$DEB_ROOT/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
exit 0
EOF
chmod 0755 "$DEB_ROOT/DEBIAN/postinst"

cat > "$DEB_ROOT/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
exit 0
EOF
chmod 0755 "$DEB_ROOT/DEBIAN/postrm"

OUT_DEB="$ROOT_DIR/dist/lumen_${VERSION}_${ARCH}.deb"
rm -f "$OUT_DEB"
echo "==> Building $OUT_DEB..."
dpkg-deb --build --root-owner-group "$DEB_ROOT" "$OUT_DEB"

DEB_SIZE="$(du -h "$OUT_DEB" | cut -f1)"
echo "==> Created Debian package: $OUT_DEB (size: $DEB_SIZE)"

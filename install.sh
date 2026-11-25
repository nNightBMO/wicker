#!/usr/bin/env bash
set -euo pipefail

# ─── wicker installer ─────────────────────────────────────────────────────────
# Builds wicker from source and installs it to /usr/local/bin
# Designed for CachyOS / Arch Linux with Hyprland
# ──────────────────────────────────────────────────────────────────────────────

RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
CYAN='\033[0;36m'
BOLD='\033[1m'
NC='\033[0m'

info()    { echo -e "${CYAN}[wicker]${NC} $*"; }
success() { echo -e "${GREEN}[wicker]${NC} $*"; }
warn()    { echo -e "${YELLOW}[wicker]${NC} $*"; }
error()   { echo -e "${RED}[wicker]${NC} $*" >&2; exit 1; }

INSTALL_PREFIX="${INSTALL_PREFIX:-/usr/local}"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

echo -e "${BOLD}"
cat << 'EOF'
 __      __ i  c  k  e  r
 \ \    / /|_) |_/  _   _
  \ \/\/ / | \ | \ (__ |
   \_/\_/  |  \|  \__)_|

  wallpaper picker for Hyprland
EOF
echo -e "${NC}"

# ─── Check system ─────────────────────────────────────────────────────────────

check_command() {
    command -v "$1" &>/dev/null
}

check_command pacman || error "This installer is designed for Arch-based systems (CachyOS)."

# ─── Install system dependencies ──────────────────────────────────────────────

info "Checking dependencies..."

MISSING_PKGS=()

check_command rustc || MISSING_PKGS+=(rust)
check_command cargo || MISSING_PKGS+=(cargo)
pkg-config --exists gtk4 2>/dev/null || MISSING_PKGS+=(gtk4)
pkg-config --exists gtk4-layer-shell 2>/dev/null || MISSING_PKGS+=(gtk4-layer-shell)
pkg-config --exists gdk-pixbuf-2.0 2>/dev/null || MISSING_PKGS+=(gdk-pixbuf2)
check_command pkg-config || MISSING_PKGS+=(pkgconf)
check_command ffmpeg || warn "ffmpeg not found — video thumbnails will not work"

if [ ${#MISSING_PKGS[@]} -gt 0 ]; then
    warn "Missing packages: ${MISSING_PKGS[*]}"
    info "Installing via pacman..."

    PACMAN_PKGS=()
    for pkg in "${MISSING_PKGS[@]}"; do
        case "$pkg" in
            rust|cargo)           PACMAN_PKGS+=(rust) ;;
            gtk4)                 PACMAN_PKGS+=(gtk4) ;;
            gtk4-layer-shell)     PACMAN_PKGS+=(gtk4-layer-shell) ;;
            gdk-pixbuf2)          PACMAN_PKGS+=(gdk-pixbuf2) ;;
            pkgconf)              PACMAN_PKGS+=(pkgconf) ;;
        esac
    done

    # Deduplicate
    PACMAN_PKGS=($(printf '%s\n' "${PACMAN_PKGS[@]}" | sort -u))

    if [ ${#PACMAN_PKGS[@]} -gt 0 ]; then
        if [ "$(id -u)" -eq 0 ]; then
            pacman -S --needed --noconfirm "${PACMAN_PKGS[@]}"
        else
            sudo pacman -S --needed --noconfirm "${PACMAN_PKGS[@]}"
        fi
    fi
fi

# Re-check after install
pkg-config --exists gtk4 2>/dev/null || error "gtk4 pkg-config not found after install. Aborting."
pkg-config --exists gtk4-layer-shell 2>/dev/null || error "gtk4-layer-shell not found. Install it from AUR: paru -S gtk4-layer-shell"

success "All dependencies satisfied."

# ─── Optional: wallpaper managers ─────────────────────────────────────────────

if ! check_command swww; then
    warn "swww (awww backend) not found."
    echo -e "  Install with: ${CYAN}paru -S swww${NC}  or  ${CYAN}yay -S swww${NC}"
fi

if ! check_command mpvpaper; then
    warn "mpvpaper not found."
    echo -e "  Install with: ${CYAN}paru -S mpvpaper${NC}"
fi

# ─── Build ────────────────────────────────────────────────────────────────────

cd "$SCRIPT_DIR"

info "Building wicker in release mode..."
cargo build --release 2>&1 | while IFS= read -r line; do
    # Show compile progress but filter noise
    if [[ "$line" == *"Compiling"* ]] || [[ "$line" == *"Finished"* ]] || [[ "$line" == *"error"* ]]; then
        echo "  $line"
    fi
done

if [ ! -f "target/release/wicker" ]; then
    error "Build failed — target/release/wicker not found."
fi

success "Build complete."

# ─── Install ──────────────────────────────────────────────────────────────────

info "Installing to ${INSTALL_PREFIX}/bin/wicker..."

if [ "$(id -u)" -eq 0 ]; then
    install -Dm755 target/release/wicker "${INSTALL_PREFIX}/bin/wicker"
else
    sudo install -Dm755 target/release/wicker "${INSTALL_PREFIX}/bin/wicker"
fi

# ─── Desktop entry ────────────────────────────────────────────────────────────

DESKTOP_FILE="[Desktop Entry]
Name=wicker
Comment=Wallpaper picker for Hyprland
Exec=wicker
Icon=preferences-desktop-wallpaper
Type=Application
Categories=Settings;DesktopSettings;
Keywords=wallpaper;background;hyprland;wayland;
"

if [ "$(id -u)" -eq 0 ]; then
    install -Dm644 /dev/stdin "/usr/share/applications/wicker.desktop" <<< "$DESKTOP_FILE"
else
    sudo bash -c "install -Dm644 /dev/stdin '/usr/share/applications/wicker.desktop'" <<< "$DESKTOP_FILE"
fi

# ─── Hyprland keybind hint ────────────────────────────────────────────────────

echo ""
echo -e "${BOLD}━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━${NC}"
success "wicker installed at ${INSTALL_PREFIX}/bin/wicker"
echo ""
echo -e "  Add to ${CYAN}~/.config/hypr/hyprland.conf${NC}:"
echo -e "  ${YELLOW}bind = \$mainMod, W, exec, wicker${NC}"
echo ""
echo -e "  Or launch directly: ${CYAN}wicker${NC}"
echo -e "${BOLD}━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━${NC}"
echo ""

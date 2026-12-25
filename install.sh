#!/bin/sh
# Rusty Panel one-line installer for Linux and macOS (CasaOS, Ubuntu, Debian, Raspberry Pi OS...).
#
#   curl -fsSL https://rusty-panel.vercel.app/install.sh | sh
#
# It needs Docker. It makes a rusty-panel folder in your home folder with a docker-compose.yml,
# downloads the Rusty Panel image and starts it. Run the same line again to update.
#
# Change things by putting them in front of "sh", for example:
#   curl -fsSL https://rusty-panel.vercel.app/install.sh | PANEL_PORT=8080 sh
#
#   RUSTY_DIR      folder to install in            (default: ~/rusty-panel)
#   RUSTY_IMAGE    Docker image                    (default: ayoubmcraft/rustypanel:latest)
#   PANEL_PORT     port of the panel's web page    (default: 8000)
#   JAVA_PORTS     ports for Java servers (TCP)    (default: 25500-25600)
#   BEDROCK_PORTS  ports for Bedrock servers (UDP) (default: 19132-19232)
#   EXTRA_PORTS    ports for web maps and such     (default: 8100-8150)
#   HTTPS          on or off                       (default: on)

# Everything is inside main, so nothing runs if the download stops halfway.
main() {
    set -eu

    DIR="${RUSTY_DIR:-$HOME/rusty-panel}"
    IMAGE="${RUSTY_IMAGE:-ayoubmcraft/rustypanel:latest}"

    say() { printf '%s\n' "$*"; }
    fail() { printf '\nRusty Panel install stopped: %s\n' "$*" >&2; exit 1; }

    say ""
    say "  Rusty Panel installer"
    say "  ---------------------"

    command -v docker >/dev/null 2>&1 || fail "Docker isn't installed. Install it first (Linux: curl -fsSL https://get.docker.com | sh, or use CasaOS; Mac: Docker Desktop), then run this line again."

    # Use sudo for Docker if this user isn't allowed to use it directly.
    SUDO=""
    if ! docker info >/dev/null 2>&1; then
        if command -v sudo >/dev/null 2>&1 && sudo docker info >/dev/null 2>&1; then
            SUDO="sudo"
            say "  Using sudo for Docker."
        else
            fail "Docker is installed but not running, or this user can't use it. Start Docker (or run: sudo systemctl start docker) and try again."
        fi
    fi

    if $SUDO docker compose version >/dev/null 2>&1; then
        COMPOSE="${SUDO:+$SUDO }docker compose"
    elif command -v docker-compose >/dev/null 2>&1; then
        COMPOSE="${SUDO:+$SUDO }docker-compose"
    else
        fail "Docker Compose is missing. Install the docker-compose-plugin package (or Docker Desktop) and try again."
    fi

    case "$(uname -m)" in
        x86_64|amd64) ;;
        *) say "  Note: this computer isn't x86_64 ($(uname -m)). Rusty Panel runs, but Bedrock servers only work on x86_64 PCs." ;;
    esac

    mkdir -p "$DIR"
    cd "$DIR"

    # This computer's address on the network, for the HTTPS certificate and the link at the end.
    IP=""
    if command -v hostname >/dev/null 2>&1; then
        IP="$(hostname -I 2>/dev/null | awk '{print $1}')" || IP=""
    fi
    if [ -z "$IP" ] && command -v ipconfig >/dev/null 2>&1; then
        IP="$(ipconfig getifaddr en0 2>/dev/null || ipconfig getifaddr en1 2>/dev/null)" || IP=""
    fi

    if [ ! -f .env ]; then
        cat > .env <<ENV
# Rusty Panel settings. Change a value, then run: docker compose up -d
PANEL_PORT=${PANEL_PORT:-8000}
JAVA_PORTS=${JAVA_PORTS:-25500-25600}
BEDROCK_PORTS=${BEDROCK_PORTS:-19132-19232}
EXTRA_PORTS=${EXTRA_PORTS:-8100-8150}
HTTPS=${HTTPS:-on}
TLS_NAMES=${IP}
RUSTY_IMAGE=${IMAGE}
ENV
        say "  Made $DIR/.env"
    else
        say "  Keeping your settings in $DIR/.env"
    fi

    if [ ! -f docker-compose.yml ]; then
        cat > docker-compose.yml <<'YAML'
# Made by the Rusty Panel installer. Settings are in .env next to this file.
services:
  rusty-panel:
    image: ${RUSTY_IMAGE:-ayoubmcraft/rustypanel:latest}
    container_name: rusty-panel
    restart: unless-stopped
    platform: linux/amd64
    ports:
      - "${PANEL_PORT:-8000}:8000"
      - "${JAVA_PORTS:-25500-25600}:${JAVA_PORTS:-25500-25600}/tcp"
      - "${BEDROCK_PORTS:-19132-19232}:${BEDROCK_PORTS:-19132-19232}/udp"
      - "${BEDROCK_PORTS:-19132-19232}:${BEDROCK_PORTS:-19132-19232}/tcp"
      - "${EXTRA_PORTS:-8100-8150}:${EXTRA_PORTS:-8100-8150}/tcp"
    volumes:
      - rusty-data:/data
    environment:
      - RUSTY_HTTPS=${HTTPS:-on}
      - RUSTY_TLS_NAMES=${TLS_NAMES:-}
      - RUSTY_JAVA_PORTS=${JAVA_PORTS:-25500-25600}
      - RUSTY_BEDROCK_PORTS=${BEDROCK_PORTS:-19132-19232}
      - RUSTY_EXTRA_PORTS=${EXTRA_PORTS:-8100-8150}
      - TZ=UTC
    stop_grace_period: 90s

volumes:
  rusty-data:
YAML
        say "  Made $DIR/docker-compose.yml"
    else
        say "  Keeping your $DIR/docker-compose.yml"
    fi

    SAVED="$(sed -n 's/^RUSTY_IMAGE=//p' .env | head -n 1)"
    if [ -z "${RUSTY_IMAGE:-}" ] && [ -n "$SAVED" ]; then IMAGE="$SAVED"; fi
    say "  Downloading Rusty Panel ($IMAGE)..."
    $COMPOSE pull || fail "Couldn't download $IMAGE. Check your internet, and that the image exists on Docker Hub and is public."
    say "  Starting it..."
    $COMPOSE up -d || fail "Docker couldn't start Rusty Panel. A port may be in use by another program (like Crafty): change the ports in $DIR/.env and run this line again."

    PORT="$(sed -n 's/^PANEL_PORT=//p' .env | head -n 1)"
    PORT="${PORT:-8000}"
    SCHEME="https"
    if grep -q '^HTTPS=off' .env; then SCHEME="http"; fi

    say ""
    say "  Rusty Panel is running."
    say "  Open it on this computer:  $SCHEME://localhost:$PORT"
    if [ -n "$IP" ]; then
        say "  From other devices:        $SCHEME://$IP:$PORT"
    fi
    say ""
    say "  Your browser will warn about the certificate the first time: that's normal for a"
    say "  self-signed one. Choose Advanced, then continue. Then make your admin account."
    say ""
    say "  Files are in $DIR. To update, run the same install line again."
    say "  To stop it:  cd $DIR && $COMPOSE down"
    say ""
}

main "$@"

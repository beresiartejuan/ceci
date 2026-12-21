#!/usr/bin/env bash
# Compila ceci-worker en esta máquina, lo copia al worker por SSH (Tailscale)
# y lo instala como servicio systemd de usuario.
#
#   ./scripts/deploy-worker.sh [host-ssh]
#
# El host se toma (en este orden) del argumento, de la variable
# CECI_WORKER_HOST o de $CECI_CONFIG_DIR/deploy.env (por defecto
# ~/.config/ceci/deploy.env). Ver config/deploy.env.example.
#
# El binario se compila en esta máquina: el glibc del worker tiene que ser
# igual o más nuevo que el local.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CONFIG_DIR="${CECI_CONFIG_DIR:-${XDG_CONFIG_HOME:-$HOME/.config}/ceci}"
ARG_HOST="${1:-}"
ENV_HOST="${CECI_WORKER_HOST:-}"
if [ -f "$CONFIG_DIR/deploy.env" ]; then
  # shellcheck disable=SC1091
  . "$CONFIG_DIR/deploy.env"
fi
HOST="${ARG_HOST:-${ENV_HOST:-${CECI_WORKER_HOST:-}}}"
if [ -z "$HOST" ]; then
  echo "Falta el host del worker. Pasalo como argumento, exportá CECI_WORKER_HOST" >&2
  echo "o crealo en $CONFIG_DIR/deploy.env (ver config/deploy.env.example)." >&2
  exit 1
fi

echo "==> Compilando ceci-worker (release)"
cargo build --release -p ceci-worker --manifest-path "$ROOT/Cargo.toml"

echo "==> Copiando binario a $HOST"
ssh "$HOST" 'mkdir -p ~/.local/bin ~/.config/systemd/user'
scp -q "$ROOT/target/release/ceci-worker" "$HOST:.local/bin/ceci-worker.new"

echo "==> Instalando servicio systemd de usuario"
ssh "$HOST" 'bash -s' <<'REMOTE'
set -euo pipefail
mv ~/.local/bin/ceci-worker.new ~/.local/bin/ceci-worker
chmod +x ~/.local/bin/ceci-worker

cat > ~/.config/systemd/user/ceci-worker.service <<'UNIT'
[Unit]
Description=ceci worker (API sobre Tailscale)
After=network-online.target

[Service]
ExecStart=%h/.local/bin/ceci-worker
Restart=on-failure
RestartSec=3
Environment=RUST_LOG=info
# gh y git viven en /usr/bin; ~/.local/bin por si hay herramientas del usuario.
Environment=PATH=%h/.local/bin:/usr/local/bin:/usr/bin:/bin

[Install]
WantedBy=default.target
UNIT

systemctl --user daemon-reload
systemctl --user enable ceci-worker.service >/dev/null
systemctl --user restart ceci-worker.service

# Sin "linger", los servicios de usuario se detienen al cerrar sesión.
if [ "$(loginctl show-user "$USER" -p Linger --value 2>/dev/null)" != "yes" ]; then
  if loginctl enable-linger "$USER" 2>/dev/null; then
    echo "    linger activado: el worker sigue corriendo sin sesión abierta"
  else
    echo "    AVISO: no se pudo activar linger. Ejecutá en el worker:"
    echo "           sudo loginctl enable-linger $USER"
  fi
fi

sleep 1
systemctl --user --no-pager --lines=5 status ceci-worker.service | sed 's/^/    /'
REMOTE

echo "==> Listo. Config del worker en $HOST:~/.config/ceci/worker.json"

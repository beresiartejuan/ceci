# ceci

App distribuida en dos máquinas Linux conectadas por **Tailscale**:

- **worker** (`worker/`): daemon Rust (axum) sin interfaz. Escucha **solo** en la IP de Tailscale, gestiona los repos clonados en `{carpeta}/{usuario}/{repo}` y usa el CLI `gh` para hablar con GitHub.
- **client** (`client/`): app de escritorio Tauri 2 + SvelteKit (Svelte 5). Habla con el worker por HTTP + SSE.
- **protocol** (`crates/protocol/`): tipos compartidos (serde) entre ambos.

Funciones actuales: listar repos del worker (tamaño en disco, rama, cambios, commits adelante/atrás, último commit), descargar repos (incluidos privados), actualizarlos (`git pull --ff-only`), borrarlos localmente y configurar la cuenta de `gh` del worker (device flow o token).

## Requisitos

- Rust estable, [pnpm](https://pnpm.io) y las [dependencias de Tauri para Linux](https://v2.tauri.app/start/prerequisites/#linux) en la máquina cliente.
- En el worker: `git`, `gh` y `tailscale`. No hace falta Rust: el binario se compila en el cliente (el glibc del worker tiene que ser igual o más nuevo).
- Ambas máquinas en la misma tailnet y acceso SSH del cliente al worker.

## Configuración

Nada de configuración vive en el repo. Todo está en `~/.config/ceci/` (o en `$CECI_CONFIG_DIR`); hay ejemplos en [`config/`](config/).

| Archivo | Máquina | Contenido |
|---|---|---|
| `worker.json` | worker | `githubRoot`, y opcionalmente `port` (7878 por defecto) o `bind` (`ip:puerto`) |
| `client.json` | cliente | `workerUrl`, por ejemplo `http://mi-worker:7878` |
| `deploy.env` | cliente | `CECI_WORKER_HOST`, el host SSH del worker |

`githubRoot` y `workerUrl` también se pueden cambiar desde la app, en **Ajustes**.

Las variables de entorno tienen prioridad sobre los archivos: `CECI_CONFIG_DIR`, `CECI_BIND` y `CECI_PORT` en el worker, `CECI_WORKER_URL` en el cliente y `CECI_WORKER_HOST` en el deploy.

## Uso

```bash
# 1. Configurar el host del worker (una vez)
mkdir -p ~/.config/ceci && cp config/deploy.env.example ~/.config/ceci/deploy.env
$EDITOR ~/.config/ceci/deploy.env

# 2. Desplegar o actualizar el worker (compila, copia por ssh, instala un servicio systemd de usuario)
./scripts/deploy-worker.sh

# 3. Cliente
cd client && pnpm install && pnpm tauri dev     # desarrollo
cd client && pnpm tauri build                   # .deb / AppImage en target/release/bundle
```

Logs del worker: `ssh <host> journalctl --user -u ceci-worker -f`

## Seguridad

- El worker solo escucha en la interfaz de Tailscale. La API no tiene autenticación propia: cualquier dispositivo de tu tailnet que alcance el puerto puede usarla. Limitalo con las ACL de Tailscale si compartís la tailnet.
- El token de GitHub nunca sale del worker: lo gestiona `gh`. Los `git pull` usan `gh` como helper de credenciales solo para ese comando, sin modificar `~/.gitconfig`.
- El borrado valida los nombres y la ruta canónica, para no poder salir de `githubRoot`.

## API del worker

| Método | Ruta | |
|---|---|---|
| GET | `/api/status` | host, git, gh, disco |
| GET/PUT | `/api/config` | carpeta raíz de repos |
| GET | `/api/repos` | repos locales + tamaño + info de git |
| POST | `/api/repos/clone` | `{owner,name}` → job |
| POST | `/api/repos/{owner}/{name}/pull` | `git pull --ff-only` → job |
| DELETE | `/api/repos/{owner}/{name}` | borrado local |
| GET | `/api/github/owners`, `/api/github/repos?owner=` | cuentas y repos en GitHub |
| POST | `/api/github/login/device`, `/login/token`, `/logout` | cuenta de `gh` |
| GET | `/api/jobs`, `/api/events` (SSE) | progreso en vivo |

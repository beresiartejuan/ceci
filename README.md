# ceci

App distribuida en dos máquinas Linux conectadas por **Tailscale**:

- **worker** (`worker/`): daemon Rust (axum) sin interfaz. Escucha **solo** en la IP de Tailscale, gestiona los repos clonados en `{carpeta}/{usuario}/{repo}` y usa el CLI `gh` para hablar con GitHub.
- **client** (`client/`): app de escritorio Tauri 2 + SvelteKit (Svelte 5). Habla con el worker por HTTP + SSE.
- **protocol** (`crates/protocol/`): tipos compartidos (serde) entre ambos.

Funciones actuales: listar repos del worker (tamaño en disco, rama, cambios, commits adelante/atrás, último commit), descargar repos (incluidos privados), actualizarlos (`git pull --ff-only`), borrarlos localmente, configurar la cuenta de `gh` del worker (device flow o token) chatear con IA usando cualquier API compatible con OpenAI (OpenRouter, Groq, Gemini, Ollama, OpenAI, DeepSeek…) y buscar archivos por nombre en `/home`, `/mnt`, `/opt` y `/media` (en paralelo, con el crate `ignore` de ripgrep/fd, omitiendo `node_modules`, `.git`, `target` y similares).

## Requisitos

- Rust estable, [pnpm](https://pnpm.io) y las [dependencias de Tauri para Linux](https://v2.tauri.app/start/prerequisites/#linux) en la máquina cliente.
- En el worker: `git`, `gh` y `tailscale`. No hace falta Rust: el binario se compila en el cliente (el glibc del worker tiene que ser igual o más nuevo).
- Ambas máquinas en la misma tailnet y acceso SSH del cliente al worker.

## Configuración

Nada de configuración vive en el repo. Todo está en `~/.config/ceci/` (o en `$CECI_CONFIG_DIR`); hay ejemplos en [`config/`](config/).

| Archivo | Máquina | Contenido |
|---|---|---|
| `worker.json` | worker | `githubRoot`, `ai` (proveedores de IA), y opcionalmente `port` (7878 por defecto) o `bind` (`ip:puerto`) |
| `client.json` | cliente | `workerUrl`, por ejemplo `http://mi-worker:7878` |
| `deploy.env` | cliente | `CECI_WORKER_HOST`, el host SSH del worker |

`githubRoot`, `workerUrl` y los proveedores de IA también se pueden cambiar desde la app, en **Ajustes**.

### IA

Cada proveedor necesita una `baseUrl` compatible con OpenAI (sin `/chat/completions`) y, si corresponde, una clave. La clave puede ir en `apiKey` o leerse de una variable de entorno del worker con `apiKeyEnv`. `headers` agrega headers extra a cada request. Ejemplos de `baseUrl`:

| Proveedor | `baseUrl` |
|---|---|
| OpenRouter | `https://openrouter.ai/api/v1` |
| OpenAI | `https://api.openai.com/v1` |
| Groq | `https://api.groq.com/openai/v1` |
| Gemini | `https://generativelanguage.googleapis.com/v1beta/openai` |
| DeepSeek | `https://api.deepseek.com/v1` |
| Ollama (en el worker) | `http://localhost:11434/v1` |

`worker.json` se guarda con permisos `600` porque puede contener claves. Las conversaciones quedan en `~/.local/share/ceci/conversations/` del worker (o en `$CECI_DATA_DIR`).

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
- Las claves de IA nunca salen del worker: la API sólo informa si un proveedor tiene clave. Las respuestas de los modelos se renderizan como Markdown sanitizado con DOMPurify.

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
| GET | `/api/files/roots` | carpetas de búsqueda disponibles y carpetas omitidas |
| POST | `/api/files/search` | `{query, roots?, kind?, includeHidden?, limit?}` → resultados |
| GET | `/api/ai/settings` | proveedores (sin claves), proveedor por defecto, instrucciones globales |
| PUT | `/api/ai/providers`, `/api/ai/defaults` | alta/edición de proveedor, valores por defecto |
| DELETE | `/api/ai/providers/{id}` | borrar proveedor |
| GET | `/api/ai/providers/{id}/models` | modelos disponibles (`/models` del proveedor) |
| GET/POST | `/api/ai/conversations` | listar / crear conversaciones |
| GET/PATCH/DELETE | `/api/ai/conversations/{id}` | ver / renombrar o cambiar instrucciones / borrar |
| POST | `/api/ai/conversations/{id}/messages` | enviar mensaje → respuesta en streaming (SSE) |
| GET | `/api/jobs`, `/api/events` (SSE) | progreso en vivo |

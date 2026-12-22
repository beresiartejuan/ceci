# ceci

App personal distribuida en dos máquinas Linux conectadas por **Tailscale**: un **worker** sin interfaz que hace el trabajo y un **cliente** de escritorio para manejarlo.

- **Repos de GitHub**: listar los del worker (tamaño, rama, cambios, commits adelante/atrás, último commit), descargarlos (incluidos privados), actualizarlos (`git pull --ff-only`) y borrarlos localmente. La cuenta de `gh` del worker se configura desde la app (device flow o token).
- **Archivos**: búsqueda por nombre en `/home`, `/mnt`, `/opt` y `/media`, en paralelo con el crate `ignore` (el de ripgrep/fd), omitiendo `node_modules`, `.git`, `target` y similares.
- **Agente de IA**: un solo chat con un agente de nombre y perfil configurables, sobre cualquier API compatible con OpenAI (OpenRouter, Groq, Gemini, Ollama, OpenAI, DeepSeek…). Puede ejecutar comandos en el worker con auto-aprobación según un nivel de confianza, tiene memoria semántica y compacta su contexto solo.
- **Apagado remoto** del worker con `sudo poweroff`.

## Arquitectura

```
client (Tauri 2 + SvelteKit)  ──HTTP + SSE sobre Tailscale──▶  worker (Rust, axum)
        │                                                          │
        └──────────── crates/protocol (tipos serde compartidos) ───┘
```

| Carpeta | Qué es |
|---|---|
| `crates/protocol/` | Tipos de la API compartidos por worker y cliente. |
| `worker/src/main.rs` | Arranque: config, bind a la IP de Tailscale, cierre ordenado con SIGTERM. |
| `worker/src/routes/` | Handlers HTTP por área (`system`, `repos`, `files`, `ai`, `chat`, `memory`). |
| `worker/src/state.rs` | Estado compartido y tipo de error de la API. |
| `worker/src/agent.rs` | Bucle del agente: pasos, herramientas, aprobaciones. |
| `worker/src/context.rs` | Estimación de tokens, compactación y límite de contexto. |
| `worker/src/memory.rs` | Memoria semántica (embeddings + similitud coseno). |
| `worker/src/decisions.rs`, `exec.rs` | Juez de comandos y ejecución con timeout. |
| `worker/src/ai.rs` | Cliente genérico para APIs estilo OpenAI (chat, modelos, embeddings). |
| `worker/src/{repos,gh,jobs,files,power,cmd,chats,config}.rs` | Operaciones sobre la máquina y persistencia. |
| `client/src-tauri/` | Backend del cliente: comandos Tauri que hablan con el worker y reenvían los streams SSE. |
| `client/src/` | Interfaz en Svelte 5 (runes). |

## Requisitos

- En el cliente: Rust estable, [pnpm](https://pnpm.io) y las [dependencias de Tauri para Linux](https://v2.tauri.app/start/prerequisites/#linux).
- En el worker: `git`, `gh` y `tailscale`; para la memoria, [Ollama](https://ollama.com) con un modelo de embeddings. No hace falta Rust: el binario se compila en el cliente (el glibc del worker tiene que ser igual o más nuevo).
- Ambas máquinas en la misma tailnet y acceso SSH del cliente al worker.

## Instalación y uso

```bash
# 1. Host SSH del worker (una vez)
mkdir -p ~/.config/ceci && cp config/deploy.env.example ~/.config/ceci/deploy.env
$EDITOR ~/.config/ceci/deploy.env

# 2. Desplegar o actualizar el worker: compila, copia por SSH e instala un servicio systemd de usuario
./scripts/deploy-worker.sh

# 3. Cliente
cd client && pnpm install && pnpm tauri dev     # desarrollo
cd client && pnpm tauri build                   # .deb / AppImage en target/release/bundle
```

Logs del worker: `ssh <host> journalctl --user -u ceci-worker -f`

## Configuración

Nada de configuración vive en el repo: todo está en `~/.config/ceci/` (o en `$CECI_CONFIG_DIR`). Hay ejemplos en [`config/`](config/).

| Archivo | Máquina | Contenido |
|---|---|---|
| `worker.json` | worker | `githubRoot`, `ai` (proveedores, agente, memoria, comandos) y opcionalmente `port` (7878 por defecto) o `bind` (`ip:puerto`) |
| `client.json` | cliente | `workerUrl`, por ejemplo `http://mi-worker:7878` |
| `deploy.env` | cliente | `CECI_WORKER_HOST`, el host SSH del worker |

Casi todo se cambia desde la app, en **Ajustes**. `worker.json` se guarda con permisos `600` porque puede contener claves. Si el archivo existe pero es inválido, el worker no arranca (lo dice en el log) en lugar de seguir con valores por defecto y pisarlo al primer cambio.

Datos del worker en `~/.local/share/ceci/` (o `$CECI_DATA_DIR`): `chat.json` (historial del agente) y `memory.json` (recuerdos).

Variables de entorno, con prioridad sobre los archivos: `CECI_CONFIG_DIR`, `CECI_DATA_DIR`, `CECI_BIND` y `CECI_PORT` en el worker; `CECI_WORKER_URL` en el cliente; `CECI_WORKER_HOST` en el deploy.

### Proveedores de IA

Cada proveedor necesita una `baseUrl` compatible con OpenAI (sin `/chat/completions`) y, si corresponde, una clave, en `apiKey` o en una variable de entorno del worker con `apiKeyEnv`. `headers` agrega headers extra a cada request.

| Proveedor | `baseUrl` |
|---|---|
| OpenRouter | `https://openrouter.ai/api/v1` |
| OpenAI | `https://api.openai.com/v1` |
| Groq | `https://api.groq.com/openai/v1` |
| Gemini | `https://generativelanguage.googleapis.com/v1beta/openai` |
| DeepSeek | `https://api.deepseek.com/v1` |
| Ollama (en el worker) | `http://localhost:11434/v1` |

## El agente

### Perfil

Hay un solo chat, con un agente cuyo nombre y perfil (personalidad, rol, cómo responder) se configuran en **Ajustes → Agente principal** o en `ai.agent`. El perfil va en el mensaje de sistema de cada pedido. Las configs viejas con `ai.systemPrompt` se migran solas al perfil.

### Contexto y compactación

Lo que recibe el modelo (mensaje de sistema + herramientas + historial desde la última compactación) se mide en tokens **estimados**: ≈ 3 caracteres por token, a propósito de más, porque no hay un tokenizador común a todos los proveedores.

- Al pasar `compactAt` (120.000 por defecto), el mismo modelo del chat resume la parte vieja del historial (por tramos si es muy larga, integrando el resumen anterior) y conserva literal lo más reciente (≈ un cuarto del umbral, empezando en un mensaje tuyo). El resumen queda guardado en el chat y va dentro del mensaje de sistema.
- Se revisa antes de cada paso, así que también funciona en respuestas largas con muchos comandos.
- Nunca se mandan más de `contextLimit` tokens (400.000 por defecto): si aun compactando no entra, se descartan los mensajes más viejos y, en último caso, se recortan los textos más largos.
- El historial completo queda en el worker. En el chat se ve el contexto estimado, cada compactación (con su resumen) y un botón para compactar a mano.

### Memoria semántica

El agente guarda datos durables con la herramienta `remember` (un dato por recuerdo), busca con `recall` y borra con `forget`. Además, antes de cada respuesta se buscan los recuerdos más parecidos al mensaje y se agregan al mensaje de sistema. Estas herramientas no piden aprobación porque no tocan el sistema.

Los embeddings salen de cualquier proveedor con `/embeddings` estilo OpenAI. Lo recomendado es Ollama en el worker con `embeddinggemma:300m` (`ollama pull embeddinggemma:300m`): así nada sale de tu red. Para EmbeddingGemma y Qwen3-Embedding se usan sus prefijos de consulta y de documento.

La búsqueda es por similitud coseno. Con EmbeddingGemma, lo relevante suele dar entre 0,30 y 0,50 contra un mensaje (`minScore` por defecto: 0,30), y un recuerdo nuevo con similitud ≥ 0,82 a uno existente lo reemplaza (así se actualizan los datos que cambian). Si cambiás de modelo, reindexá desde **Ajustes → Memoria**.

### Comandos y auto-aprobación

Con `ai.tools.enabled`, el agente puede usar `run_command`. Cada comando pasa por tres capas:

1. **Reglas fijas**: `sudo`, `rm` sobre `/` o `~`, `mkfs`, `dd` a discos, `curl | sh`, `~/.ssh`, la config de ceci o de `gh`, apagar, firewall y usuarios. Siempre se pregunta.
2. **Modelo juez** (`decisionProviderId` + `decisionModel`): siempre un modelo de decisión, elegible desde Ajustes entre los que lista el proveedor (por ejemplo `liquid/d1.3` en OpenRouter). Se consulta por la Decisions API (`{baseUrl}/decisions`) y devuelve probabilidades calibradas del nivel de riesgo (0 solo lectura · 1 cambios menores · 2 cambios significativos · 3 peligroso) y de si el comando tiene que ver con el pedido.
3. **Nivel de confianza** (`trustLevel`, 0–4): aprueba solo si la probabilidad de superar el riesgo permitido es menor al 20 % y el comando es relevante. 0 = preguntar siempre … 4 = todo salvo reglas fijas. Si el juez falla o duda, se pregunta.

Los comandos corren con `bash -c` como el usuario del worker, sin stdin ni sudo, con tiempo máximo (`timeoutSecs`) y salida recortada a 16 KB. Si cancelás la respuesta, se mata el grupo de procesos.

## Apagado remoto

El botón de encendido junto al nombre del worker lo apaga con `sudo poweroff`. La contraseña de sudo se pide cada vez: viaja sólo en ese pedido (por Tailscale), el worker se la pasa a sudo por stdin con `sudo -S -k` (sin dejar credenciales cacheadas) y la borra de la memoria. No se guarda ni aparece en logs. Para volver a prenderlo hay que hacerlo a mano.

## Desarrollo

```bash
cargo fmt --all --check                       # formato (rustfmt.toml)
cargo clippy --workspace --all-targets        # lints, sin warnings
cargo test --workspace                        # tests del worker y del cliente
cd client && pnpm check                       # svelte-check + TypeScript
```

Convenciones:

- **pnpm**, nunca npm.
- Los errores de la API son `{ "error": "mensaje legible" }` con el código HTTP que corresponda; los handlers devuelven `ApiResult<T>`.
- Los textos de la interfaz y los mensajes de error están en español; los prompts de herramientas para los modelos, en inglés.
- Nada sensible en el repo (hosts, IPs, puertos, datos de la tailnet, claves): todo va en `~/.config/ceci/`.

## Seguridad

- El worker solo escucha en la interfaz de Tailscale. La API no tiene autenticación propia: cualquier dispositivo de tu tailnet que alcance el puerto puede usarla. Limitalo con las ACL de Tailscale si compartís la tailnet.
- El token de GitHub nunca sale del worker: lo gestiona `gh`. Los `git pull` usan `gh` como helper de credenciales solo para ese comando, sin modificar `~/.gitconfig`.
- El borrado de repos valida los nombres y la ruta canónica, para no poder salir de `githubRoot`.
- Los comandos de la IA corren como el usuario del worker (nunca root). Las reglas fijas no se pueden saltear con el nivel de confianza, y la IA no puede leer las claves de ceci ni de `gh` sin tu aprobación. Se le indica que no guarde secretos en la memoria.
- Las claves de IA nunca salen del worker: la API sólo informa si un proveedor tiene clave. Las respuestas de los modelos se renderizan como Markdown sanitizado con DOMPurify.
- La contraseña de sudo del apagado no se persiste en ninguna de las dos máquinas.

## API del worker

Errores: `{ "error": "…" }`. Los streams (`/api/events` y las respuestas del chat) son SSE con keep-alive cada 15 s.

**Sistema**

| Método | Ruta | |
|---|---|---|
| GET | `/api/status` | host, git, gh, disco |
| GET/PUT | `/api/config` | carpeta raíz de repos |
| GET | `/api/jobs` | operaciones en curso (clone, pull, login) |
| GET | `/api/events` | eventos en vivo (SSE) |
| POST | `/api/system/poweroff` | `{ "password": "…" }` de sudo; no se guarda |

**Repos y GitHub**

| Método | Ruta | |
|---|---|---|
| GET | `/api/repos` | repos locales + tamaño + info de git |
| POST | `/api/repos/clone` | `{owner, name}` → job |
| POST | `/api/repos/{owner}/{name}/pull` | `git pull --ff-only` → job |
| DELETE | `/api/repos/{owner}/{name}` | borrado local |
| GET | `/api/github/owners`, `/api/github/repos?owner=` | cuentas y repos en GitHub |
| POST | `/api/github/login/device`, `/login/token`, `/logout` | cuenta de `gh` |

**Archivos**

| Método | Ruta | |
|---|---|---|
| GET | `/api/files/roots` | carpetas de búsqueda y carpetas omitidas |
| POST | `/api/files/search` | `{query, roots?, kind?, includeHidden?, limit?}` → resultados |

**IA: ajustes**

| Método | Ruta | |
|---|---|---|
| GET | `/api/ai/settings` | proveedores (sin claves), proveedor por defecto, agente, memoria, comandos |
| PUT | `/api/ai/providers`, `/api/ai/defaults` | alta/edición de proveedor, proveedor por defecto |
| DELETE | `/api/ai/providers/{id}` | borrar proveedor |
| GET | `/api/ai/providers/{id}/models` | modelos del proveedor |
| GET | `/api/ai/providers/{id}/decision-models` | modelos de decisión para el juez |
| PUT | `/api/ai/agent` | nombre, perfil, límite de contexto y umbral de compactación |
| PUT | `/api/ai/tools` | habilitar comandos, nivel de confianza, juez, carpeta y tiempo máximo |
| POST | `/api/ai/tools/evaluate` | evaluar un comando con el juez, sin ejecutarlo |
| POST | `/api/ai/approvals/{id}` | `{approve}`: responder a un comando que espera aprobación |

**IA: chat**

| Método | Ruta | |
|---|---|---|
| GET/DELETE | `/api/ai/chat` | ver / borrar el historial |
| POST | `/api/ai/chat/messages` | enviar mensaje → respuesta en streaming (SSE), con `allowTools` |
| GET | `/api/ai/chat/context` | contexto estimado, límite y umbral |
| POST | `/api/ai/chat/compact` | compactar el historial ya |

**IA: memoria**

| Método | Ruta | |
|---|---|---|
| PUT | `/api/ai/memory/settings` | activar, proveedor y modelo de embeddings, cantidad y similitud mínima |
| GET/POST | `/api/ai/memory` | listar / agregar recuerdos |
| DELETE | `/api/ai/memory/{id}` | olvidar un recuerdo |
| POST | `/api/ai/memory/search` | búsqueda semántica (con puntaje) |
| POST | `/api/ai/memory/reindex` | recalcular embeddings con el modelo actual |

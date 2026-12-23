# Configuración

Nada de configuración vive en el repo: todo está en `~/.config/ceci/` (o en `$CECI_CONFIG_DIR`). Hay ejemplos en [`config/`](../config/).

| Archivo | Máquina | Contenido |
|---|---|---|
| `worker.json` | worker | `githubRoot`, `ai` (proveedores, agente, memoria, comandos) y opcionalmente `port` (7878 por defecto) o `bind` (`ip:puerto`) |
| `client.json` | cliente | `workerUrl`, por ejemplo `http://mi-worker:7878` |
| `deploy.env` | cliente | `CECI_WORKER_HOST`, el host SSH del worker |

Casi todo se cambia desde la app, en **Ajustes**, y el worker lo guarda en `worker.json`.

- `worker.json` se escribe de forma atómica con permisos `600`, porque puede contener claves.
- Si el archivo existe pero es inválido, el worker **no arranca** y lo dice en el log, en lugar de seguir con valores por defecto y pisarlo al primer cambio.
- Las versiones viejas se migran solas (por ejemplo, `ai.systemPrompt` pasa a ser el perfil del agente).

### Aislamiento y límites (`ai.tools.sandbox`)

| Campo | Por defecto | |
|---|---|---|
| `isolate` | `true` | Correr cada comando con bubblewrap |
| `writable` | `[]` | Carpetas extra con escritura además del HOME (rutas absolutas, nunca del sistema) |
| `dns` | Quad9 | DNS de adentro: hasta 3 IPs (`[]` = el del sistema) |
| `proxy` | — | Proxy para los comandos (`http://`, `https://`, `socks5://`, `socks5h://`) |
| `noProxy` | `localhost,127.0.0.1,::1` | Hosts que no pasan por el proxy |
| `limits` | `true` | Aplicar los límites con `systemd-run --user --scope` |
| `memoryMaxMb` | `4096` | Memoria máxima del comando y sus hijos, sin swap |
| `cpuPercent` | `80` | Tope de CPU en % del procesador entero |
| `tasksMax` | `1024` | Procesos e hilos simultáneos |

Se cambia en **Ajustes → Aislamiento y límites** (`PUT /api/ai/sandbox`).

### Telegram (`telegram`)

| Campo | Por defecto | |
|---|---|---|
| `enabled` | `false` | Escuchar y responder (se activa solo al guardar el token) |
| `allowTools` | `true` | Ejecutar comandos desde Telegram (con el juez) |
| `idleNudge` | `true` | Avisar si el servidor está sin actividad |
| `idleMinutes` | `60` | Minutos sin actividad antes de avisar (10–1440) |
| `quietFrom`, `quietTo` | `23`, `8` | Horario sin avisos (hora local; iguales = sin silencio) |
| `botToken`, `botUsername` | — | El bot (se cargan desde la app) |
| `chatId`, `pairedName` | — | La cuenta vinculada |

Se cambia en **Ajustes → Telegram**. Las claves de búsqueda web van en `ai.webKeys` (**Ajustes → Búsqueda web**).

## Datos

En `~/.local/share/ceci/` del worker (o `$CECI_DATA_DIR`):

| Archivo | Contenido |
|---|---|
| `chat.json` | Historial completo del agente, con los resúmenes de compactación. |
| `memory.json` | Recuerdos con sus embeddings. |
| `routines.json` | Rutinas del agente, con su última ejecución y el último booteo atendido. |
| `telegram.json` | La conversación de Telegram (aparte del chat de la app). |
| `tasks/` | Tareas en segundo plano (`tasks.json`) y el registro de cada una (`<id>.log`). |
| `pi/` | Config y datos de pi cuando usa un proveedor de ceci. |
| `skills/<nombre>.md` | Mini skills del agente (markdown con encabezado; se pueden editar a mano). |
| `telegram-state.json` | Último mensaje de Telegram procesado y estado del aviso de inactividad. |

## Variables de entorno

Tienen prioridad sobre los archivos.

| Variable | Dónde | |
|---|---|---|
| `CECI_CONFIG_DIR` | worker y cliente | carpeta de configuración |
| `CECI_DATA_DIR` | worker | carpeta de datos |
| `CECI_BIND` | worker | dirección completa `ip:puerto` donde escuchar |
| `CECI_PORT` | worker | puerto (si no se define `CECI_BIND`) |
| `CECI_WORKER_URL` | cliente | dirección del worker |
| `CECI_WORKER_HOST` | deploy | host SSH del worker |
| `RUST_LOG` | worker | nivel de logs (`info` por defecto) |

## Proveedores de IA

Cada proveedor necesita una `baseUrl` compatible con OpenAI (sin `/chat/completions`) y, si corresponde, una clave, en `apiKey` o en una variable de entorno del worker con `apiKeyEnv`. `headers` agrega headers extra a cada request.

| Proveedor | `baseUrl` |
|---|---|
| OpenRouter | `https://openrouter.ai/api/v1` |
| OpenAI | `https://api.openai.com/v1` |
| Groq | `https://api.groq.com/openai/v1` |
| Gemini | `https://generativelanguage.googleapis.com/v1beta/openai` |
| DeepSeek | `https://api.deepseek.com/v1` |
| Ollama (en el worker) | `http://localhost:11434/v1` |

Ejemplo completo en [`config/worker.example.json`](../config/worker.example.json). La configuración del agente, la memoria y los comandos se explica en [El agente](agente.md).

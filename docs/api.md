# API del worker

HTTP + JSON (`camelCase`) sobre Tailscale; los tipos están en [`crates/protocol`](../crates/protocol/src/lib.rs).

- Errores: `{ "error": "mensaje legible" }` con el código HTTP que corresponda (400 datos inválidos, 404, 409 si el chat está ocupado, 502 si falla el proveedor de IA).
- Streams: `/api/events` y las respuestas del chat son SSE (`data: <json>`) con keep-alive cada 15 s.

## Sistema

| Método | Ruta | |
|---|---|---|
| GET | `/api/status` | host, versión, git, gh, disco |
| GET/PUT | `/api/config` | carpeta raíz de repos |
| GET | `/api/jobs` | operaciones en curso (clone, pull, login) |
| GET | `/api/events` | eventos en vivo (SSE): `job`, `reposChanged`, `authChanged`, `configChanged`, `routinesChanged`, `chatChanged`, `routineStarted {id, name}`, `routineFinished {id, name, ok, error}` |
| POST | `/api/system/poweroff` | `{ "password": "…" }` de sudo; primero valida la contraseña, después corre las rutinas `powerOff` (hasta ~3 minutos) y apaga. 204 si se apaga, 403 si la contraseña es incorrecta |
| POST | `/api/app/opened` | la app se abrió (una vez por arranque) → `{firstOfDay, routines}`; dispara las rutinas `appOpened` y `firstOpenOfDay` |

## Repos y GitHub

| Método | Ruta | |
|---|---|---|
| GET | `/api/repos` | repos locales + tamaño + info de git |
| POST | `/api/repos/clone` | `{owner, name}` → job |
| POST | `/api/repos/{owner}/{name}/pull` | `git pull --ff-only` → job |
| DELETE | `/api/repos/{owner}/{name}` | borrado local |
| GET | `/api/github/owners` | cuenta y organizaciones |
| GET | `/api/github/repos?owner=` | repos en GitHub |
| POST | `/api/github/login/device` | login con device flow → job con el código |
| POST | `/api/github/login/token` | login con token |
| POST | `/api/github/logout` | cerrar sesión de `gh` |

## Archivos

| Método | Ruta | |
|---|---|---|
| GET | `/api/files/roots` | carpetas de búsqueda y carpetas omitidas |
| POST | `/api/files/search` | `{query, roots?, kind?, includeHidden?, limit?}` → resultados |

## IA: ajustes

| Método | Ruta | |
|---|---|---|
| GET | `/api/ai/settings` | proveedores (sin claves), proveedor por defecto, agente, memoria, comandos |
| PUT | `/api/ai/providers` | alta/edición de proveedor (`apiKey: null` no toca la clave; `""` la borra) |
| DELETE | `/api/ai/providers/{id}` | borrar proveedor |
| PUT | `/api/ai/defaults` | proveedor por defecto |
| GET | `/api/ai/providers/{id}/models` | modelos del proveedor |
| GET | `/api/ai/providers/{id}/decision-models` | modelos de decisión para el juez |
| PUT | `/api/ai/agent` | nombre, perfil, `contextLimit`, `compactAt` |
| PUT | `/api/ai/tools` | habilitar comandos, nivel de confianza, juez, carpeta y tiempo máximo (ignora `sandbox`: se guarda con la ruta siguiente) |
| GET | `/api/ai/sandbox` | `{bwrap, systemdRun, cpus, memoryTotalMb, testError, dnsError}`: versión de bubblewrap (o `null`), si hay `systemd-run` para los límites, núcleos y RAM del worker, y el error de una prueba real con la config guardada y de una resolución de DNS desde adentro (`null` = anduvo) |
| PUT | `/api/ai/sandbox` | `{isolate, writable?, limits, memoryMaxMb, cpuPercent, tasksMax}` → ajustes de IA; valores fuera de rango → 400 `{error}` |
| POST | `/api/ai/tools/evaluate` | `{command, request?}` → `{approved, by, reason, rule, flags, risk, error}`: qué pasaría con un comando (lista de vigilancia + juez), sin ejecutarlo |

## IA: chat

| Método | Ruta | |
|---|---|---|
| GET | `/api/ai/chat` | historial completo |
| DELETE | `/api/ai/chat` | borrar el historial (conserva el último modelo) |
| POST | `/api/ai/chat/messages` | `{content, providerId, model, temperature?, allowTools}` → respuesta en streaming (SSE) |
| GET | `/api/ai/chat/context` | `{tokens, limit, compactAt}` estimados |
| POST | `/api/ai/chat/compact` | compactar ya el historial viejo |

Eventos del stream del chat (`type`): `context`, `compacting`, `compacted`, `recalled`, `delta`, `reasoning`, `toolCall`, `stepDone`, `done`, `error`.

## Rutinas

| Método | Ruta | |
|---|---|---|
| GET | `/api/routines` | listar rutinas (con `nextRun` y `lastRun`) |
| POST | `/api/routines` | `{name, task, trigger, enabled}` → rutina creada |
| PUT | `/api/routines/{id}` | `{name, task, trigger, enabled}` → rutina editada |
| DELETE | `/api/routines/{id}` | borrar (204) |
| POST | `/api/routines/{id}/run` | ejecutar ya, en segundo plano (204); si el chat está ocupado, espera |
| POST | `/api/routines/preview` | disparador → `{description, next}` (próximas ejecuciones en segundos Unix); 400 si el cron es inválido o la fecha ya pasó |

`trigger` (`type`): `{type: "schedule", cron}` (5 campos, hora local del worker), `{type: "once", at}` (segundos Unix) o `{type: "event", event}` con `workerStarted`, `appOpened`, `firstOpenOfDay` o `powerOff`. Ver [Rutinas y eventos](agente.md#rutinas-y-eventos).

## Seguridad

| Método | Ruta | |
|---|---|---|
| GET | `/api/security/scans` | escaneos guardados, del más nuevo al más viejo (`{id, startedAt, finishedAt, status, risk, counts}`) |
| POST | `/api/security/scans` | `{analyze}` (por defecto `true`) → escaneo nuevo, corre en segundo plano; 409 si ya hay uno; 400 si `analyze` y no hay modelo |
| GET | `/api/security/scans/{id}` | escaneo completo: pasos, relevamiento (`data`) y análisis del agente (`analysis`) |
| DELETE | `/api/security/scans/{id}` | borrar (204) |
| POST | `/api/security/scans/{id}/cancel` | cancelar el que está corriendo (204) |
| POST | `/api/security/scans/{id}/analyze` | repetir sólo la fase 2 sobre un escaneo terminado |

`status`: `collecting` (fase 1), `analyzing` (fase 2), `done`, `failed` o `cancelled`. Los tiempos de esta sección van en milisegundos Unix. Cada cambio de progreso emite `securityScanChanged {id, status}` en `/api/events`. Ver [Escaneo de seguridad](seguridad.md#escaneo-de-seguridad).

## IA: memoria

| Método | Ruta | |
|---|---|---|
| PUT | `/api/ai/memory/settings` | `enabled`, `providerId`, `model`, `autoRecall`, `recallK`, `minScore` |
| GET | `/api/ai/memory` | listar recuerdos (sin embeddings) |
| POST | `/api/ai/memory` | `{text}`: agregar un recuerdo |
| DELETE | `/api/ai/memory/{id}` | olvidar un recuerdo |
| POST | `/api/ai/memory/search` | `{query, limit?}`: búsqueda semántica con puntaje |
| POST | `/api/ai/memory/reindex` | recalcular embeddings con el modelo actual |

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
| GET | `/api/events` | eventos en vivo (SSE): `job`, `reposChanged`, `authChanged`, `configChanged`, `routinesChanged`, `chatChanged`, `routineStarted {id, name}`, `routineFinished {id, name, ok, error}`, `telegramChanged`, `skillsChanged`, `tasksChanged {id}`, `securityScanChanged {id, status}` |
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
| PUT | `/api/ai/agent` | nombre, perfil, `contextLimit`, `compactAt` (el modelo del agente, `providerId`/`model`, lo cambia el chat al mandar un mensaje) |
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

`trigger` (`type`): `{type: "schedule", cron}` (5 campos, hora local del worker), `{type: "once", at}` (segundos Unix) o `{type: "event", event}` con `systemBoot`, `workerStarted`, `appOpened`, `firstOpenOfDay` o `powerOff`. `channel`: `app` (por defecto) o `telegram`. Ver [Rutinas y eventos](agente.md#rutinas-y-eventos).

## IA: búsqueda web

| Método | Ruta | |
|---|---|---|
| PUT | `/api/ai/web` | `{enabled, provider, apiKey?}` (`provider`: `duckDuckGo`, `brave`, `tavily`; `apiKey` omitido no toca la clave, `""` la borra) → ajustes de IA |
| POST | `/api/ai/web/test` | `{query}` → `[{title, url, snippet}]` |

## Tareas en segundo plano

| Método | Ruta | |
|---|---|---|
| GET | `/api/tasks` | tareas, de la más nueva a la más vieja |
| GET | `/api/tasks/{id}?tail=` | tarea + final del registro (`{task, log, truncated}`) |
| POST | `/api/tasks` | `{kind: "pi"\|"command", title, input, cwd, timeoutMinutes?}`: lanzar desde la app (avisa en el chat de la app) |
| POST | `/api/tasks/{id}/cancel` | cortar (204; 409 si no corre) |
| DELETE | `/api/tasks/{id}` | borrar registro (204; 409 si corre) |
| GET | `/api/tasks/pi` | `{installed, path, version, node, ready, problem}` |
| PUT | `/api/tasks/settings` | `{enabled, piProviderId, piModel, piThinking, maxRunning, defaultTimeoutMinutes, maxTimeoutMinutes, notify}` → ajustes de IA |

Cada cambio emite `tasksChanged {id}` (`id` nulo: cambió la lista). Ver [Tareas en segundo plano y pi](agente.md#tareas-en-segundo-plano-y-pi).

## Skills

| Método | Ruta | |
|---|---|---|
| GET | `/api/skills` | todas: `{name, description, content, enabled, createdBy, createdAt, updatedAt, updatedBy}` |
| POST | `/api/skills` | `{name, description, content, enabled}` → skill nueva (409 si ya existe) |
| PUT | `/api/skills/{name}` | editar (puede renombrar) |
| DELETE | `/api/skills/{name}` | borrar (204) |

Cada cambio emite `skillsChanged`. Ver [Mini skills](agente.md#mini-skills).

## Telegram

| Método | Ruta | |
|---|---|---|
| GET | `/api/telegram` | estado: `{settings, hasToken, botUsername, paired, pairedName, connected, error, pairing, messages, lastActivityAt}` |
| PUT | `/api/telegram/token` | `{token}`: lo comprueba con Telegram y lo guarda (un bot nuevo empieza sin cuenta vinculada) |
| DELETE | `/api/telegram/token` | quitar el token y desvincular |
| PUT | `/api/telegram/settings` | `{enabled, allowTools, idleNudge, idleMinutes, quietFrom, quietTo}` |
| POST | `/api/telegram/pairing` | código de vinculación nuevo → `pairing: {code, link, expiresAt}` |
| DELETE | `/api/telegram/pairing` | desvincular la cuenta y cancelar el código pendiente |
| POST | `/api/telegram/test` | mandar un mensaje de prueba (204) |
| DELETE | `/api/telegram/chat` | borrar la conversación de Telegram (204; 409 si está respondiendo) |

Todas devuelven el estado salvo las que dicen 204. Ver [Telegram](agente.md#telegram).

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

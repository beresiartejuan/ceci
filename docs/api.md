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
| GET | `/api/events` | eventos en vivo (SSE): `job`, `reposChanged`, `authChanged`, `configChanged` |
| POST | `/api/system/poweroff` | `{ "password": "…" }` de sudo; 204 si se apaga, 403 si la contraseña es incorrecta |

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
| PUT | `/api/ai/tools` | habilitar comandos, nivel de confianza, juez, carpeta y tiempo máximo |
| POST | `/api/ai/tools/evaluate` | `{command, request?}`: evaluar un comando con el juez, sin ejecutarlo |
| POST | `/api/ai/approvals/{id}` | `{approve}`: responder a un comando que espera aprobación |

## IA: chat

| Método | Ruta | |
|---|---|---|
| GET | `/api/ai/chat` | historial completo |
| DELETE | `/api/ai/chat` | borrar el historial (conserva el último modelo) |
| POST | `/api/ai/chat/messages` | `{content, providerId, model, temperature?, allowTools}` → respuesta en streaming (SSE) |
| GET | `/api/ai/chat/context` | `{tokens, limit, compactAt}` estimados |
| POST | `/api/ai/chat/compact` | compactar ya el historial viejo |

Eventos del stream del chat (`type`): `context`, `compacting`, `compacted`, `recalled`, `delta`, `reasoning`, `toolCall`, `approvalRequired`, `stepDone`, `done`, `error`.

## IA: memoria

| Método | Ruta | |
|---|---|---|
| PUT | `/api/ai/memory/settings` | `enabled`, `providerId`, `model`, `autoRecall`, `recallK`, `minScore` |
| GET | `/api/ai/memory` | listar recuerdos (sin embeddings) |
| POST | `/api/ai/memory` | `{text}`: agregar un recuerdo |
| DELETE | `/api/ai/memory/{id}` | olvidar un recuerdo |
| POST | `/api/ai/memory/search` | `{query, limit?}`: búsqueda semántica con puntaje |
| POST | `/api/ai/memory/reindex` | recalcular embeddings con el modelo actual |

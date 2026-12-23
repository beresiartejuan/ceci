# Arquitectura

```
client (Tauri 2 + SvelteKit)  ──HTTP + SSE sobre Tailscale──▶  worker (Rust, axum)
        │                                                          │
        └──────────── crates/protocol (tipos serde compartidos) ───┘
```

- **worker**: daemon Rust (axum + tokio) sin interfaz. Escucha **solo** en la IP de Tailscale de la máquina, gestiona los repos clonados en `{githubRoot}/{usuario}/{repo}`, usa el CLI `gh` para hablar con GitHub y corre el agente de IA. Se instala como servicio systemd de usuario.
- **client**: app de escritorio Tauri 2. El backend en Rust (`client/src-tauri`) habla con el worker y expone comandos tipados al frontend en Svelte 5 (runes); también reenvía los streams SSE (eventos y respuestas del chat) como eventos de Tauri.
- **protocol** (`crates/protocol`): tipos de la API compartidos (serde, `camelCase`), así worker y cliente no pueden desincronizarse.

## Mapa de módulos

### Worker (`worker/src/`)

| Módulo | Responsabilidad |
|---|---|
| `main.rs` | Arranque: config, bind a la IP de Tailscale (con reintentos), cierre ordenado con SIGTERM. |
| `routes/` | Handlers HTTP por área: `system`, `repos`, `files`, `ai`, `chat`, `memory`, `routines`, `security`, `telegram`. Cada módulo expone su `router()`. |
| `state.rs` | `AppState` compartido, `AppError`/`ApiResult` y cambios atómicos de config. |
| `config.rs` | `worker.json`: lectura, migraciones de versiones viejas y guardado atómico con permisos `600`. |
| `agent.rs` | Bucle del agente: pasos, herramientas (y su evaluación), persistencia de cada paso. |
| `context.rs` | Estimación de tokens, armado del contexto, compactación y límite duro. |
| `memory.rs` | Memoria semántica: embeddings, similitud coseno, deduplicación, reindexado. |
| `ai.rs` | Cliente genérico para APIs estilo OpenAI: chat en streaming, modelos, embeddings, tool calling. |
| `screen.rs` | Lista de vigilancia: separa el comando en comandos simples y lo marca o bloquea según programas, palabras clave y rutas sensibles. |
| `decisions.rs` | Juez de comandos: Decisions API y política por nivel de confianza para lo marcado. |
| `exec.rs` | Ejecución de comandos con timeout, cancelación por grupo de procesos y salida recortada. |
| `sandbox.rs` | Aislamiento (bubblewrap) y límites (`systemd-run --scope`) de los comandos, con un perfil para el agente principal y otro de sólo lectura para el de seguridad. |
| `conversations.rs` | Las conversaciones del agente por canal (app, Telegram): una respuesta a la vez, cancelación, el modelo único del agente, `respond` (lo usan el chat, Telegram y las rutinas) y el resumen de los otros canales. |
| `turn.rs` | Armado de un turno: herramientas, memoria, web, skills y mensaje de sistema según el canal. |
| `delegate.rs`, `tasks/` | Tareas en segundo plano: lanzar (juez, caja de pi, búsqueda de pi), herramientas del agente y aviso al terminar; `tasks/` corre los procesos, lee los eventos de pi y guarda registros. |
| `skills.rs` | Mini skills: archivos markdown con encabezado, herramientas del agente e índice para el prompt. |
| `routines.rs` | Rutinas por horario o evento, que corren en el canal que tengan. |
| `chats.rs` | Persistencia del chat principal (`chat.json`). |
| `repos.rs`, `gh.rs`, `jobs.rs` | Repos locales, CLI de GitHub y operaciones largas (clone, pull, login) con progreso. |
| `files.rs` | Búsqueda de archivos en paralelo con el crate `ignore`. |
| `power.rs` | Apagado con `sudo -S -k poweroff`. |
| `security/` | Escaneo de seguridad: `scan/` (fase 1, relevamiento mecánico), `review.rs` (fase 2) y `analyst.rs` (el agente de seguridad, reutilizable, con su política de sólo lectura). |
| `telegram/` | Bot de Telegram: `api.rs` (Bot API con long polling), `format.rs` (Markdown → HTML de Telegram) y `mod.rs` (vinculación, comandos, turnos del agente en su propia conversación, rutinas por Telegram y aviso de inactividad). |
| `activity.rs` | Última actividad del servidor (API, agente, rutinas, SSH, CPU) para el aviso de inactividad. |
| `web.rs` | Búsqueda web (DuckDuckGo, Brave, Tavily) y lectura de páginas públicas. |
| `cmd.rs` | Helpers para correr procesos. |

### Cliente

| Parte | Responsabilidad |
|---|---|
| `client/src-tauri/src/lib.rs` | Comandos Tauri (uno por ruta del worker), loop SSE de eventos con reconexión, stream del chat con cancelación. |
| `client/src/lib/store.svelte.ts` | Estado global: conexión, repos, operaciones en curso, avisos. |
| `client/src/lib/chat.svelte.ts` | Estado del chat: historial, respuesta en vivo, contexto. |
| `client/src/lib/routines.ts` | Presets de horario ↔ cron y descripciones de disparadores para mostrar. |
| `client/src/lib/*.svelte` | Vistas (repos, GitHub, archivos, chat, rutinas, seguridad, ajustes) y componentes. |
| `client/src/app.css` | Tema (tokens de color) y estilos base. |

## Flujo de una respuesta del agente

1. El cliente manda `POST /api/ai/chat/messages`. El worker guarda el mensaje y abre un stream SSE.
2. El agente busca recuerdos relevantes (si la memoria está activa) y arma el mensaje de sistema.
3. En cada paso arma el contexto, compacta si pasó el umbral, recorta si pasa el límite y llama al modelo en streaming.
4. Si el modelo pide herramientas, cada comando se revisa contra la lista de vigilancia: lo que no la toca corre directo y lo marcado lo aprueba o bloquea el juez, sin preguntarle al usuario.
5. Cada paso se guarda en `chat.json` y se emite al cliente (`stepDone`, `done`, `toolCall`, `context`, `compacted`, …).
6. Si el cliente cancela, se corta la conexión: el worker corta la petición al proveedor, mata los comandos en curso y guarda lo que llegó.

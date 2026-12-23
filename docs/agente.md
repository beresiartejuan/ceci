# El agente

Hay un solo chat, con un agente principal. Todo se configura en **Ajustes** o en `ai` de `worker.json`.

## Perfil

El mensaje de sistema de cada pedido lleva, en este orden:

1. El nombre (`ai.agent.name`).
2. La **personalidad base**: servicial y con iniciativa. Resuelve de punta a punta con sus herramientas, avisa en una línea si ve algo que importa (disco, servicios, repos sin subir…), cierra con un solo siguiente paso concreto y propone rutinas para lo repetitivo. Tiene iniciativa sin atrevimiento: no hace cambios grandes que nadie pidió.
3. El perfil del usuario (`ai.agent.profile`: rol, tono, cómo responder). Si contradice la personalidad base, manda el perfil.
4. Las instrucciones de las herramientas habilitadas (comandos, memoria, rutinas), la fecha y hora local del servidor y los recuerdos relevantes.

## Contexto y compactación

Lo que recibe el modelo (mensaje de sistema + definiciones de herramientas + historial desde la última compactación) se mide en tokens **estimados**: ≈ 3 caracteres por token, a propósito de más, porque no hay un tokenizador común a todos los proveedores.

| Ajuste | Por defecto | |
|---|---|---|
| `ai.agent.compactAt` | 120.000 | a partir de acá se compacta |
| `ai.agent.contextLimit` | 400.000 | nunca se manda más que esto |

- **Compactación.** Al pasar `compactAt`, el mismo modelo del chat resume la parte vieja del historial (por tramos de ~60.000 tokens si es muy larga, integrando el resumen anterior) y conserva literal lo más reciente: ≈ un cuarto del umbral, empezando en un mensaje del usuario. El resumen se guarda en el chat como un mensaje de sistema con `compaction` y, desde ahí, el modelo recibe el resumen dentro del mensaje de sistema más lo que sigue.
- **Dentro de una respuesta.** Se revisa antes de cada paso, así que también funciona en respuestas largas con muchos comandos. Si el corte cae en medio de una respuesta, el pedido que la originó se repite literal para que el modelo sepa qué estaba haciendo.
- **Límite duro.** Si aun compactando no entra en `contextLimit`, se descartan los mensajes más viejos (respetando los grupos de herramienta) y, en último caso, se recortan los textos más largos.
- El historial completo nunca se borra salvo que lo pidas. En el chat se ve el contexto estimado, cada compactación con su resumen y un botón para compactar a mano.

## Memoria semántica

| Herramienta | |
|---|---|
| `remember` | Guarda un dato durable (un dato por recuerdo, en tercera persona). |
| `recall` | Búsqueda semántica explícita (umbral un poco más bajo que el automático). |
| `forget` | Borra un recuerdo por id. |

Además, con `autoRecall`, antes de cada respuesta se buscan los `recallK` recuerdos más parecidos al mensaje con similitud ≥ `minScore` y se agregan al mensaje de sistema; el chat muestra cuáles se usaron. Estas herramientas se aprueban solas porque no tocan el sistema. Se le indica al modelo que no guarde secretos.

**Embeddings.** Salen de cualquier proveedor con `/embeddings` estilo OpenAI. Lo recomendado es Ollama en el worker con `embeddinggemma:300m`: así nada sale de tu red. Para EmbeddingGemma y Qwen3-Embedding se usan sus prefijos de consulta y de documento. Los vectores se normalizan y se guardan en `memory.json`; la búsqueda es por similitud coseno contra todos (alcanza de sobra para miles de recuerdos).

**Umbrales** (calibrados con EmbeddingGemma):

- Contra un mensaje, lo relevante suele dar entre 0,30 y 0,50 y lo que no tiene que ver queda por debajo de 0,30 (`minScore` por defecto: 0,30).
- Entre dos recuerdos, las paráfrasis y actualizaciones dan 0,85–0,90 y los datos distintos pero parecidos hasta ~0,73. Un recuerdo nuevo con similitud ≥ 0,82 a uno existente lo **reemplaza**: así se actualizan los datos que cambian.
- Cada recuerdo guarda el modelo con el que se indexó; los de otro modelo se ignoran hasta reindexar (**Ajustes → Memoria**).

## Comandos y auto-aprobación

Con `ai.tools.enabled`, el agente puede usar `run_command`. Nunca se te pregunta nada: cada comando pasa por estas capas y se decide solo.

1. **Lista de vigilancia.** El comando se revisa contra una lista estática de programas peligrosos (borrar, permisos, red y descargas, instalar paquetes, ejecutar scripts, servicios, contenedores…), palabras clave y rutas sensibles (`~/.ssh`, credenciales, archivos de arranque del shell, carpetas del sistema…). Si no toca nada, corre directo (`decision.by = "screen"`). Si toca algo, los motivos quedan en `decision.flags` y pasa al juez.
2. **Reglas absolutas.** Algunos patrones catastróficos (por ejemplo borrar `/` o `~`, formatear discos o `curl | sh`) se bloquean sin consultar al juez (`by = "blocked"`, con la regla en `decision.rule`).
3. **Modelo juez** (`decisionProviderId` + `decisionModel`). Siempre un modelo de decisión, elegible desde Ajustes entre los que lista el proveedor (`/models?output_modalities=decisions`; por ejemplo `liquid/d1.3` en OpenRouter). Se consulta por la Decisions API (`{baseUrl}/decisions`) con dos preguntas: `risk` (score 0–3: solo lectura, cambios menores, cambios significativos, peligroso) y `on_task` (si el comando tiene que ver con el pedido). La consulta incluye una nota contra inyecciones de prompt en el comando. El juez decide solo: aprueba o bloquea (`by = "judge"`).
4. **Nivel de confianza** (`trustLevel`, 0–4): cuánto riesgo le tolera el juez a los comandos marcados. 0 = bloquear todo lo marcado sin consultar al juez; 1 = sólo lo de solo lectura; 2 = hasta cambios menores (por defecto); 3 = hasta cambios significativos; 4 = cualquier cosa que tenga que ver con el pedido, salvo las reglas absolutas. En todos los niveles, lo que el juez considera ajeno al pedido se bloquea. Si no hay juez configurado o falla, lo marcado se bloquea (`by = "blocked"`).

Lo bloqueado no se ejecuta: el agente recibe el motivo y sigue. Las herramientas internas (memoria) no tocan el sistema y se aprueban solas (`by = "auto"`). En chats viejos pueden aparecer `by = "user"` o `"timeout"`, de cuando se pedía aprobación.

Los comandos corren con `bash -c` como el usuario del worker, sin stdin ni sudo, en `defaultCwd` (o `~`), con tiempo máximo `timeoutSecs` y salida recortada a 16 KB (principio y final). Si cancelás la respuesta, se mata el grupo de procesos.

**Ajustes → Comandos de la IA** tiene un probador que muestra qué pasaría con un comando (si correría directo, qué marcas tiene y qué decidiría el juez), sin ejecutarlo.

### Aislamiento y límites

Cada comando corre dentro de una caja (`ai.tools.sandbox`, en **Ajustes → Aislamiento y límites**):

- **Aislamiento** (`isolate`, por defecto sí) con [bubblewrap](https://github.com/containers/bubblewrap): el sistema se monta en sólo lectura, `/tmp` es propio, tiene su propio espacio de procesos (PID namespace) así que todo lo que arranca muere con el comando, y `~/.config/ceci` (con las claves de IA) queda oculto. El entorno es limpio, sin las variables del worker. El HOME y las carpetas de `writable` (rutas absolutas, por ejemplo un disco en `/mnt`) quedan con escritura, y la red está disponible.
- **Red**: la red está disponible, pero con DNS propio. Adentro se monta un `resolv.conf` generado sobre el del sistema (`dns`, por defecto [Quad9](https://quad9.net): `9.9.9.9`, `149.112.112.112` y `2620:fe::fe`, que no resuelve dominios de malware conocidos). Si el sistema resuelve con systemd-resolved o mDNS, adentro también se fuerza `hosts: files dns`. El resto del servidor sigue con su DNS de siempre (por ejemplo, el de Tailscale), y desde adentro no se resuelven los nombres de la tailnet. Con `dns` vacío se usa el del sistema. Opcionalmente, `proxy` (`http://`, `https://`, `socks5://` o `socks5h://`) se pasa en `HTTP_PROXY`, `HTTPS_PROXY` y `ALL_PROXY`, con las excepciones de `noProxy`. Ninguno de los dos es infranqueable: un programa puede conectarse directo a una IP o ignorar el proxy.
- **Límites** (`limits`, por defecto sí) con `systemd-run --user --scope`: `MemoryMax` (`memoryMaxMb`, sin swap: al pasarse, el kernel mata el comando en vez de colgar el servidor), `CPUQuota` (`cpuPercent`, en % del procesador entero, todos los núcleos), `TasksMax` (`tasksMax`, procesos e hilos) y un `CPUWeight` más bajo que el resto del sistema. Por defecto: 4 GB, 80 % y 1024.

Hace falta `bubblewrap` en el worker (`sudo apt install bubblewrap`) y que systemd delegue los controladores de cgroups al manager del usuario, cosa que Debian trae por defecto. Si falta algo y la opción correspondiente está activada, los comandos fallan: la sección muestra qué hay instalado y el resultado de una prueba real con la config guardada, incluida una de DNS desde adentro (`GET /api/ai/sandbox`).

## Un agente, varios canales

Hay **un solo agente principal**. Le hablás por el **chat de la app** o por **Telegram**, y las **rutinas** corren en uno de los dos. En todos los canales tiene lo mismo:
- perfil y personalidad;
- **modelo** (`ai.agent.providerId`/`model`: lo cambia el selector del chat y lo usan también Telegram, las rutinas, el aviso de inactividad y el agente de seguridad);
- comandos con la lista de vigilancia y el juez;
- memoria, rutinas, skills y búsqueda web.

Lo único que cambia por canal es la **conversación**: cada canal tiene la suya (`chat.json`, `telegram.json`) y no se mezclan. Para que no quede desconectado, en cada turno el agente recibe lo último que se habló por los otros canales (hasta 6 mensajes de los últimos 3 días, recortados). Así, si en Telegram decís «lo que te pedí recién en la compu», sabe de qué hablás.

Por dentro (`conversations.rs`), todos los caminos pasan por el mismo lugar:
- **Una respuesta a la vez por canal:** si llega otra, espera en Telegram y en las rutinas, y devuelve 409 en la app. Los canales son independientes entre sí.
- **Misma forma de cortar:** la app corta cerrando el stream y Telegram con `/cancelar`.
- **Misma función `respond`:** agrega el mensaje, arma el turno con la config actual y corre el agente. Cada canal sólo decide cómo mostrar la respuesta: en streaming en la app, o como mensajes con progreso en Telegram.

## Mini skills

El agente tiene una compu, así que para notas, agenda, listas, gastos o recordatorios no hay herramientas especiales. En su lugar escribe **mini skills**: textos cortos en markdown que fijan una convención, y la sigue siempre igual, en cualquier canal. Por ejemplo:

> **`notas`** — Cuando el usuario pida algo de notas.
> Las notas viven en `~/notas`, una por archivo `AAAA-MM-DD-titulo.md`; las primeras líneas son metadatos (`tags:`, `fecha:`). Para buscar, `rg -i` sobre la carpeta; para filtrar por tag, `rg '^tags:.*x'`.

- El agente ve el **índice** (nombre + cuándo usarla) en cada turno y lee el contenido con `read_skill` cuando le hace falta. Las crea o actualiza con `save_skill` (por ejemplo, cuando le decís «guardá mis notas en ~/notas…») y te avisa, y las borra con `delete_skill`. Estas herramientas no tocan el sistema y se aprueban solas.
- Memoria y skills son distintas: la memoria guarda **datos** sobre vos; las skills, **cómo hacer** las cosas.
- Las que escribís vos tienen prioridad: el agente sólo las cambia si se lo pedís.
- Se ven, editan, desactivan y crean en **Ajustes → Skills**. Son archivos markdown con un encabezado (`description`, `enabled`, quién la creó y cuándo) en `~/.local/share/ceci/skills/<nombre>.md`, así que también se pueden editar a mano.
- Límites: nombre en kebab-case (hasta 40 caracteres), descripción de una oración (hasta 300), contenido de hasta 6000 caracteres, hasta 60 skills y nada que parezca un secreto.

## Tareas en segundo plano y pi

El agente puede dejar trabajo corriendo sin bloquear la conversación. Las tareas se ven y se lanzan en la vista **Tareas** de la app, y por Telegram con `/tareas`.

- **Delegar a pi** (`delegate_task`): una tarea de programación de varios pasos en un repo (implementar algo, arreglar un bug, escribir tests…) se la pasa a [pi](https://github.com/badlogic/pi-mono), un agente de código de terminal con su propio modelo.
- **Procesos** (`start_process`): un comando largo (build, tests, descargas). Corre con el mismo aislamiento, lista de vigilancia y juez que `run_command`, pero sin el tope de 10 minutos.
- Con `list_tasks`, `task_status` y `cancel_task` ve cómo van y las corta.
- Al terminar, el agente recibe un aviso en la conversación del canal desde donde se pidió (app o Telegram), con el resumen y los cambios. Lo revisa y te cuenta el resultado.

**pi no tiene juez propio**, así que se lo controla por fuera:
1. Al lanzarla, el pedido pasa por el juez de ceci (siempre como algo marcado), con el nivel de confianza de siempre.
2. pi corre en una caja más estricta: el sistema y el HOME en sólo lectura, salvo la carpeta de la tarea y su config. No ve credenciales (`~/.ssh`, `~/.gnupg`, `~/.config/gh`, `~/.git-credentials`, nube, navegadores, la config y los datos de ceci, tu `~/.pi`), ni el socket de Docker, y tiene sus propios procesos y límites de memoria y CPU. No puede hacer push.
3. La carpeta tiene que estar dentro de tu HOME (no el HOME entero ni carpetas de configuración).
4. Todo lo que hace queda en el registro de la tarea (cada herramienta que usa, sus resultados y su respuesta). Si la carpeta es un repo, al final se guarda `git status` + `git diff --stat`.
5. Se corta por tiempo (por defecto 60 minutos, máximo configurable) y hay un máximo de tareas a la vez (2).

Las tareas que lanzás vos desde la app no pasan por el juez (las pediste vos), pero corren en la misma caja.

### Configurar pi

1. **Instalarlo en el worker** (si no está). pi necesita Node.js 22 o más nuevo. Con [nvm](https://github.com/nvm-sh/nvm) y pnpm:
   ```bash
   nvm install --lts
   corepack enable pnpm
   pnpm add -g @earendil-works/pi-coding-agent   # o el instalador oficial: curl -fsSL https://pi.dev/install.sh | sh
   ```
   ceci lo busca en el `PATH`, en las versiones de Node de nvm (`~/.nvm/versions/node/*/bin`), en `~/.local/share/pnpm` y en `~/.local/bin`.
2. **Ajustes → Tareas y pi** en la app:
   - **Proveedor**: elegí tu proveedor de **OpenRouter** de ceci. pi usa esa misma clave (se le pasa como `OPENROUTER_API_KEY` sólo a pi) y su propia config, aparte de la tuya, en `~/.local/share/ceci/pi`. Si preferís que use tu configuración personal de pi (`~/.pi/agent`, la que armás con `pi` → `/login`), elegí «Configuración propia de pi».
   - **Modelo**: el id de OpenRouter, por ejemplo `anthropic/claude-sonnet-4.5`, `openai/gpt-5` o `qwen/qwen3-coder`. Conviene uno bueno programando, aunque el agente principal use otro más barato.
   - **Razonamiento**, tareas a la vez y tiempos.
3. Arriba del panel se ve si pi está **listo**. Si algo falta, dice qué.

## Búsqueda web

Con `ai.tools.web.enabled` (por defecto sí), el agente tiene `web_search` y `read_page`, en la app y en Telegram. Se configura en **Ajustes → Búsqueda web**:

| Proveedor | Clave | |
|---|---|---|
| `duckDuckGo` | no | Funciona sin configurar nada, pero DuckDuckGo corta las búsquedas automáticas seguidas. |
| `brave` | sí | [Brave Search API](https://api-dashboard.search.brave.com/). |
| `tavily` | sí | [Tavily](https://app.tavily.com/), con plan gratis. |

Las claves se guardan en `worker.json` (`ai.webKeys`, por proveedor) y nunca vuelven a la app. `read_page` baja una página pública (hasta 3 MB, 20 s) y le pasa el texto al agente. No ejecuta nada y no pasa por el juez, pero rechaza direcciones que no sean públicas (localhost, la red de tu casa, Tailscale…) en cada redirección, para que no sirva para entrar a servicios internos.

## Telegram

Una conexión opcional para hablarle al mismo agente desde el teléfono. Se configura en **Ajustes → Telegram**:

1. Creás un bot con [@BotFather](https://t.me/BotFather) (`/newbot`) y pegás el token. El worker lo comprueba con Telegram y lo guarda en `worker.json`; nunca vuelve a la app.
2. **Vincular**: la app genera un código de un solo uso (vence en 10 minutos). Abrís el link en el teléfono (o le mandás `/start <código>` al bot) y esa cuenta queda vinculada. El bot sólo le responde a esa cuenta, en chat privado; al resto lo ignora.
3. Opciones: activado, si puede ejecutar comandos desde Telegram (`allowTools`) y el aviso de inactividad.

**Cómo funciona.** El worker no está expuesto a internet, así que recibe los mensajes con *long polling* (`getUpdates`). La conversación de Telegram se guarda aparte (`telegram.json`) y no se mezcla con la de la app, pero es el mismo agente: el mismo perfil, memoria, rutinas, comandos (con la lista de vigilancia y el juez) y búsqueda web, con el modelo del chat. El agente sabe que está en el teléfono y responde más corto. Mientras trabaja, un mensaje muestra lo que va haciendo (comandos, búsquedas…). Las respuestas se convierten de Markdown al HTML que acepta Telegram y se parten si son largas.

| Comando | |
|---|---|
| `/nuevo` | empezar la conversación de cero |
| `/cancelar` | cortar la respuesta en curso |
| `/estado` | uptime, carga, memoria, disco, inactividad y la próxima rutina (sin pasar por el modelo) |
| `/ayuda` | qué puede hacer |

Telegram es otro canal del mismo agente (ver [Un agente, varios canales](#un-agente-varios-canales)). Desde Telegram no se puede apagar el servidor: necesita la contraseña de sudo, que no debería viajar por un chat.

**Aviso de inactividad.** Si el servidor lleva `idleMinutes` (por defecto 60) sin actividad, el agente te escribe algo corto como «¿Tenés alguna otra tarea?», con botones para posponer una hora o hasta mañana. Avisa una vez por período sin actividad y nunca en el horario de silencio (`quietFrom`–`quietTo`, por defecto de 23 a 8). Cuenta como actividad:
- cualquier uso de la app (salvo tenerla abierta sin tocarla);
- los mensajes de Telegram;
- una respuesta del agente, una rutina o un escaneo en curso;
- una sesión SSH abierta;
- un uso de CPU de más del 25 % sostenido 10 minutos.

## Rutinas y eventos

Una rutina es una tarea que el agente hace solo, sin que le escribas: un pedido guardado (`task`) más un disparador. Se crean, editan, pausan, ejecutan a mano y borran desde la vista **Rutinas** de la app.

| Disparador | | Ejemplo |
|---|---|---|
| `schedule` | Expresión cron de 5 campos (`minuto hora día mes día-de-semana`, 0 = domingo). La app arma las más comunes (todos los días, días hábiles, una vez por semana, cada N horas) y deja escribir una a mano. | `0 9 * * 1-5` = días hábiles a las 9 |
| `once` | Una sola vez, en un momento dado (segundos Unix); después queda desactivada. | «recordame mañana a las 10…» |
| `event` | Cuando pasa algo en ceci (ver abajo). | resumen al abrir la app |

| Evento | Cuándo |
|---|---|
| `systemBoot` | al prender la máquina del servidor: el worker arrancó en los primeros 15 minutos después del booteo; corre una vez por booteo, a los ~45 s, y no si sólo se reinició el worker |
| `workerStarted` | al arrancar el worker (también cuando sólo se reinicia) |
| `appOpened` | cada vez que se abre la app de escritorio |
| `firstOpenOfDay` | la primera vez que se abre la app en el día |
| `powerOff` | al apagar el servidor desde la app: corren antes de apagar (hasta ~3 minutos en total) |

- **Canal** (`channel`): `app` (por defecto) o `telegram`. Las de Telegram corren en la conversación de Telegram y te mandan el resultado ahí (ver [Telegram](#telegram)). Las que crea el agente van por defecto al canal donde se las pediste. Ejemplo: una rutina `systemBoot` por Telegram para que te salude cuando prendés la PC (la app la crea con un botón en **Ajustes → Telegram**).
- **Dónde corren.** Las de la app, en el chat principal, como un turno normal del agente: el worker agrega un mensaje de rol `user` con la tarea y la marca `routine = {id, name, cause}` (no lo escribiste vos; el chat lo muestra distinto) y el agente responde ahí. Si el chat está ocupado, la rutina espera a que se libere; mientras corre, el chat no acepta mensajes (409).
- **Avisos.** El worker emite `routineStarted`, `routineFinished` (con `ok`/`error`), `chatChanged` y `routinesChanged` por `/api/events`; la app muestra un aviso al empezar y al terminar, y recarga el chat.
- **Sin nadie mirando.** Nadie aprueba nada: los comandos pasan por la lista de vigilancia y el juez igual que siempre (ver [Comandos y auto-aprobación](#comandos-y-auto-aprobación)).
- **El agente también las crea.** Con las herramientas `create_routine`, `list_routines` y `delete_routine` (internas: se aprueban solas), cuando le pedís cosas como «recordame…» o «todos los lunes revisá…». En la app se ven con la marca «creada por» y el nombre del agente.
- **Hora.** Los horarios y la «primera vez del día» se calculan en la hora local del worker.
- **Datos.** En `~/.local/share/ceci/routines.json`, con la última ejecución de cada una (cuándo, si salió bien o el error).

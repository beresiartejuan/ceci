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

## Rutinas y eventos

Una rutina es una tarea que el agente hace solo, sin que le escribas: un pedido guardado (`task`) más un disparador. Se crean, editan, pausan, ejecutan a mano y borran desde la vista **Rutinas** de la app.

| Disparador | | Ejemplo |
|---|---|---|
| `schedule` | Expresión cron de 5 campos (`minuto hora día mes día-de-semana`, 0 = domingo). La app arma las más comunes (todos los días, días hábiles, una vez por semana, cada N horas) y deja escribir una a mano. | `0 9 * * 1-5` = días hábiles a las 9 |
| `once` | Una sola vez, en un momento dado (segundos Unix); después queda desactivada. | «recordame mañana a las 10…» |
| `event` | Cuando pasa algo en ceci (ver abajo). | resumen al abrir la app |

| Evento | Cuándo |
|---|---|
| `workerStarted` | al arrancar el servidor (el worker) |
| `appOpened` | cada vez que se abre la app de escritorio |
| `firstOpenOfDay` | la primera vez que se abre la app en el día |
| `powerOff` | al apagar el servidor desde la app: corren antes de apagar (hasta ~3 minutos en total) |

- **Dónde corren.** En el chat principal, como un turno normal del agente: el worker agrega un mensaje de rol `user` con la tarea y la marca `routine = {id, name, cause}` (no lo escribiste vos; el chat lo muestra distinto) y el agente responde ahí. Si el chat está ocupado, la rutina espera a que se libere; mientras corre, el chat no acepta mensajes (409).
- **Avisos.** El worker emite `routineStarted`, `routineFinished` (con `ok`/`error`), `chatChanged` y `routinesChanged` por `/api/events`; la app muestra un aviso al empezar y al terminar, y recarga el chat.
- **Sin nadie mirando.** Nadie aprueba nada: los comandos pasan por la lista de vigilancia y el juez igual que siempre (ver [Comandos y auto-aprobación](#comandos-y-auto-aprobación)).
- **El agente también las crea.** Con las herramientas `create_routine`, `list_routines` y `delete_routine` (internas: se aprueban solas), cuando le pedís cosas como «recordame…» o «todos los lunes revisá…». En la app se ven con la marca «creada por» y el nombre del agente.
- **Hora.** Los horarios y la «primera vez del día» se calculan en la hora local del worker.
- **Datos.** En `~/.local/share/ceci/routines.json`, con la última ejecución de cada una (cuándo, si salió bien o el error).

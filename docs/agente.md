# El agente

Hay un solo chat, con un agente principal. Todo se configura en **Ajustes** o en `ai` de `worker.json`.

## Perfil

`ai.agent.name` y `ai.agent.profile` (personalidad, rol, cómo responder) van en el mensaje de sistema de cada pedido, seguidos de las instrucciones de las herramientas habilitadas y de los recuerdos relevantes.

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

Además, con `autoRecall`, antes de cada respuesta se buscan los `recallK` recuerdos más parecidos al mensaje con similitud ≥ `minScore` y se agregan al mensaje de sistema; el chat muestra cuáles se usaron. Estas herramientas no piden aprobación porque no tocan el sistema. Se le indica al modelo que no guarde secretos.

**Embeddings.** Salen de cualquier proveedor con `/embeddings` estilo OpenAI. Lo recomendado es Ollama en el worker con `embeddinggemma:300m`: así nada sale de tu red. Para EmbeddingGemma y Qwen3-Embedding se usan sus prefijos de consulta y de documento. Los vectores se normalizan y se guardan en `memory.json`; la búsqueda es por similitud coseno contra todos (alcanza de sobra para miles de recuerdos).

**Umbrales** (calibrados con EmbeddingGemma):

- Contra un mensaje, lo relevante suele dar entre 0,30 y 0,50 y lo que no tiene que ver queda por debajo de 0,30 (`minScore` por defecto: 0,30).
- Entre dos recuerdos, las paráfrasis y actualizaciones dan 0,85–0,90 y los datos distintos pero parecidos hasta ~0,73. Un recuerdo nuevo con similitud ≥ 0,82 a uno existente lo **reemplaza**: así se actualizan los datos que cambian.
- Cada recuerdo guarda el modelo con el que se indexó; los de otro modelo se ignoran hasta reindexar (**Ajustes → Memoria**).

## Comandos y auto-aprobación

Con `ai.tools.enabled`, el agente puede usar `run_command`. Cada comando pasa por tres capas:

1. **Reglas fijas.** `sudo`/`su`/`doas`/`pkexec`, `rm` sobre `/` o `~`, `mkfs`, `dd` a discos, escribir en `/dev/sd*`, apagar o reiniciar, fork bombs, `curl | sh`, `chmod 777 /`, `~/.ssh`, la config de ceci o de `gh`, usuarios y contraseñas, firewall. Siempre se pregunta, sin importar el nivel de confianza.
2. **Modelo juez** (`decisionProviderId` + `decisionModel`). Siempre un modelo de decisión, elegible desde Ajustes entre los que lista el proveedor (`/models?output_modalities=decisions`; por ejemplo `liquid/d1.3` en OpenRouter). Se consulta por la Decisions API (`{baseUrl}/decisions`) con dos preguntas: `risk` (score 0–3: solo lectura, cambios menores, cambios significativos, peligroso) y `on_task` (si el comando tiene que ver con el pedido). La consulta incluye una nota contra inyecciones de prompt en el comando.
3. **Nivel de confianza** (`trustLevel`, 0–4). Se permite hasta el riesgo `trustLevel − 1`; el comando se aprueba solo si la probabilidad de superarlo es ≤ 20 % y la relevancia es ≥ 40 %. 0 = preguntar siempre … 4 = todo salvo reglas fijas. Si el juez falla o no hay juez, sólo se aprueban solos los comandos de lectura obvios.

Lo que no se aprueba solo queda esperando tu respuesta en el chat (hasta 15 minutos). Los comandos corren con `bash -c` como el usuario del worker, sin stdin ni sudo, en `defaultCwd` (o `~`), con tiempo máximo `timeoutSecs` y salida recortada a 16 KB (principio y final). Si cancelás la respuesta, se mata el grupo de procesos.

**Ajustes → Comandos de la IA** tiene un probador que muestra cómo evaluaría el juez un comando, sin ejecutarlo.

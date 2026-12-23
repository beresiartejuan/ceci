# ceci

**Manejá tu servidor de casa desde tu compu, con un asistente de IA que lo conoce.**

ceci es una app personal para dos máquinas Linux conectadas por [Tailscale](https://tailscale.com): un **worker** (tu servidor, sin pantalla) que hace el trabajo y un **cliente** de escritorio desde donde lo manejás. No expone nada a internet: todo viaja por tu red privada.

## Qué podés hacer

- 📁 **Repos de GitHub** — Ver los repos que tenés en el servidor (cuánto pesan, rama, cambios sin subir), descargar nuevos (también privados), actualizarlos y borrarlos. La cuenta de GitHub del servidor se configura desde la app.
- 🔎 **Buscar archivos** — Encontrá cualquier archivo por nombre en `/home`, `/mnt`, `/opt` y `/media`, en milisegundos, sin que se meta en `node_modules` ni carpetas de build.
- 🤖 **Un asistente propio** — Un único chat con un agente al que le ponés nombre y personalidad. Funciona con cualquier proveedor compatible con OpenAI: OpenRouter, Groq, Gemini, OpenAI, DeepSeek u Ollama en tu propio servidor.
  - **Ejecuta comandos** en el servidor por vos, sin interrumpirte: lo que no toca nada delicado corre directo, y lo que sí lo decide solo un modelo juez según el nivel de confianza que elijas.
  - **Recuerda** lo que le contás entre conversaciones, con una memoria semántica que corre en tu servidor.
  - **No se queda sin contexto**: cuando la conversación crece, resume lo viejo y sigue.
- 📘 **Mini skills** — En vez de herramientas especiales para notas, agenda o listas, el asistente escribe sus propias convenciones cortas («las notas van en ~/notas, en markdown, y se buscan con rg…») y las sigue siempre igual. Las ves y editás en Ajustes.
- 🧵 **Tareas en segundo plano** — El asistente deja trabajo largo corriendo sin bloquear la charla: procesos (builds, tests) o tareas de programación delegadas a [pi](https://github.com/badlogic/pi-mono), un agente de código con su propio modelo, en una caja donde sólo puede tocar la carpeta del repo. Cuando terminan, te avisa con el resultado y los cambios.
- 📱 **Telegram** (opcional) — Hablale al mismo agente desde el teléfono: pedile que revise algo, que haga cambios chicos o que busque en internet, y te responde ahí. La conversación es aparte de la de la app. Es el mismo asistente (mismas herramientas, memoria, rutinas y skills, y sabe lo último que hablaron en la app). Te puede saludar cuando prendés la PC (con una rutina) y, si el servidor lleva un rato sin hacer nada, te pregunta si tenés otra tarea, para que no quede prendido de más.
- 🔎 **Búsqueda web** — El agente busca en internet y lee páginas (DuckDuckGo sin clave, o Brave/Tavily con una clave gratis).
- ⏰ **Rutinas** — Dale tareas para que haga sola: todos los días a cierta hora, una vez en una fecha, o cuando pasa algo (al prender el servidor, al abrir la app, la primera vez en el día, al apagar el servidor). Cada una responde en la app o por Telegram. Por ejemplo, un resumen del servidor cada mañana o revisar que no queden cambios sin subir antes de apagar. También se las podés pedir en el chat («recordame…», «todos los lunes revisá…») y el resultado te lo deja ahí.
- 🛡️ **Seguridad** — Un escaneo completo del servidor que lanzás vos cuando quieras (nunca solo): primero un relevamiento automático de unos 2 minutos (CPU y memoria todo el tiempo, procesos, la red tres veces con un minuto de diferencia, usuarios, SSH, arranque, actualizaciones, kernel, permisos, Docker…) y después un **agente de seguridad** aparte, con el mismo modelo del chat, que lo interpreta, hace sus propias pruebas de sólo lectura y te deja un informe con el riesgo general, los hallazgos y qué hacer primero.
- ⏻ **Apagar el servidor** desde la app, con tu contraseña de sudo (que no se guarda en ningún lado).

## Cómo empezar

Necesitás dos máquinas Linux en la misma red de Tailscale, con acceso por SSH del cliente al servidor.

**En el servidor (worker)** alcanza con tener `git`, `gh`, `tailscale` y `bubblewrap` (`sudo apt install bubblewrap`, para aislar los comandos del asistente). Para la memoria del asistente, además [Ollama](https://ollama.com) con un modelo de embeddings:

```bash
ollama pull embeddinggemma:300m
```

**En tu compu (cliente)** necesitás Rust, [pnpm](https://pnpm.io) y las [dependencias de Tauri para Linux](https://v2.tauri.app/start/prerequisites/#linux). Después:

```bash
git clone https://github.com/beresiartejuan/ceci.git && cd ceci

# 1. Decile a ceci cuál es tu servidor (su nombre en Tailscale o alias SSH)
mkdir -p ~/.config/ceci
cp config/deploy.env.example ~/.config/ceci/deploy.env
$EDITOR ~/.config/ceci/deploy.env

# 2. Instalá el worker en el servidor (lo compila acá y lo deja como servicio)
./scripts/deploy-worker.sh

# 3. Abrí la app
cd client && pnpm install && pnpm tauri dev
```

La primera vez, la app te lleva a **Ajustes** para que pongas la dirección del servidor (por ejemplo `http://mi-servidor:7878`). Desde ahí configurás todo lo demás: la carpeta de repos, tu cuenta de GitHub, los proveedores de IA, el asistente y su memoria.

Para instalarla como aplicación (`.deb` o AppImage): `cd client && pnpm tauri build`.

## Tu información, en tu casa

- Ninguna configuración vive en el repo: todo queda en `~/.config/ceci/`.
- El token de GitHub y las claves de IA nunca salen del servidor.
- El servidor solo escucha dentro de tu red de Tailscale.
- Los comandos del asistente corren como tu usuario, nunca como root ni con `sudo`, dentro de una caja: no pueden tocar el sistema ni ver la configuración de ceci, y tienen un tope de memoria y CPU para que nada cuelgue el servidor. Lo delicado (tocar tus claves SSH, borrar archivos, instalar cosas…) lo revisa un modelo juez antes de correr, y lo catastrófico (como borrar tu carpeta personal) se bloquea siempre. Sin juez configurado, lo delicado no corre.

## Documentación

¿Querés saber cómo funciona por dentro, configurar algo a mano o contribuir? Está todo en [`docs/`](docs/):

| | |
|---|---|
| [Arquitectura](docs/arquitectura.md) | Cómo está armado: worker, cliente y protocolo. |
| [Configuración](docs/configuracion.md) | Archivos, variables de entorno y proveedores de IA. |
| [El agente](docs/agente.md) | Contexto y compactación, memoria semántica, comandos y auto-aprobación. |
| [Seguridad](docs/seguridad.md) | Qué protege ceci y qué no, y cómo funciona el escaneo de seguridad. |
| [API del worker](docs/api.md) | Todas las rutas HTTP. |
| [Desarrollo](docs/desarrollo.md) | Chequeos, convenciones y despliegue. |

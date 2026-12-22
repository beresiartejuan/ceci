# ceci

**Manejá tu servidor de casa desde tu compu, con un asistente de IA que lo conoce.**

ceci es una app personal para dos máquinas Linux conectadas por [Tailscale](https://tailscale.com): un **worker** (tu servidor, sin pantalla) que hace el trabajo y un **cliente** de escritorio desde donde lo manejás. No expone nada a internet: todo viaja por tu red privada.

## Qué podés hacer

- 📁 **Repos de GitHub** — Ver los repos que tenés en el servidor (cuánto pesan, rama, cambios sin subir), descargar nuevos (también privados), actualizarlos y borrarlos. La cuenta de GitHub del servidor se configura desde la app.
- 🔎 **Buscar archivos** — Encontrá cualquier archivo por nombre en `/home`, `/mnt`, `/opt` y `/media`, en milisegundos, sin que se meta en `node_modules` ni carpetas de build.
- 🤖 **Un asistente propio** — Un único chat con un agente al que le ponés nombre y personalidad. Funciona con cualquier proveedor compatible con OpenAI: OpenRouter, Groq, Gemini, OpenAI, DeepSeek u Ollama en tu propio servidor.
  - **Ejecuta comandos** en el servidor por vos. Lo que es seguro se aprueba solo según el nivel de confianza que elijas; lo demás te pide permiso.
  - **Recuerda** lo que le contás entre conversaciones, con una memoria semántica que corre en tu servidor.
  - **No se queda sin contexto**: cuando la conversación crece, resume lo viejo y sigue.
- ⏻ **Apagar el servidor** desde la app, con tu contraseña de sudo (que no se guarda en ningún lado).

## Cómo empezar

Necesitás dos máquinas Linux en la misma red de Tailscale, con acceso por SSH del cliente al servidor.

**En el servidor (worker)** alcanza con tener `git`, `gh` y `tailscale`. Para la memoria del asistente, además [Ollama](https://ollama.com) con un modelo de embeddings:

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
- Los comandos del asistente corren como tu usuario, nunca como root. Lo delicado (usar `sudo`, tocar tus claves SSH, borrar tu carpeta personal…) siempre te pide permiso, sin importar el nivel de confianza.

## Documentación

¿Querés saber cómo funciona por dentro, configurar algo a mano o contribuir? Está todo en [`docs/`](docs/):

| | |
|---|---|
| [Arquitectura](docs/arquitectura.md) | Cómo está armado: worker, cliente y protocolo. |
| [Configuración](docs/configuracion.md) | Archivos, variables de entorno y proveedores de IA. |
| [El agente](docs/agente.md) | Contexto y compactación, memoria semántica, comandos y auto-aprobación. |
| [Seguridad](docs/seguridad.md) | Qué protege ceci y qué no. |
| [API del worker](docs/api.md) | Todas las rutas HTTP. |
| [Desarrollo](docs/desarrollo.md) | Chequeos, convenciones y despliegue. |

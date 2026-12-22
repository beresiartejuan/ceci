# Desarrollo

## Requisitos

- Cliente: Rust estable, [pnpm](https://pnpm.io) y las [dependencias de Tauri para Linux](https://v2.tauri.app/start/prerequisites/#linux).
- Worker: `git`, `gh`, `tailscale` y `bubblewrap` (para aislar los comandos de la IA; los límites usan `systemd-run --user`, que Debian ya trae); para la memoria, Ollama con un modelo de embeddings. No hace falta Rust: el binario se compila en el cliente (el glibc del worker tiene que ser igual o más nuevo que el local).
- Ambas máquinas en la misma tailnet y acceso SSH del cliente al worker.

## Chequeos

```bash
cargo fmt --all --check                       # formato (rustfmt.toml, ancho 120)
cargo clippy --workspace --all-targets        # lints: sin warnings
cargo test --workspace                        # tests del worker y del cliente
cd client && pnpm check                       # svelte-check + TypeScript
```

## Correr

```bash
./scripts/deploy-worker.sh                    # compilar e instalar el worker
cd client && pnpm tauri dev                   # cliente en modo desarrollo
cd client && pnpm tauri build                 # .deb / AppImage en target/release/bundle
```

## Despliegue del worker

`scripts/deploy-worker.sh [host]` toma el host del argumento, de `CECI_WORKER_HOST` o de `~/.config/ceci/deploy.env`, y:

1. Compila `ceci-worker` en release en esta máquina.
2. Lo copia por SSH a `~/.local/bin/ceci-worker` del worker.
3. Instala y reinicia el servicio systemd de usuario `ceci-worker.service` (con `Restart=on-failure`).
4. Activa *linger* para que el servicio siga corriendo sin sesión abierta (si no puede, indica el comando con sudo).

Logs: `ssh <host> journalctl --user -u ceci-worker -f`

## Convenciones

- **pnpm**, nunca npm (tampoco `npx`: `pnpm dlx`).
- Rust edition 2024. Imports agrupados: `std`, crates externos, crate local.
- Los handlers devuelven `ApiResult<T>`; los errores para el usuario se arman con `AppError` y van en español.
- Los textos de la interfaz están en español; los prompts y descripciones de herramientas para los modelos, en inglés.
- Svelte 5 con runes: `$state`, `$derived`, `$props`, `class={{…}}` en lugar de `class:` y `{const x = $derived(…)}` en lugar de `{@const}`.
- Colores siempre desde los tokens de `client/src/app.css`; nada de colores fijos en los componentes.
- **Nada sensible en el repo**: hosts, IPs, puertos, datos de la tailnet ni claves. Todo va en `~/.config/ceci/`.

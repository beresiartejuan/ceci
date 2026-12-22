# Seguridad

ceci está pensado para una sola persona y su propia red. Esto es lo que protege y lo que no.

## Red

- El worker solo escucha en la interfaz de Tailscale (o donde indiquen `bind`/`CECI_BIND`). No hay nada expuesto a internet.
- **La API no tiene autenticación propia**: cualquier dispositivo de tu tailnet que alcance el puerto puede usarla, incluido el chat con comandos y el apagado. Si compartís la tailnet, limitá el acceso con las ACL de Tailscale.
- El tráfico va cifrado por WireGuard (Tailscale), aunque la API sea HTTP.

## Credenciales

- **GitHub**: el token nunca sale del worker; lo gestiona `gh`. Los `git pull` usan `gh` como helper de credenciales solo para ese comando (`-c credential.https://github.com.helper=…`), sin modificar `~/.gitconfig`.
- **Claves de IA**: viven en `worker.json` (permisos `600`) o en variables de entorno del worker. La API nunca las devuelve: solo informa si un proveedor tiene clave.
- **Contraseña de sudo** (apagado): se pide cada vez y viaja sólo en ese pedido. El worker se la pasa a `sudo -S -k -p '' poweroff` por stdin (no aparece en la línea de comandos ni deja credenciales cacheadas) y la borra de la memoria (`zeroize`). El tipo del pedido oculta la contraseña en los logs. No se persiste en ninguna de las dos máquinas.

## Comandos de la IA

- Corren como el usuario del worker, nunca como root, sin stdin y con tiempo máximo.
- Corren aislados con bubblewrap: el sistema en sólo lectura, `/tmp` propio, procesos aparte (mueren todos con el comando), `~/.config/ceci` oculto (las claves de IA no se ven) y sin las variables de entorno del worker.
- Tienen límites de memoria (sin swap), CPU y cantidad de procesos (cgroups vía `systemd-run --user --scope`): un comando descontrolado muere en vez de colgar el servidor.
- Adentro, el DNS es Quad9 (bloquea dominios de malware conocidos) en lugar del del sistema, y se puede configurar un proxy. Es una red de contención, no una barrera: un comando puede conectarse directo a una IP o ignorar el proxy.
- El aislamiento **no** protege tu HOME ni la red: un comando puede leer y modificar cualquier cosa de tu carpeta personal (y de las carpetas extra con escritura) y conectarse a internet. Lo que frena eso son la lista de vigilancia y el juez.
- Nunca se te pide aprobación: cada comando se revisa contra una lista de vigilancia de programas peligrosos (borrar, permisos, red y descargas, instalar paquetes, ejecutar scripts, servicios, contenedores…) y rutas sensibles (`~/.ssh`, credenciales, archivos de arranque del shell, carpetas del sistema…). Lo que no toca nada corre directo; lo marcado lo decide solo el modelo juez, según el nivel de confianza.
- Algunos patrones catastróficos (borrar `/` o `~`, formatear discos, `curl | sh`…) se bloquean siempre, sin consultar al juez.
- Sin juez configurado, si el juez falla o con nivel de confianza 0, todo lo marcado se bloquea.
- El juez recibe una nota para ignorar instrucciones escondidas en el comando, y un comando que no tiene que ver con el pedido se bloquea en cualquier nivel.
- La lista de vigilancia es estática: un comando que no la toca corre sin pasar por el juez. Con nivel de confianza alto, además, el agente puede borrar o modificar archivos de tu usuario: elegí el nivel con eso en mente.

## Escaneo de seguridad

En la sección **Seguridad** de la app se escanea el worker entero. **Sólo se lanza a mano**: no hay herramienta para que el agente principal lo dispare ni disparador de rutinas. Tiene dos fases separadas.

### 1. Relevamiento (sin IA)

El worker junta datos durante unos 2 minutos, como tu usuario y sin `sudo`:

- **Recursos**: CPU, memoria, swap y carga cada pocos segundos durante todo el relevamiento; discos y temperaturas.
- **Procesos**: los que más CPU y memoria usan, por usuario, y los sospechosos (ejecutables en `/tmp` o `/dev/shm`, borrados, nombres de mineros, patrones de shell reversa, nombres que imitan hilos del kernel, CPU alta sostenida).
- **Red**: tres fotos con un minuto de diferencia de los puertos que escuchan (y para quién: sólo local, Tailscale, LAN o todas las interfaces) y de las conexiones; qué cambió entre fotos y qué conexiones siguieron abiertas. Interfaces y firewall.
- **Usuarios y acceso, SSH, arranque y tareas programadas, paquetes y actualizaciones, kernel y endurecimiento, permisos y archivos, escritorio** (autologin, cifrado de disco, USB, Docker y sus puertos publicados…).

Unas reglas fijas sacan los primeros hallazgos. Lo que necesita root (reglas del firewall, dueño de algunos puertos, `sudoers`…) queda anotado como limitación.

### 2. Análisis (agente de seguridad)

Un agente distinto del principal, con su propio prompt de analista de seguridad para una PC de escritorio y el **mismo modelo que el chat**, recibe el relevamiento, confirma o descarta los hallazgos con sus propias pruebas y entrega un informe: riesgo general, resumen, hallazgos con evidencia y recomendación, y próximos pasos. No conoce el chat, la memoria ni las rutinas, y se puede volver a correr sobre un relevamiento guardado (**Reanalizar**).

Sus pruebas son **sólo de lectura**, más estrictas que las del agente principal:

- Corren aisladas con todo el sistema **y el HOME** en sólo lectura, `/tmp` descartable, sin la config de ceci y sin el socket de Docker (que equivale a root). A diferencia del agente principal, ven los procesos reales de la máquina, para poder revisarlos.
- Un comando corre directo sólo si todos sus programas son herramientas de inspección conocidas (`ss`, `ps`, `systemctl status`, `journalctl`, `stat`, `grep`, `dpkg -S`…) con argumentos que no cambian nada. Mirar permisos de rutas sensibles (`stat ~/.ssh`) está permitido; leer su contenido no.
- Todo lo demás lo decide el juez con tolerancia "sólo lectura", y sin juez configurado no corre.
- Nunca lee variables de entorno ni memoria de otros procesos (pueden tener claves).

Los escaneos se guardan en el worker, en `~/.local/share/ceci/security/` (los últimos 20). El informe del agente pasa por el proveedor de IA que uses en el chat, con los datos del relevamiento (procesos, puertos, nombres de paquetes…); si eso te preocupa, usá un modelo local o corré sólo el relevamiento.

## Otros

- El borrado de repos valida los nombres y la ruta canónica, para no poder salir de `githubRoot`.
- La búsqueda de archivos se limita a `/home`, `/mnt`, `/opt` y `/media`.
- Las respuestas de los modelos se renderizan como Markdown sanitizado con DOMPurify; los links se abren en el navegador del sistema.
- Se le indica al agente que no guarde secretos en la memoria, pero es una instrucción, no una garantía: revisá **Ajustes → Memoria** si le pasaste algo sensible.

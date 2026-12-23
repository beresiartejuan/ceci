<script lang="ts">
  // Ajustes: grilla de accesos rápidos (una tarjeta por sección con su estado)
  // y, al elegir una, la sección completa con un selector para saltar entre ellas.
  import { untrack } from "svelte";
  import { app, type SettingsTab } from "./store.svelte";
  import { chat } from "./chat.svelte";
  import { formatGb } from "./format";
  import Icon from "./Icon.svelte";
  import SettingsWorker from "./SettingsWorker.svelte";
  import SettingsRepos from "./SettingsRepos.svelte";
  import SettingsGithub from "./SettingsGithub.svelte";
  import AiAgent from "./AiAgent.svelte";
  import AiMemory from "./AiMemory.svelte";
  import AiProviders from "./AiProviders.svelte";
  import AiTools from "./AiTools.svelte";
  import AiSandbox from "./AiSandbox.svelte";
  import AiWeb from "./AiWeb.svelte";
  import AiSkills from "./AiSkills.svelte";
  import SettingsTelegram from "./SettingsTelegram.svelte";
  import AiTasks from "./AiTasks.svelte";
  import { tasks as taskStore } from "./tasks.svelte";
  import { QUAD9_DNS } from "./types";

  type Level = "ok" | "warn" | "off";

  interface Tile {
    icon: string;
    title: string;
    summary: string;
    level: Level;
    /** Aviso corto (badge) cuando algo necesita atención. */
    note?: string;
  }

  const GROUPS: { title: string; ids: SettingsTab[] }[] = [
    { title: "Conexión", ids: ["worker", "repos", "github", "telegram"] },
    { title: "Inteligencia artificial", ids: ["providers", "agent", "memory", "skills", "tools", "web", "tasks", "sandbox"] },
  ];
  const ORDER = GROUPS.flatMap((g) => g.ids);
  const LEVEL_TEXT: Record<Level, string> = { ok: "Listo", warn: "Necesita atención", off: "Desactivado o sin datos" };

  const WEB_PROVIDERS: Record<string, string> = { duckDuckGo: "DuckDuckGo", brave: "Brave Search", tavily: "Tavily" };

  const kTokens = (n: number) => (n >= 1000 ? `${Math.round(n / 1000)}k` : String(n));

  let tiles = $derived.by((): Record<SettingsTab, Tile> => {
    const st = app.status;
    const ai = chat.settings;
    const noAi = { summary: app.connected ? "Cargando…" : "Sin conexión", level: "off" as Level };

    const worker: Tile = { icon: "server", title: "Worker", summary: "Sin conexión", level: "warn" };
    if (!app.settings?.workerUrl) worker.summary = "Sin configurar";
    else if (app.connected && st) Object.assign(worker, { summary: `Conectado · ${st.hostname}`, level: "ok" });
    else if (app.connected === null) Object.assign(worker, { summary: "Conectando…", level: "off" });

    const repos: Tile = { icon: "folder", title: "Carpeta de repos", summary: "Sin conexión", level: "off" };
    if (st) {
      if (st.githubRoot) Object.assign(repos, { summary: st.githubRoot, level: "ok" });
      else Object.assign(repos, { summary: "Sin configurar", level: "warn" });
    }

    const github: Tile = { icon: "github", title: "Cuenta de GitHub", summary: "Sin conexión", level: "off" };
    if (st) {
      if (!st.gh.installed) Object.assign(github, { summary: "gh no está instalado", level: "warn" });
      else if (st.gh.loggedIn) Object.assign(github, { summary: st.gh.account ?? "Con sesión", level: "ok" });
      else Object.assign(github, { summary: "Sin sesión", level: "warn" });
    }

    const telegram: Tile = { icon: "send", title: "Telegram", summary: "Sin conexión", level: "off" };
    const tg = app.telegram;
    if (app.connected && tg) {
      if (!tg.hasToken) telegram.summary = "Sin configurar";
      else if (tg.error) Object.assign(telegram, { summary: `Desconectado: ${tg.error}`, level: "warn" });
      else if (!tg.paired)
        Object.assign(telegram, {
          summary: tg.pairing ? "Esperando el código de vinculación…" : "Falta vincular tu cuenta",
          level: "warn",
        });
      else {
        const who = `Vinculado con ${tg.pairedName ?? "tu cuenta"}`;
        if (!tg.settings.enabled) telegram.summary = `${who} · desactivado`;
        else if (tg.connected) Object.assign(telegram, { summary: who, level: "ok" });
        else telegram.summary = `${who} · conectando…`;
      }
    } else if (app.connected) telegram.summary = "Cargando…";

    const providers: Tile = { icon: "key", title: "Proveedores de IA", ...noAi };
    const agent: Tile = { icon: "sparkles", title: "Agente principal", ...noAi };
    const memory: Tile = { icon: "brain", title: "Memoria", ...noAi };
    const tools: Tile = { icon: "terminal", title: "Comandos de la IA", ...noAi };
    const skills: Tile = { icon: "book", title: "Skills", ...noAi };
    if (app.skills) {
      const list = app.skills;
      const seen = app.skillsSeenAt;
      const fresh = list.filter((x) => x.createdBy === "agent" && x.createdAt > seen).length;
      const edited = list.filter(
        (x) => x.updatedBy === "agent" && x.updatedAt > seen && !(x.createdBy === "agent" && x.createdAt > seen),
      ).length;
      const off = list.filter((x) => !x.enabled).length;
      const parts = [list.length ? `${list.length} ${list.length === 1 ? "skill" : "skills"}` : "Ninguna todavía"];
      if (fresh) parts.push(`${fresh} ${fresh === 1 ? "nueva" : "nuevas"} del agente`);
      if (edited) parts.push(`${edited} ${edited === 1 ? "editada" : "editadas"} por el agente`);
      if (off && !fresh && !edited) parts.push(`${off} ${off === 1 ? "desactivada" : "desactivadas"}`);
      Object.assign(skills, { summary: parts.join(" · "), level: list.length - off > 0 ? "ok" : "off" });
    } else if (app.skillsError && app.connected) Object.assign(skills, { summary: app.skillsError, level: "warn" });
    const web: Tile = { icon: "globe", title: "Búsqueda web", ...noAi };
    const sandbox: Tile = { icon: "shield", title: "Aislamiento y límites", ...noAi };
    const tasks: Tile = { icon: "layers", title: "Tareas y pi", ...noAi };

    if (ai) {
      const n = ai.providers.length;
      const def = ai.providers.find((p) => p.id === ai.defaultProvider)?.name;
      if (!n) Object.assign(providers, { summary: "Sin proveedores", level: "warn" });
      else
        Object.assign(providers, {
          summary: `${n} ${n === 1 ? "proveedor" : "proveedores"} · por defecto ${def ?? "ninguno"}`,
          level: def ? "ok" : "warn",
        });

      Object.assign(agent, {
        summary: ai.agent.model
          ? `${ai.agent.name || "Ceci"} · ${ai.agent.model}`
          : `${ai.agent.name || "Ceci"} · ${kTokens(ai.agent.contextLimit)} tokens de contexto`,
        level: "ok",
      });

      const m = ai.memory;
      if (!m.enabled) Object.assign(memory, { summary: "Desactivada", level: "off" });
      else if (!m.providerId)
        Object.assign(memory, { summary: "Activada · sin proveedor", level: "warn", note: "Falta el proveedor" });
      else Object.assign(memory, { summary: `Activada · ${m.model}`, level: "ok" });

      const t = ai.tools;
      if (t.enabled) Object.assign(tools, { summary: `Activados · confianza ${t.trustLevel}`, level: "ok" });
      else Object.assign(tools, { summary: "Desactivados", level: "off" });

      const w = t.web;
      if (w) {
        const name = WEB_PROVIDERS[w.provider] ?? w.provider;
        if (!w.enabled) Object.assign(web, { summary: "Desactivada", level: "off" });
        else if (w.provider !== "duckDuckGo" && !w.hasKey)
          Object.assign(web, { summary: `${name} · sin clave`, level: "warn", note: "Falta la clave" });
        else Object.assign(web, { summary: `Activada · ${name}`, level: "ok" });
      }

      const ts = t.tasks;
      if (ts) {
        const pi = taskStore.pi;
        if (!ts.enabled) Object.assign(tasks, { summary: "Desactivadas para el agente", level: "off" });
        else {
          const parts = ["Activadas"];
          if (ts.piModel) parts.push(ts.piModel);
          else if (pi?.version) parts.push(`pi ${pi.version}`);
          Object.assign(tasks, { summary: parts.join(" · "), level: "ok" });
        }
        if (pi && !pi.installed) Object.assign(tasks, { level: ts.enabled ? "warn" : "off", note: "Falta pi" });
        else if (pi && !pi.ready) Object.assign(tasks, { level: ts.enabled ? "warn" : "off", note: "pi no está listo" });
        if (taskStore.running) tasks.summary += ` · ${taskStore.running} corriendo`;
      }

      const sb = t.sandbox;
      if (sb) {
        const parts = [sb.limits ? `${formatGb(sb.memoryMaxMb)} · ${sb.cpuPercent} % CPU` : "Sin límites"];
        if (!sb.isolate) parts.push("sin aislar");
        else if (sb.dns?.length) parts.push(sb.dns.join(",") === QUAD9_DNS.join(",") ? "DNS Quad9" : "DNS propio");
        if (sb.proxy) parts.push("proxy");
        sandbox.summary = parts.join(" · ");
        sandbox.level = sb.isolate || sb.limits ? "ok" : "off";
        const s = app.sandbox;
        let note: string | undefined;
        if (s && sb.isolate && !s.bwrap) note = "Falta bubblewrap";
        else if (s && sb.limits && !s.systemdRun) note = "Falta systemd-run";
        else if (s?.testError) note = "La prueba falló";
        else if (s?.dnsError) note = "El DNS no responde";
        if (note) Object.assign(sandbox, { level: "warn", note });
      }
    }

    return { worker, repos, github, telegram, providers, agent, memory, skills, tools, web, tasks, sandbox };
  });

  // Estado del aislamiento para su tarjeta (la sección lo prueba sola al abrirse).
  $effect(() => {
    if (app.connected)
      untrack(() => {
        if (!app.sandbox && !app.sandboxLoading && app.settingsTab !== "sandbox") app.refreshSandbox();
      });
  });

  // Estado de pi para su tarjeta.
  $effect(() => {
    if (app.connected)
      untrack(() => {
        if (!taskStore.pi && !taskStore.piLoading && app.settingsTab !== "tasks") taskStore.refreshPi();
      });
  });

  // Al cambiar de sección, volver arriba.
  let root = $state<HTMLElement>();
  $effect(() => {
    void app.settingsTab;
    untrack(() => root?.closest("main")?.scrollTo({ top: 0 }));
  });
</script>

<div class="settings" bind:this={root}>
  {#if !app.settingsTab}
    <header class="page-head">
      <div>
        <h1>Ajustes</h1>
        <p class="dim">Elegí una sección para configurarla</p>
      </div>
    </header>

    {#each GROUPS as g}
      <section class="group">
        <h2 class="group-title">{g.title}</h2>
        <div class="tiles">
          {#each g.ids as id}
            {const t = $derived(tiles[id])}
            <button class="tile" onclick={() => (app.settingsTab = id)}>
              <span class="tile-top">
                <span class="tile-icon"><Icon name={t.icon} size={18} /></span>
                {#if t.note}<span class="badge warn">{t.note}</span>{/if}
                <span class={["dot", t.level]} title={LEVEL_TEXT[t.level]}></span>
              </span>
              <strong>{t.title}</strong>
              <span class={["summary", { mono: id === "repos" && t.level === "ok" }]} title={t.summary}>{t.summary}</span>
            </button>
          {/each}
        </div>
      </section>
    {/each}
  {:else}
    {const tab = $derived(app.settingsTab)}
    <header class="detail-head">
      <button class="btn ghost sm back" onclick={() => (app.settingsTab = null)}>← Ajustes</button>
      <nav class="pills" aria-label="Secciones de Ajustes">
        {#each ORDER as id}
          {const t = $derived(tiles[id])}
          <button
            class={["pill", { on: tab === id }]}
            aria-current={tab === id ? "page" : undefined}
            onclick={() => (app.settingsTab = id)}
          >
            <Icon name={t.icon} size={13} />
            {t.title}
            {#if t.level === "warn"}<span class="dot warn" title={LEVEL_TEXT.warn}></span>{/if}
          </button>
        {/each}
      </nav>
    </header>

    <div class="sections">
      {#if tab === "worker"}
        <SettingsWorker />
      {:else if tab === "repos"}
        <SettingsRepos />
      {:else if tab === "github"}
        <SettingsGithub />
      {:else if tab === "telegram"}
        <SettingsTelegram />
      {:else if tab === "providers"}
        <AiProviders />
      {:else if tab === "agent"}
        <AiAgent />
      {:else if tab === "memory"}
        <AiMemory />
      {:else if tab === "skills"}
        <AiSkills />
      {:else if tab === "tools"}
        <AiTools />
      {:else if tab === "web"}
        <AiWeb />
      {:else if tab === "tasks"}
        <AiTasks />
      {:else}
        <AiSandbox />
      {/if}
    </div>
  {/if}
</div>

<style>
  .settings {
    container-type: inline-size;
    min-width: 0;
  }

  /* ---------- grilla de accesos rápidos ---------- */
  .group {
    max-width: 1040px;
  }
  .group + .group {
    margin-top: 26px;
  }
  .group-title {
    margin: 0 0 10px;
    font-size: 12px;
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-faint);
  }
  .tiles {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 12px;
  }
  @container (min-width: 520px) {
    .tiles {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }
  @container (min-width: 820px) {
    .tiles {
      grid-template-columns: repeat(3, minmax(0, 1fr));
    }
  }
  .tile {
    all: unset;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
    padding: 16px;
    background: var(--bg-elev);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    cursor: pointer;
    transition: background 0.12s, border-color 0.12s;
  }
  .tile:hover {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }
  .tile:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .tile-top {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 8px;
  }
  .tile-icon {
    display: grid;
    place-items: center;
    width: 34px;
    height: 34px;
    border-radius: var(--radius-sm);
    background: var(--accent-soft);
    color: var(--accent);
    margin-right: auto;
  }
  .tile strong {
    font-size: 14px;
  }
  .summary {
    font-size: 12.5px;
    color: var(--text-dim);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .dot {
    width: 8px;
    height: 8px;
    flex-shrink: 0;
    border-radius: 50%;
    background: var(--text-faint);
  }
  .dot.ok {
    background: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .dot.warn {
    background: var(--warn);
    box-shadow: 0 0 0 3px var(--warn-soft);
  }
  .dot.off {
    background: transparent;
    border: 1.5px solid var(--text-faint);
  }

  /* ---------- sección abierta ---------- */
  .detail-head {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 12px;
    margin-bottom: 18px;
    max-width: 760px;
  }
  .back {
    margin-left: -10px;
    color: var(--text-dim);
  }
  .back:hover {
    color: var(--text);
  }
  .pills {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .pill {
    all: unset;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 28px;
    padding: 0 11px;
    border-radius: 999px;
    border: 1px solid var(--border);
    font-size: 12.5px;
    color: var(--text-dim);
    cursor: pointer;
    white-space: nowrap;
    transition: background 0.12s, border-color 0.12s, color 0.12s;
  }
  .pill:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
  .pill:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .pill.on {
    background: var(--accent-soft);
    border-color: var(--accent-ring);
    color: var(--accent);
    font-weight: 600;
  }
  .pill .dot {
    width: 6px;
    height: 6px;
    box-shadow: none;
  }
  .sections {
    display: flex;
    flex-direction: column;
    gap: 16px;
    max-width: 760px;
  }
</style>

<script lang="ts">
  // Mini skills del agente: convenciones cortas en markdown que el agente sigue
  // siempre igual. Las escribe él mismo o vos; acá se ven, editan y borran.
  import { onMount, untrack } from "svelte";
  import { app } from "./store.svelte";
  import { chat } from "./chat.svelte";
  import { api } from "./api";
  import { errorMessage, timeAgo } from "./format";
  import Icon from "./Icon.svelte";
  import Markdown from "./Markdown.svelte";
  import SettingsSection from "./SettingsSection.svelte";
  import { SKILL_CONTENT_MAX, SKILL_DESCRIPTION_MAX, SKILL_NAME_MAX, type Skill, type SkillInput } from "./types";

  const EXAMPLE_NAME = "notas";
  const EXAMPLE_DESCRIPTION = "Cuando el usuario pida algo de notas: anotar, buscar o repasar.";
  const EXAMPLE_CONTENT =
    "Las notas viven en `~/notas`, un archivo markdown por nota (`AAAA-MM-DD-titulo.md`).\n\n" +
    "- Los primeros renglones son metadatos: `titulo:`, `etiquetas:` y una línea en blanco.\n" +
    '- Para buscar usá `rg -i "<texto>" ~/notas` (o `rg -l` para listar archivos).\n' +
    "- Antes de crear una nota, fijate si ya hay una parecida y agregale ahí.\n" +
    "- Al terminar, decí en qué archivo quedó.";

  interface Form {
    /** Nombre original (null = skill nueva). */
    original: string | null;
    name: string;
    description: string;
    content: string;
    enabled: boolean;
  }

  let form = $state<Form | null>(null);
  let formError = $state<string | null>(null);
  let saving = $state(false);
  let expanded = $state<Record<string, boolean>>({});
  let confirmDelete = $state<string | null>(null);
  let pending = $state<string | null>(null);
  let showExample = $state(false);

  // Lo que hizo el agente desde la última vez que miraste se marca como nuevo.
  let seenBefore = app.skillsSeenAt;
  onMount(() => {
    app.refreshSkills();
  });
  $effect(() => {
    void app.skills;
    untrack(() => app.markSkillsSeen());
  });

  let skills = $derived([...(app.skills ?? [])].sort((a, b) => a.name.localeCompare(b.name)));
  let agentName = $derived(chat.agentName);

  /** Lo mismo que hace el worker con el nombre (sólo para mostrarlo antes de guardar). */
  function kebab(s: string) {
    return s
      .normalize("NFD")
      .replace(/[̀-ͯ]/g, "")
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "");
  }

  let normalized = $derived(form ? kebab(form.name) : "");
  let canSave = $derived(
    !!form &&
      !!normalized &&
      !!form.description.trim() &&
      !!form.content.trim() &&
      form.content.length <= SKILL_CONTENT_MAX &&
      !saving,
  );

  const isNew = (s: Skill) => s.createdBy === "agent" && s.createdAt > seenBefore;
  const isEditedNow = (s: Skill) => s.updatedBy === "agent" && s.updatedAt > seenBefore && !isNew(s);
  const ago = (t: number) => timeAgo(new Date(t * 1000).toISOString());

  function startNew() {
    form = { original: null, name: "", description: "", content: "", enabled: true };
    formError = null;
  }

  function startEdit(s: Skill) {
    form = { original: s.name, name: s.name, description: s.description, content: s.content, enabled: s.enabled };
    formError = null;
    confirmDelete = null;
  }

  function useExample() {
    if (!form) return;
    if (!form.name.trim()) form.name = EXAMPLE_NAME;
    if (!form.description.trim()) form.description = EXAMPLE_DESCRIPTION;
    if (!form.content.trim()) form.content = EXAMPLE_CONTENT;
  }

  function inputOf(f: Form): SkillInput {
    return { name: f.name.trim(), description: f.description.trim(), content: f.content.trim(), enabled: f.enabled };
  }

  async function save() {
    if (!form || !canSave) return;
    saving = true;
    formError = null;
    const f = form;
    try {
      const s = f.original ? await api.updateSkill(f.original, inputOf(f)) : await api.createSkill(inputOf(f));
      app.toast("ok", f.original ? `Skill «${s.name}» guardada` : `Skill «${s.name}» creada`);
      form = null;
      expanded[s.name] = true;
      await app.refreshSkills();
    } catch (e) {
      formError = errorMessage(e);
    } finally {
      saving = false;
    }
  }

  async function toggle(s: Skill) {
    pending = s.name;
    const ok = await app.run(() =>
      api.updateSkill(s.name, {
        name: s.name,
        description: s.description,
        content: s.content,
        enabled: !s.enabled,
      }),
    );
    pending = null;
    if (ok) await app.refreshSkills();
  }

  async function remove(s: Skill) {
    pending = s.name;
    const ok = await app.run(() => api.deleteSkill(s.name).then(() => true), `Skill «${s.name}» borrada`);
    pending = null;
    confirmDelete = null;
    if (ok) {
      if (form?.original === s.name) form = null;
      await app.refreshSkills();
    }
  }
</script>

{#snippet editor(f: Form)}
  <form
    class="editor"
    onsubmit={(e) => {
      e.preventDefault();
      save();
    }}
  >
    <div class="ed-title">
      <strong>{f.original ? `Editar «${f.original}»` : "Nueva skill"}</strong>
      {#if !f.original && !f.content.trim()}
        <button type="button" class="btn ghost sm" onclick={useExample}>Usar el ejemplo</button>
      {/if}
    </div>
    <label>
      <span>Nombre</span>
      <input
        class="input mono"
        bind:value={f.name}
        maxlength={SKILL_NAME_MAX}
        placeholder="notas"
        autocomplete="off"
        spellcheck="false"
      />
      {#if normalized && normalized !== f.name.trim()}
        <span class="hint faint">Se guarda como <code>{normalized}</code></span>
      {:else}
        <span class="hint faint">En kebab-case, hasta {SKILL_NAME_MAX} caracteres.</span>
      {/if}
    </label>
    <label>
      <span class="lbl-row">
        Cuándo usarla
        <span class="count faint">{f.description.length}/{SKILL_DESCRIPTION_MAX}</span>
      </span>
      <input
        class="input"
        bind:value={f.description}
        maxlength={SKILL_DESCRIPTION_MAX}
        placeholder="Cuando el usuario pida algo de notas: anotar, buscar o repasar."
      />
      <span class="hint faint">Una oración: es lo que ve el agente en el índice para decidir si la lee.</span>
    </label>
    <label>
      <span class="lbl-row">
        Contenido (markdown)
        <span class={["count", f.content.length > SKILL_CONTENT_MAX ? "over" : "faint"]}>
          {f.content.length}/{SKILL_CONTENT_MAX}
        </span>
      </span>
      <textarea class="input area mono" rows="12" bind:value={f.content} placeholder={EXAMPLE_CONTENT} spellcheck="false"
      ></textarea>
      <span class="hint faint">Corta y concreta: rutas, formato, comandos. Nada de claves ni contraseñas.</span>
    </label>
    <label class="switch">
      <input type="checkbox" bind:checked={f.enabled} />
      <span>Activada</span>
    </label>
    {#if formError}<p class="err small"><Icon name="alert" size={12} /> {formError}</p>{/if}
    <div class="ed-actions">
      <button type="button" class="btn" onclick={() => (form = null)} disabled={saving}>Cancelar</button>
      <button class="btn primary" disabled={!canSave}>
        {#if saving}<Icon name="loader" size={13} class="spin" />{/if}
        Guardar
      </button>
    </div>
  </form>
{/snippet}

<SettingsSection icon="book" title="Skills">
  {#snippet description()}
    Las mini skills son convenciones cortas en markdown que {agentName} sigue siempre igual: dónde guardar las notas, en
    qué formato, con qué comando buscar. Como el agente tiene una computadora, en vez de herramientas especiales para
    notas, agenda o listas, se escribe una skill. En cada mensaje ve el índice (nombre y cuándo usarla) y lee el
    contenido cuando le hace falta.
  {/snippet}

  <div class="intro">
    <p class="dim small">
      Cuando le fijás una costumbre (por ejemplo, <em>«guardá mis notas en ~/notas, una por archivo»</em>), el agente
      escribe o actualiza la skill solo. También podés escribirlas vos; si hay algo en conflicto, mandan las tuyas.
      Las desactivadas no aparecen en el índice.
    </p>
    <button class="toggle faint" onclick={() => (showExample = !showExample)}>
      <Icon name="chevron" size={12} class={showExample ? "rot" : ""} />
      {showExample ? "Ocultar el ejemplo" : "Ver un ejemplo"}
    </button>
    {#if showExample}
      <div class="example">
        <div class="ex-head">
          <code class="name">{EXAMPLE_NAME}</code>
          <span class="faint">{EXAMPLE_DESCRIPTION}</span>
        </div>
        <div class="md-box"><Markdown source={EXAMPLE_CONTENT} /></div>
      </div>
    {/if}
  </div>

  <div class="bar">
    <span class="faint small">
      {#if app.skills}
        {skills.length ? `${skills.length} ${skills.length === 1 ? "skill" : "skills"}` : "Ninguna todavía"}
      {/if}
    </span>
    <button class="btn sm" onclick={() => app.refreshSkills()} title="Recargar" disabled={!app.connected}>
      <Icon name="refresh" size={13} />
    </button>
    <button class="btn sm primary" onclick={startNew} disabled={!app.connected || (!!form && !form.original)}>
      <Icon name="plus" size={13} /> Nueva skill
    </button>
  </div>


  {#if form && !form.original}
    {@render editor(form)}
  {/if}

  {#if !app.connected}
    <p class="faint small">Conectate al worker para ver las skills.</p>
  {:else if app.skillsError && !app.skills}
    <p class="err small">{app.skillsError}</p>
  {:else if !app.skills}
    <p class="faint small"><Icon name="loader" size={12} class="spin" /> Cargando…</p>
  {:else if !skills.length && !form}
    <div class="none">
      <Icon name="book" size={20} />
      <p class="dim small">
        Todavía no hay skills. Pedile a {agentName} que se acuerde de cómo hacer algo («guardá mis notas en ~/notas…»)
        o escribí una con <strong>Nueva skill</strong>.
      </p>
    </div>
  {:else}
    <div class="list">
      {#each skills as s (s.name)}
        {#if form?.original === s.name}
          {@render editor(form)}
        {:else}
          <div class={["skill", { off: !s.enabled, fresh: isNew(s) || isEditedNow(s) }]}>
            <div class="row">
              <input
                type="checkbox"
                class="enable"
                checked={s.enabled}
                title={s.enabled ? "Activada: desactivar" : "Desactivada: activar"}
                aria-label={`Activar la skill ${s.name}`}
                disabled={pending === s.name}
                onchange={() => toggle(s)}
              />
              <button class="open" onclick={() => (expanded[s.name] = !expanded[s.name])} aria-expanded={!!expanded[s.name]}>
                <Icon name="chevron" size={12} class={expanded[s.name] ? "rot" : ""} />
                <code class="name">{s.name}</code>
              </button>
              <span class="badges">
                {#if isNew(s)}<span class="badge accent">nueva</span>{/if}
                <span class="badge" title={s.createdBy === "agent" ? "La escribió el agente" : "La escribiste vos"}>
                  {s.createdBy === "agent" ? "creada por el agente" : "tuya"}
                </span>
                {#if s.updatedBy === "agent" && s.createdBy !== "agent"}
                  <span class="badge info">editada por el agente</span>
                {/if}
                {#if !s.enabled}<span class="badge">desactivada</span>{/if}
              </span>
              <span class="actions">
                {#if confirmDelete === s.name}
                  <button class="btn sm solid-danger" onclick={() => remove(s)} disabled={pending === s.name}>
                    <Icon name="check" size={13} /> Borrar
                  </button>
                  <button class="btn sm icon" title="Cancelar" onclick={() => (confirmDelete = null)}>
                    <Icon name="x" size={13} />
                  </button>
                {:else}
                  <button class="btn sm icon" title="Editar" onclick={() => startEdit(s)} disabled={pending === s.name}>
                    <Icon name="pencil" size={13} />
                  </button>
                  <button
                    class="btn sm icon danger"
                    title="Borrar"
                    onclick={() => (confirmDelete = s.name)}
                    disabled={pending === s.name}
                  >
                    <Icon name="trash" size={13} />
                  </button>
                {/if}
              </span>
            </div>
            <p class="desc">{s.description}</p>
            <p class="meta faint">
              {s.updatedAt > s.createdAt ? "Actualizada" : "Creada"}
              {ago(s.updatedAt)}{s.updatedAt > s.createdAt ? ` por ${s.updatedBy === "agent" ? "el agente" : "vos"}` : ""}
              · {s.content.length} caracteres
            </p>
            {#if expanded[s.name]}
              <div class="md-box"><Markdown source={s.content} /></div>
            {/if}
          </div>
        {/if}
      {/each}
    </div>
  {/if}
</SettingsSection>

<style>
  .small {
    font-size: 12.5px;
    line-height: 1.5;
    margin: 0;
  }
  .intro {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-bottom: 14px;
  }
  .toggle {
    all: unset;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    align-self: flex-start;
    font-size: 12px;
    cursor: pointer;
  }
  .toggle:hover {
    color: var(--text-dim);
  }
  .toggle:focus-visible,
  .open:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
    border-radius: 3px;
  }
  .toggle :global(.rot),
  .open :global(.rot) {
    transform: rotate(90deg);
  }
  .example {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 10px 12px;
    border: 1px dashed var(--border-strong);
    border-radius: var(--radius-sm);
  }
  .ex-head {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 8px;
    font-size: 12.5px;
    min-width: 0;
  }
  .name {
    font-family: var(--mono);
    font-size: 13px;
    color: var(--text);
    overflow-wrap: anywhere;
  }
  .md-box {
    margin-top: 6px;
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    background: var(--bg);
    border: 1px solid var(--border);
    font-size: 13px;
    max-height: 420px;
    overflow: auto;
    min-width: 0;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 12px;
  }
  .bar > span {
    margin-right: auto;
  }

  /* ---------- formulario ---------- */
  .editor {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 14px;
    margin-bottom: 12px;
    border: 1px solid var(--accent-ring);
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    min-width: 0;
  }
  .ed-title {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    font-size: 13.5px;
  }
  label:not(.switch) {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font-size: 12.5px;
    color: var(--text-dim);
    min-width: 0;
  }
  .lbl-row {
    display: flex;
    justify-content: space-between;
    gap: 8px;
  }
  .count {
    font-family: var(--mono);
    font-size: 11.5px;
  }
  .count.over {
    color: var(--danger);
  }
  .hint {
    font-size: 11.5px;
  }
  .hint code {
    font-family: var(--mono);
    color: var(--text-dim);
  }
  .area {
    height: auto;
    padding: 8px 10px;
    resize: vertical;
    font-size: 12.5px;
    line-height: 1.5;
    min-height: 160px;
  }
  .switch {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
    cursor: pointer;
  }
  .err {
    color: var(--danger);
    overflow-wrap: anywhere;
  }
  .ed-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }

  /* ---------- lista ---------- */
  .none {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding: 14px;
    border: 1px dashed var(--border);
    border-radius: var(--radius-sm);
  }
  .none > :global(svg) {
    color: var(--text-faint);
    flex-shrink: 0;
  }
  .list {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .skill {
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    min-width: 0;
  }
  .skill.fresh {
    border-color: var(--accent-ring);
  }
  .skill.off .name,
  .skill.off .desc {
    color: var(--text-faint);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .enable {
    margin: 0;
    flex-shrink: 0;
    cursor: pointer;
  }
  .open {
    all: unset;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    min-width: 0;
    cursor: pointer;
  }
  .open > :global(svg) {
    color: var(--text-faint);
    flex-shrink: 0;
  }
  .badges {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    margin-right: auto;
  }
  .badges .badge {
    height: 18px;
    font-size: 11px;
    padding: 0 6px;
  }
  .actions {
    display: flex;
    gap: 4px;
  }
  .desc {
    margin: 4px 0 0 21px;
    font-size: 13px;
    color: var(--text-dim);
    overflow-wrap: anywhere;
  }
  .meta {
    margin: 2px 0 0 21px;
    font-size: 11.5px;
  }
  .skill .md-box {
    margin-left: 21px;
  }
</style>

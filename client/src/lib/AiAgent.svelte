<script lang="ts">
  import { app } from "./store.svelte";
  import { chat } from "./chat.svelte";
  import { api } from "./api";
  import Icon from "./Icon.svelte";
  import SettingsSection from "./SettingsSection.svelte";
  import type { AgentProfile } from "./types";

  const EXAMPLE =
    "Sos mi asistente de sistemas. Hablás en español rioplatense, sos directo y conciso.\n" +
    "Conocés bien Linux, Rust y git. Antes de cambiar algo, explicás qué vas a hacer.";

  let form = $state<AgentProfile | null>(null);
  let saving = $state(false);

  // Copia editable cuando llegan (o cambian) los ajustes desde el worker.
  let saved = $derived(chat.settings?.agent ?? null);
  $effect(() => {
    if (saved && !form) form = { ...saved };
  });

  /** Lo que se edita acá (el modelo se cambia desde el chat). */
  const editable = (a: AgentProfile) => [a.name, a.profile, Number(a.contextLimit), Number(a.compactAt)];
  let dirty = $derived(!!form && !!saved && JSON.stringify(editable(form)) !== JSON.stringify(editable(saved)));

  // Modelo del agente: el guardado o, si todavía no hay, el que se usaría por defecto.
  let agentModel = $derived.by(() => {
    const s = chat.settings;
    if (!s) return null;
    const pid = s.agent.providerId ?? s.defaultProvider ?? s.providers[0]?.id ?? null;
    const p = s.providers.find((x) => x.id === pid);
    if (!p) return null;
    const model = (s.agent.providerId ? s.agent.model : null) || p.defaultModel || "";
    return { provider: p.name, model, fallback: !s.agent.providerId };
  });
  let initial = $derived(form?.name.trim().charAt(0).toUpperCase() || "C");

  async function save() {
    if (!form) return;
    saving = true;
    const s = await app.run(
      () =>
        api.aiSetAgent({
          name: form!.name.trim(),
          profile: form!.profile.trim(),
          contextLimit: Number(form!.contextLimit),
          compactAt: Number(form!.compactAt),
          // El modelo no se toca desde acá: se manda el actual tal cual.
          providerId: saved?.providerId ?? null,
          model: saved?.model ?? null,
        }),
      "Perfil del agente guardado",
    );
    saving = false;
    if (s) {
      chat.settings = s;
      form = { ...s.agent };
    }
  }
</script>

<SettingsSection icon="sparkles" title="Agente principal">
  {#snippet description()}
    Ceci tiene un solo chat con un agente. De base es servicial y con iniciativa: resuelve de punta a punta, avisa si ve algo raro en el servidor y te propone el siguiente paso o una rutina. Su nombre y tu perfil (rol, tono, cómo responder) van en las instrucciones de sistema de cada mensaje; si el perfil dice otra cosa, manda el perfil.
  {/snippet}

  {#if !form}
    <p class="faint">Conectate al worker para configurar el agente.</p>
  {:else}
    <div class="grid">
      <div class="name-row">
        <div class="avatar">{initial}</div>
        <label class="grow">
          <span>Nombre</span>
          <input class="input" bind:value={form.name} maxlength="40" placeholder="Ceci" />
        </label>
      </div>
      <div class="model-row">
        <Icon name="cpu" size={14} />
        <div class="model-text">
          <span>
            Modelo del agente:
            {#if agentModel}
              <strong>{agentModel.provider}</strong> · <span class="mono">{agentModel.model || "sin modelo"}</span>
              {#if agentModel.fallback}<span class="faint">(por defecto)</span>{/if}
            {:else}
              <span class="faint">ninguno (agregá un proveedor)</span>
            {/if}
          </span>
          <span class="faint small">
            Se cambia desde el selector del chat; lo usan también Telegram, las rutinas y el agente de seguridad.
          </span>
        </div>
      </div>
      <div class="limits">
        <label>
          <span>Límite de contexto</span>
          <div class="unit">
            <input class="input mono" type="number" min="8000" max="2000000" step="1000" bind:value={form.contextLimit} />
            <span class="faint">tokens</span>
          </div>
        </label>
        <label>
          <span>Compactar al llegar a</span>
          <div class="unit">
            <input class="input mono" type="number" min="4000" step="1000" bind:value={form.compactAt} />
            <span class="faint">tokens</span>
          </div>
        </label>
      </div>
      <label>
        <span>Perfil</span>
        <textarea class="input area" rows="6" bind:value={form.profile} placeholder={EXAMPLE}></textarea>
      </label>
      <p class="faint small">
        El historial completo queda guardado en el worker. Cuando el contexto pasa el umbral, el modelo resume la parte
        vieja y conserva literal lo más reciente (≈ un cuarto del umbral); nunca se le mandan más tokens que el límite
        (si hace falta se descartan los mensajes más viejos). Los tokens se estiman (≈ 3 caracteres por token, de más).
        Si la IA puede ejecutar comandos, sus instrucciones se agregan después del perfil.
      </p>
    </div>

    {#if Number(form.compactAt) >= Number(form.contextLimit)}
      <p class="warn small">La compactación tiene que empezar antes del límite de contexto.</p>
    {/if}
    <div class="actions">
      <button class="btn" onclick={() => (form = saved ? { ...saved } : form)} disabled={!dirty || saving}>
        Descartar
      </button>
      <button class="btn primary" onclick={save} disabled={!dirty || saving || !form.name.trim()}>Guardar</button>
    </div>
  {/if}
</SettingsSection>

<style>
  .small {
    font-size: 12px;
    margin: 0;
    line-height: 1.5;
  }
  .grid {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font-size: 12.5px;
    color: var(--text-dim);
  }
  .name-row {
    display: flex;
    align-items: flex-end;
    gap: 12px;
  }
  .avatar {
    width: 36px;
    height: 36px;
    flex-shrink: 0;
    display: grid;
    place-items: center;
    border-radius: 50%;
    background: var(--accent-soft);
    color: var(--accent);
    border: 1px solid color-mix(in srgb, var(--accent) 35%, transparent);
    font-weight: 700;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .model-row {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    font-size: 13px;
  }
  .model-row > :global(svg) {
    margin-top: 2px;
    color: var(--text-faint);
    flex-shrink: 0;
  }
  .model-text {
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .unit {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .unit input {
    width: 130px;
  }
  .limits {
    display: flex;
    gap: 16px;
    flex-wrap: wrap;
  }
  .area {
    height: auto;
    padding: 8px 10px;
    resize: vertical;
    font-family: inherit;
    line-height: 1.5;
  }
  .warn {
    color: var(--warn);
    margin-top: 10px;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 14px;
  }
</style>

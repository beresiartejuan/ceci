<script lang="ts">
  // Avisos efímeros (arriba a la derecha). Los dispara `app.toast(...)`.
  import { app } from "./store.svelte";
  import Icon from "./Icon.svelte";
</script>

<div class="toasts" aria-live="polite">
  {#each app.toasts as t (t.id)}
    <div class="toast {t.kind}" role={t.kind === "error" ? "alert" : "status"}>
      <Icon name={t.kind === "error" ? "alert" : "check"} size={15} />
      <span>{t.text}</span>
    </div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    top: 16px;
    right: 18px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    z-index: 60;
    pointer-events: none;
  }
  .toast {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    max-width: 380px;
    padding: 10px 14px;
    border-radius: var(--radius-sm);
    background: var(--bg-elev);
    border: 1px solid var(--border-strong);
    box-shadow: var(--shadow);
    font-size: 13px;
    animation: slide 0.18s ease-out;
    word-break: break-word;
  }
  .toast :global(svg) {
    flex-shrink: 0;
    margin-top: 2px;
  }
  .toast.ok :global(svg),
  .toast.info :global(svg) {
    color: var(--accent);
  }
  .toast.error {
    border-color: var(--danger);
  }
  .toast.error :global(svg) {
    color: var(--danger);
  }
  @keyframes slide {
    from {
      transform: translateY(-6px);
      opacity: 0;
    }
  }
</style>

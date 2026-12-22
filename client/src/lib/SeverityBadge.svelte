<script lang="ts">
  // Gravedad de un hallazgo (o riesgo general) como badge de color contenido.
  import { SEVERITY_LABEL, sevStyle } from "./securityUi";
  import type { SecuritySeverity } from "./types";

  let { severity, prefix = "", big = false }: { severity: SecuritySeverity; prefix?: string; big?: boolean } = $props();
</script>

<span class={["sev", severity, { big }]} style={sevStyle(severity)}>
  <span class="dot"></span>{prefix}{SEVERITY_LABEL[severity]}
</span>

<style>
  .sev {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 20px;
    padding: 0 8px;
    border-radius: 999px;
    font-size: 11.5px;
    font-weight: 600;
    white-space: nowrap;
    color: var(--c);
    background: var(--c-soft);
  }
  .sev.critical {
    box-shadow: inset 0 0 0 1px var(--c);
  }
  .dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--c);
    flex-shrink: 0;
  }
  .big {
    height: 28px;
    padding: 0 12px;
    font-size: 13.5px;
  }
  .big .dot {
    width: 8px;
    height: 8px;
  }
</style>

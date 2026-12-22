<script lang="ts">
  // Pestaña «Relevamiento»: lo que juntó la fase 1, sin IA.
  import SecurityFindings from "./SecurityFindings.svelte";
  import SecurityNetwork from "./SecurityNetwork.svelte";
  import SecurityProcesses from "./SecurityProcesses.svelte";
  import SecurityResources from "./SecurityResources.svelte";
  import SecuritySections from "./SecuritySections.svelte";
  import SettingsSection from "./SettingsSection.svelte";
  import type { ScanData } from "./types";

  let { data }: { data: ScanData } = $props();
</script>

<SettingsSection icon="list" title="Hallazgos por reglas">
  {#snippet description()}
    Lo que marcaron las reglas fijas del relevamiento, sin interpretación de la IA.
  {/snippet}
  <SecurityFindings findings={data.findings} empty="Las reglas fijas no encontraron nada." />
</SettingsSection>

{#if data.resources}<SecurityResources r={data.resources} />{/if}
{#if data.processes}<SecurityProcesses p={data.processes} />{/if}
{#if data.network}<SecurityNetwork n={data.network} />{/if}
{#if data.sections.length}<SecuritySections sections={data.sections} />{/if}

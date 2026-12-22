// Estado de la sección Seguridad: lista de escaneos y el escaneo abierto.
// No importa `app` (evita el ciclo con store.svelte.ts): los errores de
// acciones los muestra quien llama, con `app.run`.

import { api } from "./api";
import { errorMessage } from "./format";
import { isRunning } from "./securityUi";
import type { ScanStatus, SecurityScan, SecurityScanSummary } from "./types";

/**
 * Corre `fn` de a una por clave: si se pide mientras corre, se repite una
 * sola vez al terminar (los eventos de progreso llegan en ráfagas).
 */
class Coalescer {
  private busy = new Set<string>();
  private again = new Set<string>();

  async run(key: string, fn: () => Promise<void>) {
    if (this.busy.has(key)) {
      this.again.add(key);
      return;
    }
    this.busy.add(key);
    try {
      do {
        this.again.delete(key);
        await fn();
      } while (this.again.has(key));
    } finally {
      this.busy.delete(key);
    }
  }
}

class SecurityStore {
  list = $state<SecurityScanSummary[]>([]);
  listLoading = $state(false);
  listError = $state<string | null>(null);
  /** Ya se pidió la lista al menos una vez. */
  loaded = $state(false);

  /** Escaneo abierto en la vista. */
  selectedId = $state<string | null>(null);
  /** Escaneos completos ya pedidos, por id (sin proxy profundo: se reemplazan enteros). */
  scans = $state.raw<Record<string, SecurityScan>>({});
  scanError = $state<string | null>(null);

  /** Hay un pedido de inicio en curso. */
  starting = $state(false);

  running = $derived(this.list.find((s) => isRunning(s.status)) ?? null);
  selected = $derived(this.selectedId ? (this.scans[this.selectedId] ?? null) : null);

  private queue = new Coalescer();

  refreshList() {
    return this.queue.run("list", async () => {
      this.listLoading = true;
      try {
        this.list = await api.listSecurityScans();
        this.listError = null;
      } catch (e) {
        this.listError = errorMessage(e);
      } finally {
        this.listLoading = false;
        this.loaded = true;
      }
    });
  }

  fetchScan(id: string) {
    return this.queue.run(`scan:${id}`, async () => {
      try {
        const scan = await api.getSecurityScan(id);
        this.store(scan);
        if (id === this.selectedId) this.scanError = null;
        this.patchSummary(scan);
      } catch (e) {
        if (id === this.selectedId) this.scanError = errorMessage(e);
      }
    });
  }

  select(id: string | null) {
    if (this.selectedId === id) return;
    this.selectedId = id;
    this.scanError = null;
    // Uno terminado no cambia solo: alcanza con lo que ya se pidió.
    if (id && (!this.scans[id] || isRunning(this.scans[id].status))) this.fetchScan(id);
  }

  /** Estado conocido de un escaneo (para detectar cuándo termina). */
  statusOf(id: string): ScanStatus | null {
    return this.scans[id]?.status ?? this.list.find((s) => s.id === id)?.status ?? null;
  }

  /** Evento `securityScanChanged` del worker. */
  onChanged(id: string, status: ScanStatus) {
    const item = this.list.find((s) => s.id === id);
    if (item) item.status = status;
    if (id === this.selectedId) this.fetchScan(id);
    else this.forget(id); // quedó viejo: se vuelve a pedir al abrirlo
    this.refreshList();
  }

  /** Al reconectar: lo que haya cambiado mientras no llegaban eventos. */
  resync() {
    this.refreshList();
    if (this.selectedId) this.fetchScan(this.selectedId);
  }

  async start(analyze: boolean) {
    this.starting = true;
    try {
      const scan = await api.startSecurityScan(analyze);
      this.store(scan);
      this.selectedId = scan.id;
      this.scanError = null;
      this.refreshList();
      return scan;
    } finally {
      this.starting = false;
    }
  }

  async reanalyze(id: string) {
    const scan = await api.analyzeSecurityScan(id);
    this.store(scan);
    this.patchSummary(scan);
    this.refreshList();
  }

  async cancel(id: string) {
    await api.cancelSecurityScan(id);
    this.fetchScan(id);
    this.refreshList();
  }

  async remove(id: string) {
    await api.deleteSecurityScan(id);
    this.forget(id);
    this.list = this.list.filter((s) => s.id !== id);
    if (this.selectedId === id) this.selectedId = null;
    this.refreshList();
  }

  private store(scan: SecurityScan) {
    this.scans = { ...this.scans, [scan.id]: scan };
  }

  private forget(id: string) {
    if (!(id in this.scans)) return;
    const { [id]: _, ...rest } = this.scans;
    this.scans = rest;
  }

  /** Actualiza el estado en la lista sin esperar a pedirla de nuevo. */
  private patchSummary(scan: SecurityScan) {
    const item = this.list.find((s) => s.id === scan.id);
    if (item) {
      item.status = scan.status;
      item.finishedAt = scan.finishedAt ?? null;
    }
  }
}

export const security = new SecurityStore();

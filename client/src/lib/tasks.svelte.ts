// Tareas en segundo plano (pi y procesos largos): lista, la seleccionada con
// el final de su registro, y el estado de pi. Los pedidos se agrupan: como
// mucho uno en vuelo por cosa, y si llegan más eventos mientras tanto se
// vuelve a pedir una sola vez al terminar.

import { api } from "./api";
import { errorMessage } from "./format";
import type { PiStatus, Task, TaskDetail, TaskState } from "./types";

/** Cuánto del final del registro se pide (bytes). */
export const LOG_TAIL = 200_000;

export const STATE_LABEL: Record<TaskState, string> = {
  running: "corriendo",
  done: "terminó bien",
  failed: "falló",
  cancelled: "cancelada",
  timedOut: "se cortó por tiempo",
  interrupted: "interrumpida",
};

/** Ícono y tono de cada estado. */
export const STATE_STYLE: Record<TaskState, { icon: string; kind: string }> = {
  running: { icon: "loader", kind: "info" },
  done: { icon: "check", kind: "accent" },
  failed: { icon: "alert", kind: "danger" },
  cancelled: { icon: "x", kind: "" },
  timedOut: { icon: "clock", kind: "danger" },
  interrupted: { icon: "alert", kind: "warn" },
};

export const KIND_LABEL = { pi: "pi", command: "proceso" } as const;

/** Rutas del HOME abreviadas con `~` (`/home/juan/code` → `~/code`). */
export function shortPath(p: string): string {
  return p.replace(/^\/(?:home|Users)\/[^/]+(?=\/|$)/, "~").replace(/^\/root(?=\/|$)/, "~");
}

/** Duración legible: 45 s, 3 min, 1 h 20 min. */
export function formatDuration(secs: number): string {
  const s = Math.max(0, Math.round(secs));
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} min`;
  const h = Math.floor(m / 60);
  return m % 60 ? `${h} h ${m % 60} min` : `${h} h`;
}

export function formatCost(usd: number): string {
  return `$${usd < 1 ? usd.toFixed(4) : usd.toFixed(2)}`;
}

/** Pedido agrupado: uno en vuelo; si se pide de nuevo mientras tanto, se repite una vez al final. */
function coalesced(fn: () => Promise<void>): () => Promise<void> {
  let inFlight: Promise<void> | null = null;
  let again = false;
  const run = async (): Promise<void> => {
    if (inFlight) {
      again = true;
      return inFlight;
    }
    inFlight = (async () => {
      try {
        do {
          again = false;
          await fn();
        } while (again);
      } finally {
        inFlight = null;
      }
    })();
    return inFlight;
  };
  return run;
}

class TasksStore {
  list = $state<Task[] | null>(null);
  error = $state<string | null>(null);
  loading = $state(false);

  /** Tarea abierta en el panel de detalle. */
  selected = $state<string | null>(null);
  detail = $state<TaskDetail | null>(null);
  detailError = $state<string | null>(null);
  /** La vista de Tareas está abierta (sólo entonces se sigue el registro). */
  visible = $state(false);

  pi = $state<PiStatus | null>(null);
  piError = $state<string | null>(null);
  piLoading = $state(false);

  running = $derived((this.list ?? []).filter((t) => t.state === "running").length);

  /** Avisa (toast) cuando termina una tarea que se vio corriendo. */
  onFinished: ((t: Task) => void) | null = null;

  refresh = coalesced(async () => {
    this.loading = true;
    try {
      const list = await api.listTasks();
      this.notifyFinished(list);
      this.list = list;
      this.error = null;
      if (this.selected && !list.some((t) => t.id === this.selected)) {
        this.selected = null;
        this.detail = null;
      }
    } catch (e) {
      this.error = errorMessage(e);
    } finally {
      this.loading = false;
    }
  });

  refreshDetail = coalesced(async () => {
    const id = this.selected;
    if (!id) return;
    try {
      const d = await api.getTask(id, LOG_TAIL);
      if (this.selected !== id) return;
      this.detail = d;
      this.detailError = null;
      this.patch(d.task);
    } catch (e) {
      if (this.selected === id) this.detailError = errorMessage(e);
    }
  });

  refreshPi = coalesced(async () => {
    this.piLoading = true;
    try {
      this.pi = await api.piStatus();
      this.piError = null;
    } catch (e) {
      this.piError = errorMessage(e);
    } finally {
      this.piLoading = false;
    }
  });

  /** Evento `tasksChanged` (id null = cambió la lista). */
  onChanged(id: string | null | undefined) {
    const known = !!id && !!this.list?.some((t) => t.id === id);
    if (id && known && this.visible && id === this.selected) {
      // La seleccionada: el detalle trae la tarea, no hace falta la lista.
      this.refreshDetail();
      return;
    }
    this.refresh();
    if (this.visible && this.selected && (!id || id === this.selected)) this.refreshDetail();
  }

  select(id: string | null) {
    if (this.selected === id) return;
    this.selected = id;
    this.detail = null;
    this.detailError = null;
    if (id && this.visible) this.refreshDetail();
  }

  /** Reemplaza una tarea de la lista con su versión nueva. */
  private patch(task: Task) {
    if (!this.list) return;
    const i = this.list.findIndex((t) => t.id === task.id);
    if (i < 0) return;
    const prev = this.list[i];
    if (prev.state === "running" && task.state !== "running") this.onFinished?.(task);
    this.list[i] = task;
  }

  private notifyFinished(next: Task[]) {
    if (!this.list || !this.onFinished) return;
    const before = new Map(this.list.map((t) => [t.id, t.state]));
    for (const t of next) {
      if (before.get(t.id) === "running" && t.state !== "running") this.onFinished(t);
    }
  }

  /** Agrega o reemplaza una tarea recién lanzada. */
  upsert(task: Task) {
    const others = (this.list ?? []).filter((t) => t.id !== task.id);
    this.list = [task, ...others];
  }

  remove(id: string) {
    if (this.list) this.list = this.list.filter((t) => t.id !== id);
    if (this.selected === id) this.select(null);
  }
}

export const tasks = new TasksStore();

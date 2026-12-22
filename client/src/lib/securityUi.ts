// Textos, orden y formatos de la sección Seguridad.

import type { CheckStatus, NetScope, ScanStatus, SecurityFinding, SecuritySeverity, StepState } from "./types";

/** De menor a mayor, igual que `counts` en la lista de escaneos. */
export const SEVERITIES: SecuritySeverity[] = ["info", "low", "medium", "high", "critical"];

export const SEVERITY_LABEL: Record<SecuritySeverity, string> = {
  info: "informativo",
  low: "bajo",
  medium: "medio",
  high: "alto",
  critical: "crítico",
};

export const STATUS_LABEL: Record<ScanStatus, string> = {
  collecting: "relevando",
  analyzing: "analizando",
  done: "terminado",
  failed: "falló",
  cancelled: "cancelado",
};

export const STEP_LABEL: Record<StepState, string> = {
  pending: "pendiente",
  running: "en curso",
  done: "listo",
  skipped: "omitido",
  failed: "falló",
};

export const SCOPE_LABEL: Record<NetScope, string> = {
  loopback: "sólo local",
  tailscale: "Tailscale",
  lan: "red local",
  all: "todas las interfaces",
  public: "IP pública",
};

/** Alcances que exponen algo más allá de la máquina y Tailscale. */
export const EXPOSED_SCOPES: NetScope[] = ["all", "lan", "public"];

export const CHECK_LABEL: Record<CheckStatus, string> = {
  ok: "bien",
  warn: "revisar",
  bad: "mal",
  info: "dato",
};

export const CATEGORY_LABEL: Record<string, string> = {
  red: "Red",
  procesos: "Procesos",
  recursos: "Recursos",
  usuarios: "Usuarios",
  ssh: "SSH",
  persistencia: "Persistencia",
  paquetes: "Paquetes",
  kernel: "Kernel",
  archivos: "Archivos",
  escritorio: "Escritorio",
  sistema: "Sistema",
};

export const isRunning = (s: ScanStatus) => s === "collecting" || s === "analyzing";

const rank = (s: SecuritySeverity) => SEVERITIES.indexOf(s);

/** Más graves primero; a igual gravedad, por categoría y título. */
export function sortFindings(list: SecurityFinding[]): SecurityFinding[] {
  return [...list].sort(
    (a, b) => rank(b.severity) - rank(a.severity) || a.category.localeCompare(b.category) || a.title.localeCompare(b.title),
  );
}

/** Fecha y hora de un instante en milisegundos Unix. */
export function formatMs(ms: number | null | undefined): string {
  if (!ms) return "—";
  return new Date(ms).toLocaleString("es-AR", { dateStyle: "medium", timeStyle: "short" });
}

/** Sólo la hora (con segundos) de un instante en milisegundos Unix. */
export function formatClock(ms: number): string {
  return new Date(ms).toLocaleTimeString("es-AR", { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}

/** Duración legible: "45 s", "2 min 10 s", "1 h 5 min". */
export function formatDuration(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  if (m < 60) return s % 60 ? `${m} min ${s % 60} s` : `${m} min`;
  const h = Math.floor(m / 60);
  if (h < 48) return m % 60 ? `${h} h ${m % 60} min` : `${h} h`;
  const d = Math.floor(h / 24);
  return h % 24 ? `${d} días ${h % 24} h` : `${d} días`;
}

export const nf = (n: number, digits = 1) => n.toLocaleString("es-AR", { maximumFractionDigits: digits });

/** Megabytes legibles: 512 → "512 MB", 2048 → "2 GB". */
export function formatMb(mb: number): string {
  if (mb < 1024) return `${nf(mb, 0)} MB`;
  if (mb < 1024 * 1024) return `${nf(mb / 1024)} GB`;
  return `${nf(mb / 1024 / 1024)} TB`;
}

/** Variables `--c` y `--c-soft` con el color de una gravedad (para `style`). */
export const sevStyle = (s: SecuritySeverity) => `--c: var(--sev-${s}); --c-soft: var(--sev-${s}-soft)`;

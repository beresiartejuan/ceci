// Ayudas para las rutinas: armar y leer expresiones cron de los presets del
// formulario y describir disparadores en español (sólo para mostrar; el
// worker tiene la última palabra con `/api/routines/preview`).

import type { AppEvent, RoutineInput, RoutineTrigger } from "./types";

export const EVENT_LABELS: Record<AppEvent, string> = {
  systemBoot: "al prender la máquina del servidor",
  workerStarted: "al arrancar el worker (también al reiniciarlo)",
  appOpened: "cada vez que se abre la app",
  firstOpenOfDay: "la primera vez que se abre la app en el día",
  powerOff: "al apagar el servidor desde la app",
};

export const EVENTS = Object.keys(EVENT_LABELS) as AppEvent[];

/** Días de la semana como los usa cron (0 = domingo). */
export const WEEKDAYS = ["domingo", "lunes", "martes", "miércoles", "jueves", "viernes", "sábado"];
const WEEKDAYS_PLURAL = ["los domingos", "los lunes", "los martes", "los miércoles", "los jueves", "los viernes", "los sábados"];

export type Preset = "daily" | "weekdays" | "weekly" | "hours" | "cron";

export interface Schedule {
  preset: Preset;
  /** "HH:MM" */
  time: string;
  weekday: number;
  hours: number;
  cron: string;
}

export const DEFAULT_SCHEDULE: Schedule = { preset: "daily", time: "09:00", weekday: 1, hours: 2, cron: "0 9 * * *" };

const pad = (n: number) => String(n).padStart(2, "0");

/** Arma la expresión cron (5 campos) de un preset. */
export function buildCron(s: Schedule): string {
  const [h, m] = s.time.split(":").map((x) => Number(x) || 0);
  switch (s.preset) {
    case "daily":
      return `${m} ${h} * * *`;
    case "weekdays":
      return `${m} ${h} * * 1-5`;
    case "weekly":
      return `${m} ${h} * * ${s.weekday}`;
    case "hours": {
      const n = Math.min(23, Math.max(1, Math.round(s.hours) || 1));
      return n === 1 ? "0 * * * *" : `0 */${n} * * *`;
    }
    case "cron":
      return s.cron.trim();
  }
}

/** Reconoce los presets en una expresión cron; si no encaja, queda como avanzada. */
export function parseCron(cron: string): Schedule {
  const c = cron.trim().replace(/\s+/g, " ");
  const base = { ...DEFAULT_SCHEDULE, cron: c };
  const time = (m: string, h: string) => `${pad(Number(h))}:${pad(Number(m))}`;
  let r = c.match(/^(\d{1,2}) (\d{1,2}) \* \* \*$/);
  if (r && Number(r[1]) < 60 && Number(r[2]) < 24) return { ...base, preset: "daily", time: time(r[1], r[2]) };
  r = c.match(/^(\d{1,2}) (\d{1,2}) \* \* 1-5$/);
  if (r && Number(r[1]) < 60 && Number(r[2]) < 24) return { ...base, preset: "weekdays", time: time(r[1], r[2]) };
  r = c.match(/^(\d{1,2}) (\d{1,2}) \* \* ([0-7])$/);
  if (r && Number(r[1]) < 60 && Number(r[2]) < 24)
    return { ...base, preset: "weekly", time: time(r[1], r[2]), weekday: Number(r[3]) % 7 };
  if (c === "0 * * * *") return { ...base, preset: "hours", hours: 1 };
  r = c.match(/^0 \*\/(\d{1,2}) \* \* \*$/);
  if (r && Number(r[1]) >= 1 && Number(r[1]) <= 23) return { ...base, preset: "hours", hours: Number(r[1]) };
  return { ...base, preset: "cron" };
}

/** Descripción legible de una expresión cron (los presets; el resto, tal cual). */
export function describeCron(cron: string): string {
  const s = parseCron(cron);
  switch (s.preset) {
    case "daily":
      return `todos los días a las ${s.time}`;
    case "weekdays":
      return `días hábiles a las ${s.time}`;
    case "weekly":
      return `${WEEKDAYS_PLURAL[s.weekday]} a las ${s.time}`;
    case "hours":
      return s.hours === 1 ? "cada hora" : `cada ${s.hours} horas`;
    case "cron":
      return `cron ${s.cron}`;
  }
}

export function describeTrigger(t: RoutineTrigger): string {
  switch (t.type) {
    case "schedule":
      return describeCron(t.cron);
    case "once":
      return `una vez, el ${formatWhen(t.at)}`;
    case "event":
      return EVENT_LABELS[t.event] ?? t.event;
  }
}

/** Fecha y hora local, corta ("lun 22 dic, 09:00"). */
export function formatWhen(unix: number): string {
  return new Date(unix * 1000).toLocaleString("es", {
    weekday: "short",
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
  });
}

/** `YYYY-MM-DDTHH:MM` (para `<input type="datetime-local">`) ↔ segundos Unix, en hora local. */
export function toLocalInput(unix: number): string {
  const d = new Date(unix * 1000);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function fromLocalInput(value: string): number | null {
  if (!value) return null;
  const ms = new Date(value).getTime();
  return Number.isNaN(ms) ? null : Math.floor(ms / 1000);
}

/** Ejemplos para arrancar (se pueden editar antes de guardar). */
export const EXAMPLES: (RoutineInput & { icon: string })[] = [
  {
    icon: "sparkles",
    name: "Resumen del día",
    task: "Contame el estado del servidor: espacio en disco, servicios caídos y repos con cambios sin subir.",
    trigger: { type: "event", event: "firstOpenOfDay" },
    enabled: true,
    channel: "app",
  },
  {
    icon: "branch",
    name: "Chequeo semanal de repos",
    task: "Revisá los repos del worker: cuáles están atrasados respecto de GitHub, cuáles tienen cambios sin commitear y cuáles commits sin subir. Haceme un resumen corto.",
    trigger: { type: "schedule", cron: "0 10 * * 1" },
    enabled: true,
    channel: "app",
  },
  {
    icon: "power",
    name: "Antes de apagar",
    task: "Fijate que no haya repos con cambios sin commitear y avisame en el chat.",
    trigger: { type: "event", event: "powerOff" },
    enabled: true,
    channel: "app",
  },
];

/** Rutina de buenos días por Telegram al prender el servidor (acceso rápido en Ajustes → Telegram). */
export const GOOD_MORNING: RoutineInput = {
  name: "Buenos días",
  task:
    "Saludame con un buenos días corto desde el servidor, pensado para leer en el teléfono. " +
    "Contame en pocas líneas cómo está el servidor: hace cuánto está prendido (uptime), cuánto espacio libre queda en disco " +
    "y, si se puede ver rápido, si hay actualizaciones pendientes. Si alguna rutina falló hace poco o quedó algo pendiente, " +
    "mencionalo en una línea. Terminá con una pregunta amable sobre qué hay para hacer hoy. " +
    "Nada de tablas ni bloques largos: mensajes cortos y claros.",
  trigger: { type: "event", event: "systemBoot" },
  enabled: true,
  channel: "telegram",
};

/** Ya hay una rutina que responde por Telegram al prender la máquina. */
export const isGoodMorning = (r: { trigger: RoutineTrigger; channel: RoutineInput["channel"] }) =>
  r.trigger.type === "event" && r.trigger.event === "systemBoot" && r.channel === "telegram";

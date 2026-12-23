// Estado global de la app (Svelte 5 runes).

import { listen } from "@tauri-apps/api/event";
import { api } from "./api";
import { chat } from "./chat.svelte";
import { security } from "./security.svelte";
import { tasks, STATE_LABEL } from "./tasks.svelte";
import { isRunning } from "./securityUi";
import { errorMessage } from "./format";
import type {
  Job,
  LocalRepo,
  RemoteRepo,
  Routine,
  SandboxStatus,
  Settings,
  Skill,
  TelegramStatus,
  WorkerEvent,
  WorkerStatus,
} from "./types";

export type View = "local" | "github" | "files" | "chat" | "routines" | "tasks" | "security" | "settings";

/** Secciones de Ajustes (null = la grilla de accesos rápidos). */
export type SettingsTab =
  | "worker"
  | "repos"
  | "github"
  | "telegram"
  | "providers"
  | "agent"
  | "memory"
  | "skills"
  | "tools"
  | "web"
  | "tasks"
  | "sandbox";

const SKILLS_SEEN_KEY = "ceci.skillsSeenAt";

function readSeen(): number {
  try {
    return Number(localStorage.getItem(SKILLS_SEEN_KEY)) || 0;
  } catch {
    return 0;
  }
}

interface Toast {
  id: number;
  kind: "ok" | "error" | "info";
  text: string;
}

class AppStore {
  view = $state<View>("local");
  /** Sección abierta en Ajustes; se conserva al cambiar de vista. */
  settingsTab = $state<SettingsTab | null>(null);
  settings = $state<Settings | null>(null);
  connected = $state<boolean | null>(null);
  status = $state<WorkerStatus | null>(null);

  repos = $state<LocalRepo[]>([]);
  reposLoading = $state(false);
  reposError = $state<string | null>(null);

  owners = $state<string[]>([]);
  owner = $state<string>("");
  remote = $state<RemoteRepo[]>([]);
  remoteLoading = $state(false);
  remoteError = $state<string | null>(null);
  /** Ya se intentó cargar la lista de GitHub (evita reintentos en loop). */
  remoteLoaded = $state(false);

  /** Operaciones en curso (clone, pull, login). Las terminadas se avisan con un toast y se descartan. */
  jobs = $state<Job[]>([]);

  routines = $state<Routine[]>([]);
  routinesLoading = $state(false);
  routinesError = $state<string | null>(null);
  /** Ya se avisó al worker que se abrió la app (una vez por arranque). */
  private openedSent = false;

  /** Qué soporta el worker para aislar comandos (con una prueba real). */
  sandbox = $state<SandboxStatus | null>(null);
  sandboxLoading = $state(false);
  sandboxError = $state<string | null>(null);
  private sandboxSeq = 0;

  /** Conexión con Telegram (bot, cuenta vinculada, ajustes). */
  telegram = $state<TelegramStatus | null>(null);
  telegramError = $state<string | null>(null);
  private telegramSeq = 0;

  /** Mini skills del agente (convenciones en markdown). */
  skills = $state<Skill[] | null>(null);
  skillsError = $state<string | null>(null);
  private skillsSeq = 0;
  /** Hasta cuándo (segundos Unix) ya viste las skills: lo posterior del agente es "nuevo". */
  skillsSeenAt = $state(readSeen());

  toasts = $state<Toast[]>([]);
  private toastId = 0;

  /** Repos locales indexados por "owner/name" para cruzar con GitHub. */
  localKeys = $derived(new Set(this.repos.map((r) => `${r.owner}/${r.name}`.toLowerCase())));
  loginJob = $derived(this.jobs.find((j) => j.kind.type === "login" && j.state.type === "running") ?? null);

  async init() {
    this.settings = await api.getSettings();
    if (!this.settings.workerUrl) {
      // Primer arranque: hay que decirle al cliente dónde está el worker.
      this.openSettings("worker");
      this.connected = false;
    }
    await listen<{ connected: boolean }>("connection", (e) => {
      const was = this.connected;
      this.connected = e.payload.connected;
      if (e.payload.connected) this.notifyOpened();
      if (e.payload.connected && was !== true) this.refreshAll();
    });
    tasks.onFinished = (t) => {
      // En la vista de Tareas ya se ve; afuera, un aviso.
      if (this.view === "tasks") return;
      const text = `Tarea «${t.title}»: ${STATE_LABEL[t.state]}`;
      this.toast(t.state === "done" ? "ok" : t.state === "cancelled" ? "info" : "error", text);
    };
    await listen<WorkerEvent>("worker-event", (e) => this.onEvent(e.payload));
    this.refreshAll();
  }

  private onEvent(ev: WorkerEvent) {
    switch (ev.type) {
      case "job":
        this.upsertJob(ev.job);
        break;
      case "reposChanged":
        this.refreshRepos();
        break;
      case "authChanged":
        this.refreshStatus();
        this.owners = [];
        this.remote = [];
        this.remoteLoaded = false;
        if (this.view === "github") this.refreshRemote();
        break;
      case "configChanged":
        this.refreshStatus();
        break;
      case "routinesChanged":
        this.refreshRoutines();
        break;
      case "telegramChanged":
        this.refreshTelegram();
        break;
      case "skillsChanged":
        this.refreshSkills();
        break;
      case "tasksChanged":
        tasks.onChanged(ev.id);
        break;
      case "chatChanged":
        // `loadChat` no hace nada mientras llega una respuesta pedida desde acá.
        chat.loadChat();
        break;
      case "routineStarted": {
        // Las de Telegram no ocupan el chat de la app.
        const inTelegram = this.channelOf(ev.id) === "telegram";
        if (!inTelegram) chat.routine = { id: ev.id, name: ev.name };
        this.toast(
          "info",
          `${chat.agentName} está corriendo la rutina «${ev.name}»${inTelegram ? " (responde en Telegram)" : ""}`,
        );
        break;
      }
      case "routineFinished": {
        const where = this.channelOf(ev.id) === "telegram" ? "en Telegram" : "en el chat";
        if (chat.routine?.id === ev.id) chat.routine = null;
        if (ev.ok) this.toast("ok", `${chat.agentName} terminó la rutina «${ev.name}»: el resultado está ${where}`);
        else this.toast("error", `La rutina «${ev.name}» falló${ev.error ? `: ${ev.error}` : ""}`);
        chat.loadChat();
        this.refreshRoutines();
        break;
      }
      case "securityScanChanged": {
        const prev = security.statusOf(ev.id);
        security.onChanged(ev.id, ev.status);
        // Si terminó mientras mirabas otra cosa, se avisa.
        if (prev && isRunning(prev) && !isRunning(ev.status) && this.view !== "security") {
          if (ev.status === "done") this.toast("ok", "Terminó el escaneo de seguridad: el informe está en Seguridad");
          else if (ev.status === "failed") this.toast("error", "El escaneo de seguridad falló: mirá el detalle en Seguridad");
        }
        break;
      }
    }
  }

  /** Dónde responde una rutina (las desconocidas, en la app). */
  private channelOf(id: string) {
    return this.routines.find((r) => r.id === id)?.channel ?? "app";
  }

  /** Avisa al worker que se abrió la app, la primera vez que hay conexión. */
  private notifyOpened() {
    if (this.openedSent) return;
    this.openedSent = true;
    api
      .appOpened()
      .then((r) => console.info("app abierta:", r))
      .catch((e) => {
        const msg = errorMessage(e);
        console.warn("no se pudo avisar que se abrió la app:", msg);
        // Si ni siquiera llegó al worker, se reintenta en la próxima conexión.
        if (msg.startsWith("no se pudo conectar")) this.openedSent = false;
      });
  }

  upsertJob(job: Job) {
    const prev = this.jobs.find((j) => j.id === job.id);
    const others = this.jobs.filter((j) => j.id !== job.id);
    if (job.state.type === "running") {
      this.jobs = [job, ...others];
      return;
    }
    this.jobs = others;
    if (prev) {
      const label = jobLabel(job);
      if (job.state.type === "succeeded") this.toast("ok", `${label}: listo`);
      else this.toast("error", `${label}: ${job.state.error}`);
    }
  }

  jobFor(owner: string, name: string): Job | undefined {
    return this.jobs.find(
      (j) => j.state.type === "running" && j.kind.type !== "login" && j.kind.owner === owner && j.kind.name === name,
    );
  }

  async refreshAll() {
    if (!this.settings?.workerUrl) return;
    await this.refreshStatus();
    this.refreshRepos();
    this.refreshRoutines(true);
    this.refreshTelegram();
    this.refreshSkills();
    tasks.refresh();
    security.resync();
    api.listJobs().then((j) => (this.jobs = j.filter((x) => x.state.type === "running"))).catch(() => {});
    if (this.view === "github") this.refreshRemote();
  }

  async refreshStatus() {
    try {
      this.status = await api.status();
      this.connected = true;
      this.notifyOpened();
    } catch (e) {
      this.status = null;
      this.connected = false;
    }
  }

  async refreshRepos() {
    this.reposLoading = true;
    try {
      this.repos = await api.listRepos();
      this.reposError = null;
    } catch (e) {
      this.reposError = errorMessage(e);
    } finally {
      this.reposLoading = false;
    }
  }

  /**
   * Recarga las rutinas. Una que empezó y no terminó está corriendo: el chat
   * queda ocupado. Con `sync` (al reconectar) también se libera si ya no hay
   * ninguna, por si se perdió el evento de fin.
   */
  async refreshRoutines(sync = false) {
    this.routinesLoading = true;
    try {
      this.routines = await api.listRoutines();
      this.routinesError = null;
      const running = this.routines.find((r) => r.channel !== "telegram" && r.lastRun && !r.lastRun.finishedAt);
      if (running) chat.routine = { id: running.id, name: running.name };
      else if (sync) chat.routine = null;
    } catch (e) {
      this.routinesError = errorMessage(e);
    } finally {
      this.routinesLoading = false;
    }
  }

  async refreshRemote() {
    if (!this.status?.gh.loggedIn) return;
    this.remoteLoading = true;
    this.remoteLoaded = true;
    try {
      if (!this.owners.length) {
        this.owners = await api.listOwners();
        if (!this.owner || !this.owners.includes(this.owner)) this.owner = this.owners[0] ?? "";
      }
      this.remote = await api.listRemoteRepos(this.owner || undefined);
      this.remoteError = null;
    } catch (e) {
      this.remoteError = errorMessage(e);
    } finally {
      this.remoteLoading = false;
    }
  }

  /** Recarga el estado de Telegram; si se pide de nuevo, gana la última respuesta. */
  async refreshTelegram() {
    if (!this.settings?.workerUrl) return;
    const seq = ++this.telegramSeq;
    try {
      const st = await api.telegramStatus();
      if (seq !== this.telegramSeq) return;
      this.telegram = st;
      this.telegramError = null;
    } catch (e) {
      if (seq !== this.telegramSeq) return;
      this.telegramError = errorMessage(e);
    }
  }

  /** Recarga las skills; si se pide de nuevo, gana la última respuesta. */
  async refreshSkills() {
    if (!this.settings?.workerUrl) return;
    const seq = ++this.skillsSeq;
    try {
      const list = await api.listSkills();
      if (seq !== this.skillsSeq) return;
      this.skills = list;
      this.skillsError = null;
    } catch (e) {
      if (seq !== this.skillsSeq) return;
      this.skillsError = errorMessage(e);
    }
  }

  /** Marca como vistas las skills hasta ahora (lo que hizo el agente deja de ser "nuevo"). */
  markSkillsSeen() {
    const now = Math.floor(Date.now() / 1000);
    const latest = Math.max(now, ...(this.skills ?? []).map((s) => s.updatedAt));
    this.skillsSeenAt = latest;
    try {
      localStorage.setItem(SKILLS_SEEN_KEY, String(latest));
    } catch {
      /* sin almacenamiento: sólo dura esta sesión */
    }
  }

  /** Abre Ajustes en una sección (o en la grilla de accesos rápidos). */
  openSettings(tab: SettingsTab | null = null) {
    this.settingsTab = tab;
    this.view = "settings";
  }

  /** Abre una tarea en la vista de Tareas. */
  openTask(id: string) {
    tasks.select(id);
    this.view = "tasks";
  }

  /** Pide el estado del aislamiento; si se pide de nuevo, gana la última respuesta. */
  async refreshSandbox() {
    if (!this.connected) return;
    const seq = ++this.sandboxSeq;
    this.sandboxLoading = true;
    try {
      const st = await api.aiSandboxStatus();
      if (seq !== this.sandboxSeq) return;
      this.sandbox = st;
      this.sandboxError = null;
    } catch (e) {
      if (seq !== this.sandboxSeq) return;
      this.sandboxError = errorMessage(e);
    } finally {
      if (seq === this.sandboxSeq) this.sandboxLoading = false;
    }
  }

  /** Ejecuta una acción mostrando el error como toast. */
  async run<T>(fn: () => Promise<T>, okText?: string): Promise<T | undefined> {
    try {
      const r = await fn();
      if (okText) this.toast("ok", okText);
      return r;
    } catch (e) {
      this.toast("error", errorMessage(e));
    }
  }

  async clone(owner: string, name: string) {
    const job = await this.run(() => api.cloneRepo(owner, name));
    if (job) this.upsertJob(job);
  }

  async pull(owner: string, name: string) {
    const job = await this.run(() => api.pullRepo(owner, name));
    if (job) this.upsertJob(job);
  }

  async remove(owner: string, name: string) {
    await this.run(() => api.deleteRepo(owner, name), `${owner}/${name} borrado del worker`);
  }

  toast(kind: Toast["kind"], text: string) {
    const id = ++this.toastId;
    this.toasts = [...this.toasts, { id, kind, text }];
    setTimeout(() => (this.toasts = this.toasts.filter((t) => t.id !== id)), kind === "error" ? 8000 : 4000);
  }
}

export function jobLabel(job: Job): string {
  switch (job.kind.type) {
    case "clone":
      return `Descargar ${job.kind.owner}/${job.kind.name}`;
    case "pull":
      return `Actualizar ${job.kind.owner}/${job.kind.name}`;
    case "login":
      return "Login en GitHub";
  }
}

export const app = new AppStore();

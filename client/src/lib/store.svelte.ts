// Estado global de la app (Svelte 5 runes).

import { listen } from "@tauri-apps/api/event";
import { api } from "./api";
import { errorMessage } from "./format";
import type { Job, LocalRepo, RemoteRepo, Settings, WorkerEvent, WorkerStatus } from "./types";

export type View = "local" | "github" | "files" | "chat" | "settings";

interface Toast {
  id: number;
  kind: "ok" | "error" | "info";
  text: string;
}

class AppStore {
  view = $state<View>("local");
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
  toasts = $state<Toast[]>([]);
  private toastId = 0;

  /** Repos locales indexados por "owner/name" para cruzar con GitHub. */
  localKeys = $derived(new Set(this.repos.map((r) => `${r.owner}/${r.name}`.toLowerCase())));
  loginJob = $derived(this.jobs.find((j) => j.kind.type === "login" && j.state.type === "running") ?? null);

  async init() {
    this.settings = await api.getSettings();
    if (!this.settings.workerUrl) {
      // Primer arranque: hay que decirle al cliente dónde está el worker.
      this.view = "settings";
      this.connected = false;
    }
    await listen<{ connected: boolean }>("connection", (e) => {
      const was = this.connected;
      this.connected = e.payload.connected;
      if (e.payload.connected && was !== true) this.refreshAll();
    });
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
    }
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
    api.listJobs().then((j) => (this.jobs = j.filter((x) => x.state.type === "running"))).catch(() => {});
    if (this.view === "github") this.refreshRemote();
  }

  async refreshStatus() {
    try {
      this.status = await api.status();
      this.connected = true;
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

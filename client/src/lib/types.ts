// Espejo en TypeScript de `crates/protocol` (serializado en camelCase).

export interface Settings {
  workerUrl: string | null;
}

export interface WorkerStatus {
  hostname: string;
  version: string;
  githubRoot: string | null;
  rootExists: boolean;
  gitVersion: string | null;
  gh: GhStatus;
  disk: DiskInfo | null;
}

export interface GhStatus {
  installed: boolean;
  version: string | null;
  loggedIn: boolean;
  account: string | null;
}

export interface DiskInfo {
  totalBytes: number;
  availableBytes: number;
}

export interface WorkerConfig {
  githubRoot: string | null;
}

export interface CommitInfo {
  hash: string;
  shortHash: string;
  subject: string;
  author: string;
  date: string;
}

export interface LocalRepo {
  owner: string;
  name: string;
  path: string;
  sizeBytes: number;
  branch: string | null;
  upstream: string | null;
  ahead: number | null;
  behind: number | null;
  changedFiles: number;
  remoteUrl: string | null;
  head: CommitInfo | null;
}

export interface RemoteRepo {
  owner: string;
  name: string;
  description: string | null;
  isPrivate: boolean;
  isFork: boolean;
  isArchived: boolean;
  diskUsageKb: number;
  updatedAt: string | null;
  url: string;
  language: string | null;
  cloned: boolean;
}

export type JobKind =
  | { type: "clone"; owner: string; name: string }
  | { type: "pull"; owner: string; name: string }
  | { type: "login" };

export type JobState =
  | { type: "running" }
  | { type: "succeeded" }
  | { type: "failed"; error: string };

export interface Job {
  id: number;
  kind: JobKind;
  state: JobState;
  log: string[];
  progress: number | null;
  deviceCode: { code: string; url: string } | null;
  startedAt: number;
  finishedAt: number | null;
}

export type WorkerEvent =
  | { type: "job"; job: Job }
  | { type: "reposChanged" }
  | { type: "authChanged" }
  | { type: "configChanged" };

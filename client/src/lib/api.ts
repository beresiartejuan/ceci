import { invoke } from "@tauri-apps/api/core";
import type { Job, LocalRepo, RemoteRepo, Settings, WorkerConfig, WorkerStatus } from "./types";

export const api = {
  getSettings: () => invoke<Settings>("get_settings"),
  setWorkerUrl: (url: string) => invoke<Settings>("set_worker_url", { url }),
  status: () => invoke<WorkerStatus>("worker_status"),
  setGithubRoot: (path: string) => invoke<WorkerConfig>("set_github_root", { path }),
  listRepos: () => invoke<LocalRepo[]>("list_repos"),
  listOwners: () => invoke<string[]>("list_owners"),
  listRemoteRepos: (owner?: string) => invoke<RemoteRepo[]>("list_remote_repos", { owner: owner ?? null }),
  cloneRepo: (owner: string, name: string) => invoke<Job>("clone_repo", { owner, name }),
  pullRepo: (owner: string, name: string) => invoke<Job>("pull_repo", { owner, name }),
  deleteRepo: (owner: string, name: string) => invoke<void>("delete_repo", { owner, name }),
  loginDevice: () => invoke<Job>("gh_login_device"),
  loginToken: (token: string) => invoke<void>("gh_login_token", { token }),
  logout: () => invoke<void>("gh_logout"),
  listJobs: () => invoke<Job[]>("list_jobs"),
};

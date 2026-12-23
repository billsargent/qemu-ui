// Thin typed client for /api/v1. Types are generated from the Rust structs
// (cargo test -p qemu-ui-core writes them to ./generated).
import type { CapabilitiesResponse } from "./generated/CapabilitiesResponse";
import type { CompileResponse } from "./generated/CompileResponse";
import type { VmStats } from "./generated/VmStats";
import type { DeviceProperty } from "./generated/DeviceProperty";
import type { DiskBusSupport } from "./generated/DiskBusSupport";
import type { DiskChange } from "./generated/DiskChange";
import type { DiskSpec } from "./generated/DiskSpec";
import type { ForwardChange } from "./generated/ForwardChange";
import type { PortForward } from "./generated/PortForward";
import type { LintResult } from "./generated/LintResult";
import type { Diagnostic } from "./generated/Diagnostic";
import type { CheckResult } from "./generated/CheckResult";
import type { GuestInfo } from "./generated/GuestInfo";
import type { GuestNetInfo } from "./generated/GuestNetInfo";
import type { HostDisk } from "./generated/HostDisk";
import type { ImageDetail } from "./generated/ImageDetail";
import type { Job } from "./generated/Job";
import type { BackupInfo } from "./generated/BackupInfo";
import type { RecordingInfo } from "./generated/RecordingInfo";
import type { RecordingsInfo } from "./generated/RecordingsInfo";
import type { MeasureResult } from "./generated/MeasureResult";
import type { NicModel } from "./generated/NicModel";
import type { PoolInfo } from "./generated/PoolInfo";
import type { PoolSummary } from "./generated/PoolSummary";
import type { HostUsb } from "./generated/HostUsb";
import type { UploadProgress } from "./generated/UploadProgress";
import type { UsbPassthrough } from "./generated/UsbPassthrough";
import type { UploadSession } from "./generated/UploadSession";
import type { ScanStatus } from "./generated/ScanStatus";
import type { ShareRoot } from "./generated/ShareRoot";
import type { SharesInfo } from "./generated/SharesInfo";
import type { ImportFormat } from "./generated/ImportFormat";
import type { ImportResult } from "./generated/ImportResult";
import type { Network } from "./generated/Network";
import type { NetworkConfig } from "./generated/NetworkConfig";
import type { NetworkInfo } from "./generated/NetworkInfo";
import type { LimitsChange } from "./generated/LimitsChange";
import type { LimitsSupport } from "./generated/LimitsSupport";
import type { ResourceLimits } from "./generated/ResourceLimits";
import type { AuditPage } from "./generated/AuditPage";
import type { AuditQuery } from "./generated/AuditQuery";
import type { TlsInfo } from "./generated/TlsInfo";
import type { HostNetInfo } from "./generated/HostNetInfo";
import type { SnapshotList } from "./generated/SnapshotList";
import type { VmDetail } from "./generated/VmDetail";
import type { VmEvent } from "./generated/VmEvent";
import type { VmSpec } from "./generated/VmSpec";
import type { RuleInfo } from "./generated/RuleInfo";
import type { FixResult } from "./generated/FixResult";
import type { VmSummary } from "./generated/VmSummary";
import type { ConsolePresence } from "./generated/ConsolePresence";
import type { DisplayInfo } from "./generated/DisplayInfo";

/** Query string for the audit endpoints (empty filters left out). */
function auditParams(q: AuditQuery): string {
  const p = new URLSearchParams();
  for (const [k, v] of Object.entries(q)) {
    if (v !== null && v !== undefined && v !== "") p.set(k, String(v));
  }
  return p.toString();
}

export class ApiError extends Error {
  constructor(
    public status: number,
    message: string,
    public diagnostics: Diagnostic[] = [],
  ) {
    super(message);
  }
}

// ------------------------------------------------------------------ auth (M6-01)

/** The CSRF token of this browser session; sent on every unsafe API call. */
let csrfToken: string | null = null;
export function setCsrf(token: string | null) {
  csrfToken = token;
}

/** Fired when the daemon wants a login (401 from the API). */
export const AUTH_REQUIRED = "qui-auth-required";

// Every API call (including uploads and raw fetches elsewhere) goes through
// this: unsafe methods carry the CSRF token, and a 401 asks for a login.
const nativeFetch = window.fetch.bind(window);
window.fetch = async (input: RequestInfo | URL, init?: RequestInit) => {
  const url = typeof input === "string" ? input : input instanceof URL ? input.pathname : input.url;
  const method = (init?.method ?? (input instanceof Request ? input.method : "GET")).toUpperCase();
  const api = url.startsWith("/api/") || url.includes("//" + window.location.host + "/api/");
  if (api && csrfToken && !["GET", "HEAD", "OPTIONS"].includes(method)) {
    const headers = new Headers(init?.headers ?? (input instanceof Request ? input.headers : undefined));
    headers.set("x-csrf-token", csrfToken);
    init = { ...init, headers };
  }
  const res = await nativeFetch(input, init);
  if (api && res.status === 401 && !url.includes("/api/v1/auth/")) {
    window.dispatchEvent(new Event(AUTH_REQUIRED));
  }
  return res;
};

export interface AuthState {
  setup_complete: boolean;
  authenticated: boolean;
  actor: string;
  username: string | null;
  csrf: string | null;
  expert_mode: boolean;
  tls: boolean;
}

export interface ApiTokenInfo {
  id: string;
  name: string;
  created_at: number;
  last_used: number | null;
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(`/api/v1${path}`, {
    ...init,
    headers: init?.body ? { "content-type": "application/json", ...init?.headers } : init?.headers,
  });
  if (!res.ok) {
    let msg = res.statusText;
    let diagnostics: Diagnostic[] = [];
    try {
      const body = await res.json();
      msg = body.error ?? msg;
      diagnostics = body.diagnostics ?? [];
    } catch {
      /* not JSON */
    }
    throw new ApiError(res.status, msg, diagnostics);
  }
  if (res.status === 204 || res.status === 201) return undefined as T;
  const text = await res.text();
  return (text ? JSON.parse(text) : undefined) as T;
}

import type { HardwareTree } from "./generated/HardwareTree";
import type { TemplateInfo } from "./generated/TemplateInfo";
import type { TemplatePlan } from "./generated/TemplatePlan";
import type { FromTemplate } from "./generated/FromTemplate";
import type { PaletteEntry } from "./generated/PaletteEntry";
import type { PropField } from "./generated/PropField";

const post = <T>(path: string, body?: unknown) =>
  request<T>(path, { method: "POST", body: body === undefined ? undefined : JSON.stringify(body) });

export type VmAction =
  | "start"
  | "stop"
  | "force-stop"
  | "pause"
  | "resume"
  | "reset"
  | "suspend"
  | "discard-suspend";

export interface ConsoleTicket {
  ticket: string;
  protocol: string;
  vnc_password: string | null;
  viewer_id: number | null;
  read_only: boolean;
}

/** How a browser connects to a display engine (`POST /vms/{id}/display/{engine}/attach`). */
export type DisplayAttachment =
  | {
      transport: "websocket";
      path: string;
      protocol: string;
      viewer_id: number | null;
      read_only: boolean;
      vnc_password: string | null;
    }
  | { transport: "download"; url: string; filename: string };

export const api = {
  authState: () => request<AuthState>("/auth/state"),
  setup: (username: string, password: string) => post<{ csrf: string }>("/auth/setup", { username, password }),
  login: (username: string, password: string) => post<{ csrf: string }>("/auth/login", { username, password }),
  logout: () => post<void>("/auth/logout"),
  changePassword: (current: string, next: string) => post<void>("/auth/password", { current, new: next }),
  apiTokens: () => request<ApiTokenInfo[]>("/auth/tokens"),
  createApiToken: (name: string) => post<{ id: string; name: string; token: string }>("/auth/tokens", { name }),
  revokeApiToken: (id: string) => request<void>(`/auth/tokens/${id}`, { method: "DELETE" }),
  setExpertMode: (enabled: boolean) =>
    request<{ expert_mode: boolean }>("/settings/expert", { method: "PUT", body: JSON.stringify({ enabled }) }),
  qmp: (id: string, execute: string, args?: unknown) =>
    post<{ return: unknown }>(`/vms/${id}/qmp`, { execute, arguments: args ?? null }),
  capabilities: () => request<CapabilitiesResponse>("/host/capabilities"),
  rescan: (force: boolean) => post<ScanStatus>(`/host/rescan?force=${force}`),
  deviceProperties: (binaryId: string, device: string) =>
    request<DeviceProperty[]>(
      `/host/binaries/${encodeURIComponent(binaryId)}/devices/${encodeURIComponent(device)}/properties`,
    ),

  vms: () => request<VmSummary[]>("/vms"),
  vm: (id: string) => request<VmDetail>(`/vms/${id}`),
  vmEvents: (id: string) => request<VmEvent[]>(`/vms/${id}/events`),
  stats: () => request<VmStats[]>("/stats"),
  vmStats: (id: string) => request<VmStats>(`/vms/${id}/stats`),
  createVm: (spec: VmSpec) => post<VmDetail>("/vms", { spec }),
  templates: () => request<TemplateInfo[]>("/templates"),
  planTemplate: (id: string, arch: string, name: string, withDrivers: boolean) =>
    post<TemplatePlan>(`/templates/${encodeURIComponent(id)}/plan`, { arch, name, with_drivers: withDrivers }),
  createFromTemplate: (body: FromTemplate) => post<VmDetail>("/vms/from-template", body),
  /** Read a QEMU command line or libvirt XML into a spec to review (M4-07). */
  importVm: (format: ImportFormat, text: string) => post<ImportResult>("/vms/import", { format, text }),
  updateVm: (id: string, spec: VmSpec) =>
    request<VmDetail>(`/vms/${id}`, { method: "PUT", body: JSON.stringify({ spec }) }),
  deleteVm: (id: string) => request<void>(`/vms/${id}`, { method: "DELETE" }),
  action: (id: string, action: VmAction) => post<VmSummary>(`/vms/${id}/actions/${action}`),
  setAutostart: (id: string, enabled: boolean) =>
    request<VmSummary>(`/vms/${id}/autostart`, { method: "PUT", body: JSON.stringify({ enabled }) }),
  defaults: (arch: string, name: string) =>
    request<{ spec: VmSpec; diagnostics: Diagnostic[] }>(
      `/vms/defaults?arch=${encodeURIComponent(arch)}&name=${encodeURIComponent(name)}`,
    ),
  rules: () => request<RuleInfo[]>("/rules"),
  /** Apply a curated rule's automatic fix (M4-04). */
  fixSpec: (spec: VmSpec, rule: string) => post<FixResult>("/vms/fix", { spec, rule }),
  compile: (spec: VmSpec, vmId?: string) => post<CompileResponse>("/vms/compile", { spec, vm_id: vmId }),
  lint: (spec: VmSpec, vmId?: string) => post<LintResult>("/vms/lint", { spec, vm_id: vmId }),
  /** Disk-bus support for a machine; `null` when it could not be probed. */
  diskBuses: (arch: string, machine: string) =>
    request<DiskBusSupport[] | null>(
      `/host/buses?arch=${encodeURIComponent(arch)}&machine=${encodeURIComponent(machine)}`,
    ),
  /** Devices addable to a machine (M4-05). */
  devicePalette: (arch: string, machine: string) =>
    request<PaletteEntry[]>(`/host/device-palette?arch=${encodeURIComponent(arch)}&machine=${encodeURIComponent(machine)}`),
  /** Property editor fields for a device type (M4-02). */
  deviceFields: (binaryId: string, device: string) =>
    request<PropField[]>(`/host/binaries/${encodeURIComponent(binaryId)}/devices/${encodeURIComponent(device)}/fields`),
  /** The VM's devices by bus, from the compiled argv (M4-05). */
  hardwareTree: (spec: VmSpec, vmId?: string) => post<HardwareTree>("/vms/hardware", { spec, vm_id: vmId }),
  /** NIC models for a machine, recommended first (M3-07). */
  nicModels: (arch: string, machine: string) =>
    request<NicModel[]>(`/host/nic-models?arch=${encodeURIComponent(arch)}&machine=${encodeURIComponent(machine)}`),
  /** Add a disk; hotplugged when the VM runs. */
  addDisk: (id: string, disk: DiskSpec) => post<DiskChange>(`/vms/${id}/disks`, { disk }),
  /** Remove disk `n` (its `qui-disk<n>` index); hot-unplugged when running. */
  removeDisk: (id: string, n: number, force = false) =>
    request<DiskChange>(`/vms/${id}/disks/${n}?force=${force}`, { method: "DELETE" }),
  changeMedia: (id: string, n: number, pool: string, name: string) =>
    post<DiskChange>(`/vms/${id}/disks/${n}/media`, { image: { pool, name } }),
  /** Add a port forward to NIC `i`; applied live when the VM runs. */
  addForward: (id: string, i: number, forward: PortForward) =>
    post<ForwardChange>(`/vms/${id}/nics/${i}/forwards`, { forward }),
  /** Remove forward `j` of NIC `i` (positions in the saved spec). */
  removeForward: (id: string, i: number, j: number) =>
    request<ForwardChange>(`/vms/${id}/nics/${i}/forwards/${j}`, { method: "DELETE" }),
  serialLog: async (id: string) => {
    const res = await fetch(`/api/v1/vms/${id}/serial-log`);
    return res.ok ? res.text() : "";
  },
  consoleTicket: (id: string, kind: "vnc" | "serial") => post<ConsoleTicket>(`/vms/${id}/consoles/${kind}/ticket`),
  display: (id: string) => request<DisplayInfo>(`/vms/${id}/display`),
  attachDisplay: (id: string, engine: string, watchOnly = false) =>
    post<DisplayAttachment>(`/vms/${id}/display/${encodeURIComponent(engine)}/attach${watchOnly ? "?mode=view" : ""}`),
  takeControl: (id: string, viewerId: number) =>
    post<ConsolePresence>(`/vms/${id}/display/control`, { viewer_id: viewerId }),
  screenshotUrl: (id: string) => `/api/v1/vms/${id}/display/screenshot`,

  limitsSupport: () => request<LimitsSupport>("/host/limits"),
  setLimits: (id: string, limits: ResourceLimits) =>
    request<LimitsChange>(`/vms/${id}/limits`, { method: "PUT", body: JSON.stringify({ limits }) }),
  audit: (q: AuditQuery) => request<AuditPage>(`/audit?${auditParams(q)}`),
  auditExportUrl: (q: AuditQuery, format: "csv" | "json") => `/api/v1/audit/export?${auditParams(q)}&format=${format}`,
  tls: () => request<TlsInfo>("/tls"),
  networks: () => request<NetworkInfo[]>("/networks"),
  /** Host support for tap-backed networks: helper bridges (Linux), TAP adapters (Windows). */
  hostNet: () => request<HostNetInfo>("/host/net-adapters"),
  createNetwork: (name: string, config: NetworkConfig) => post<Network>("/networks", { name, config }),
  updateNetwork: (id: string, name: string, config: NetworkConfig) =>
    request<Network>(`/networks/${id}`, { method: "PUT", body: JSON.stringify({ name, config }) }),
  deleteNetwork: (id: string) => request<void>(`/networks/${id}`, { method: "DELETE" }),
  shares: () => request<SharesInfo>("/shares"),
  addShareRoot: (name: string, path: string) => post<ShareRoot>("/shares/roots", { name, path }),
  removeShareRoot: (name: string) =>
    request<void>(`/shares/roots/${encodeURIComponent(name)}`, { method: "DELETE" }),
  pools: () => request<PoolSummary[]>("/pools"),
  addPool: (name: string, path: string, quotaBytes: number | null) =>
    post<void>("/pools", { name, path, quota_bytes: quotaBytes }),
  updatePool: (name: string, quotaBytes: number | null, readonly: boolean) =>
    request<void>(`/pools/${encodeURIComponent(name)}`, {
      method: "PUT",
      body: JSON.stringify({ quota_bytes: quotaBytes, readonly }),
    }),
  removePool: (name: string) => request<void>(`/pools/${encodeURIComponent(name)}`, { method: "DELETE" }),
  pool: (name = "default") => request<PoolInfo>(`/pools/${encodeURIComponent(name)}`),
  /** Every image in every pool. */
  /** Physical disks the privileged helper can export (M2-11). */
  hostDisks: () =>
    request<{ available: boolean; reason: string | null; disks: HostDisk[] }>("/host/disks"),
  allImages: async () => {
    const pools = await request<PoolSummary[]>("/pools");
    const infos = await Promise.all(pools.map((p) => request<PoolInfo>(`/pools/${encodeURIComponent(p.name)}`)));
    return infos.flatMap((i) => i.images);
  },
  image: (pool: string, name: string) =>
    request<ImageDetail>(`/pools/${encodeURIComponent(pool)}/images/${encodeURIComponent(name)}`),
  createImage: (name: string, sizeBytes: number, format = "qcow2", pool = "default") =>
    post<Job>(`/pools/${encodeURIComponent(pool)}/images`, { name, size_bytes: sizeBytes, format }),
  deleteImage: (pool: string, name: string) =>
    request<void>(`/pools/${encodeURIComponent(pool)}/images/${encodeURIComponent(name)}`, { method: "DELETE" }),
  checkImage: (pool: string, name: string) =>
    post<CheckResult>(`/pools/${encodeURIComponent(pool)}/images/${encodeURIComponent(name)}/check`),
  convertImage: (pool: string, name: string, targetPool: string, targetName: string, format: string) =>
    post<Job>(`/pools/${encodeURIComponent(pool)}/images/${encodeURIComponent(name)}/convert`, {
      target_pool: targetPool,
      target_name: targetName,
      format,
    }),

  measureImage: (pool: string, name: string, format: string) =>
    post<MeasureResult>(`/pools/${encodeURIComponent(pool)}/images/${encodeURIComponent(name)}/measure`, { format }),
  resizeImage: (pool: string, name: string, sizeBytes: number, shrink: boolean) =>
    post<Job>(`/pools/${encodeURIComponent(pool)}/images/${encodeURIComponent(name)}/resize`, {
      size_bytes: sizeBytes,
      shrink,
    }),
  compactImage: (pool: string, name: string, compress: boolean) =>
    post<Job>(`/pools/${encodeURIComponent(pool)}/images/${encodeURIComponent(name)}/compact`, { compress }),
  renameImage: (pool: string, name: string, newName: string) =>
    post<void>(`/pools/${encodeURIComponent(pool)}/images/${encodeURIComponent(name)}/rename`, { new_name: newName }),
  setTemplate: (pool: string, name: string, template: boolean) =>
    request<void>(`/pools/${encodeURIComponent(pool)}/images/${encodeURIComponent(name)}/template`, {
      method: "PUT",
      body: JSON.stringify({ template }),
    }),
  cloneImage: (pool: string, name: string, targetPool: string, targetName: string) =>
    post<{ pool: string; name: string }>(`/pools/${encodeURIComponent(pool)}/images/${encodeURIComponent(name)}/clone`, {
      target_pool: targetPool,
      target_name: targetName,
    }),
  flattenImage: (pool: string, name: string) =>
    post<Job>(`/pools/${encodeURIComponent(pool)}/images/${encodeURIComponent(name)}/flatten`),
  commitImage: (pool: string, name: string) =>
    post<Job>(`/pools/${encodeURIComponent(pool)}/images/${encodeURIComponent(name)}/commit`),
  backups: () => request<BackupInfo[]>("/backups"),
  exportVm: (id: string, snapshots: boolean) => post<{ job: Job }>(`/vms/${id}/export`, { snapshots }),
  importBackup: (bundle: string, name: string, pool: string) => post<{ job: Job }>("/backups/import", { bundle, name, pool }),
  deleteBackup: (name: string) => request<void>(`/backups/${encodeURIComponent(name)}`, { method: "DELETE" }),
  uploadBackup: (name: string, file: File) =>
    request<void>(`/backups/${encodeURIComponent(name)}`, {
      method: "PUT",
      body: file,
      headers: { "content-type": "application/x-tar" },
    }),
  cloneVm: (id: string, name: string, mode: "linked" | "full", pool: string) =>
    post<{ vm: VmDetail | null; job: Job | null }>(`/vms/${id}/clone`, { name, mode, pool }),
  hostUsb: () => request<HostUsb>("/host/usb"),
  attachUsb: (id: string, rule: UsbPassthrough) => post<VmDetail>(`/vms/${id}/usb`, rule),
  detachUsb: (id: string, index: number) => request<VmDetail>(`/vms/${id}/usb/${index}`, { method: "DELETE" }),
  uploads: () => request<UploadSession[]>("/uploads"),
  createUpload: (pool: string, name: string, sizeBytes: number, clientKey: string) =>
    post<UploadSession>("/uploads", { pool, name, size_bytes: sizeBytes, client_key: clientKey }),
  deleteUpload: (id: string) => request<void>(`/uploads/${id}`, { method: "DELETE" }),
  /** Send one chunk. Resolves with progress, or with `{conflict}` carrying
   * the server's offset when the client is out of sync. */
  uploadChunk: async (
    id: string,
    offset: number,
    chunk: Blob,
    signal?: AbortSignal,
  ): Promise<UploadProgress | { conflict: number }> => {
    const res = await fetch(`/api/v1/uploads/${id}`, {
      method: "PATCH",
      headers: { "upload-offset": String(offset), "content-type": "application/offset+octet-stream" },
      body: chunk,
      signal,
    });
    const body = await res.json().catch(() => ({}));
    if (res.status === 409 && typeof body.offset === "number") return { conflict: body.offset };
    if (!res.ok) throw new ApiError(res.status, body.error ?? res.statusText);
    return body as UploadProgress;
  },

  fetchUrl: (pool: string, url: string, name?: string, sha256?: string) =>
    post<Job>(`/pools/${encodeURIComponent(pool)}/fetch`, { url, name, sha256 }),

  jobs: () => request<Job[]>("/jobs"),
  cancelJob: (id: string) => post<void>(`/jobs/${id}/cancel`),
  recordings: (vm: string) => request<RecordingsInfo>(`/vms/${vm}/recordings`),
  startRecording: (vm: string) => post<RecordingInfo>(`/vms/${vm}/recordings`),
  stopRecording: (vm: string, rid: string) => post<RecordingInfo>(`/vms/${vm}/recordings/${rid}/stop`),
  bookmarkRecording: (vm: string, rid: string, label: string) =>
    post<RecordingInfo>(`/vms/${vm}/recordings/${rid}/bookmarks`, { label }),
  deleteRecording: (vm: string, rid: string) => request<void>(`/vms/${vm}/recordings/${rid}`, { method: "DELETE" }),
  exportRecording: (vm: string, rid: string) => post<Job>(`/vms/${vm}/recordings/${rid}/export`),
  /** The raw recording, for the player. */
  recordingStream: async (vm: string, rid: string) => {
    const res = await fetch(`/api/v1/vms/${vm}/recordings/${rid}/stream`);
    if (!res.ok) throw new Error(`loading the recording failed (${res.status})`);
    return res.arrayBuffer();
  },
  recordingWebmUrl: (vm: string, rid: string) => `/api/v1/vms/${vm}/recordings/${rid}/webm`,
  jobLog: async (id: string) => {
    const res = await fetch(`/api/v1/jobs/${id}/log`);
    return res.ok ? res.text() : "";
  },

  snapshots: (vmId: string) => request<SnapshotList>(`/vms/${vmId}/snapshots`),
  takeSnapshot: (vmId: string, name: string, description: string, withMemory: boolean, external = false) =>
    post<Job>(`/vms/${vmId}/snapshots`, { name, description, with_memory: withMemory, external }),
  revertSnapshot: (vmId: string, snapshotId: string, safetySnapshot: boolean) =>
    post<Job>(`/vms/${vmId}/snapshots/${snapshotId}/revert`, { safety_snapshot: safetySnapshot }),
  deleteSnapshot: (vmId: string, snapshotId: string) =>
    request<Job>(`/vms/${vmId}/snapshots/${snapshotId}`, { method: "DELETE" }),

  /** Guest addresses per NIC, best source first (M3-08). */
  guestNet: (vmId: string) => request<GuestNetInfo>(`/vms/${vmId}/guest-net`),
  guestInfo: (vmId: string) => request<GuestInfo>(`/vms/${vmId}/guest`),
};

export function wsUrl(path: string): string {
  const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
  return `${proto}//${window.location.host}${path}`;
}

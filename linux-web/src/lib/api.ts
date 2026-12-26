import { adaptToolResponse } from './compat'

export interface Status {
  hostname: string
  startedAt: string
  version: string
  allowWrites: boolean
}

export interface Job {
  id: string
  tool: string
  state: 'running' | 'succeeded' | 'failed' | 'cancelled'
  cancellable?: boolean
  cancellationRequested?: boolean
  createdAt: string
  finishedAt?: string
  output: string
  truncated: boolean
  error?: string
  result?: unknown
}

export interface Module { id: string; title: string; available: boolean; reason?: string; writable?: boolean }
export interface Tool { name: string; module: string; title: string; description: string; readOnly: boolean; destructive: boolean; inputSchema: Record<string, unknown> }
export interface HelperPermission { status: 'ready' | 'unavailable' | 'unknown'; code: string; reason: string; systemUnits: string[] }
export interface InstalledDependencies {
  podman: boolean
  podmanCompose: boolean
  podmanQuadlet: boolean
  docker: boolean
  dockerCompose: boolean
  incus: boolean
  virtualization: boolean
  samba: boolean
  nfs: boolean
  nginx: boolean
  dehydrated: boolean
}
export interface Discovery {
  dependencies: InstalledDependencies
  tools: Tool[]
  modules: Module[]
  permissions?: { helper: HelperPermission; systemServices: { status: string; reason: string }; packageWrites: { status: string; code: string; reason: string }; shareWrites?: { status: string; code: string; reason: string }; sambaPassword?: { status: string; code: string; reason: string } }
}

export class ApiError extends Error {
  constructor(message: string, public status: number, public code?: string) { super(message) }
}

export async function request<T>(path: string, options: RequestInit = {}, timeoutMs = 15_000): Promise<T> {
  const response = await fetch(path, {
    ...options,
    headers: { 'Content-Type': 'application/json', ...options.headers },
    signal: options.signal ? AbortSignal.any([options.signal, AbortSignal.timeout(timeoutMs)]) : AbortSignal.timeout(timeoutMs),
  })
  if (!response.ok) {
    const body = await response.json().catch(() => ({ error: response.statusText }))
    if (response.status === 401) window.dispatchEvent(new Event('maestro:unauthorized'))
    const message = typeof body.error === 'string' ? body.error : body.error?.message
    throw new ApiError(message || `Request failed (${response.status})`, response.status, body.error?.code)
  }
  return response.json() as Promise<T>
}

export function invokeTool<T>(name: string, arguments_: Record<string, unknown> = {}, signal?: AbortSignal): Promise<T> {
  return request<unknown>(`/api/tools/${encodeURIComponent(name)}`, { method: 'POST', body: JSON.stringify(arguments_), signal }).then(value => adaptToolResponse(name, value) as T)
}

export async function startJob(name: string, arguments_: Record<string, unknown>): Promise<Job> {
  const result = await invokeTool<{ job: Job }>(name, arguments_)
  window.dispatchEvent(new CustomEvent<Job>('maestro:job-started', { detail: result.job }))
  return result.job
}

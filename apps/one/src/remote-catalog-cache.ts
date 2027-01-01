import type { AgentSession, Project } from '@waku/client'
import type { RemoteHost } from './remote-host-records'

// Keep only the fields used for offline discovery and routing. Never persist
// daemon credentials, bookmarks, prompts, or full session records here.
export type OfflineCatalog = {
  projects: Pick<Project, 'id' | 'path' | 'name' | 'temporary' | 'kind'>[]
  sessions: Pick<AgentSession, 'id' | 'project_id' | 'created_at' | 'last_reply_at'>[]
  projectlessRoot?: string | null
}

export type RemoteCatalogCache = {
  load(): OfflineCatalog | null
  save(catalog: OfflineCatalog): void
}

function record(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value)
}

function identifier(value: unknown): value is string {
  return typeof value === 'string' && /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(value)
}

function timestamp(value: unknown) {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : 0
}

function projectCatalog(value: unknown): OfflineCatalog | null {
  if (!record(value) || !Array.isArray(value.projects)) return null
  const projects: OfflineCatalog['projects'] = []
  const sessions: OfflineCatalog['sessions'] = []
  const seen = new Set<string>()
  for (const item of value.projects) {
    if (
      !record(item) ||
      !identifier(item.id) ||
      typeof item.name !== 'string' ||
      typeof item.path !== 'string' ||
      !item.path ||
      seen.has(item.id) ||
      (item.kind != null && item.kind !== 'friends')
    )
      continue
    seen.add(item.id)
    projects.push({
      id: item.id,
      name: item.name,
      path: item.path,
      temporary: item.temporary === true,
      kind: item.kind === 'friends' ? 'friends' : null,
    })
  }
  for (const item of Array.isArray(value.sessions) ? value.sessions : []) {
    if (
      !record(item) ||
      !identifier(item.id) ||
      !identifier(item.project_id) ||
      !seen.has(item.project_id)
    )
      continue
    sessions.push({
      id: item.id,
      project_id: item.project_id,
      created_at: timestamp(item.created_at),
      last_reply_at: timestamp(item.last_reply_at) || null,
    })
  }
  return {
    projects,
    sessions,
    projectlessRoot: typeof value.projectlessRoot === 'string' ? value.projectlessRoot : null,
  }
}

function cacheKey(scope: string, id: string) {
  return 'goddard.one.catalog.v1:' + encodeURIComponent(scope) + ':' + id
}
export function forgetRemoteCatalog(
  storage: Pick<Storage, 'removeItem'>,
  scope: string,
  id: string,
) {
  storage.removeItem(cacheKey(scope, id))
}

export function remoteCatalogCache(
  host: RemoteHost,
  scope: string,
  storage: Pick<Storage, 'getItem' | 'setItem'>,
  legacy: () => unknown,
  owner: string,
): RemoteCatalogCache {
  const key = cacheKey(scope, host.id)
  const destination = host.transport.kind === 'ssh' ? host.transport.destination : null
  return {
    load() {
      try {
        const raw = storage.getItem(key)
        if (raw !== null) {
          const saved: unknown = JSON.parse(raw)
          if (!record(saved) || saved.destination !== destination) return null
          // Old SSH caches identify the destination. Old direct caches
          // recorded only null and cannot prove which connection saved them.
          if (saved.owner === undefined ? destination === null : saved.owner !== owner) return null
          const catalog = projectCatalog(saved.catalog)
          if (catalog) return catalog
        }
      } catch {}
      const catalogs = legacy()
      return record(catalogs) ? projectCatalog(catalogs[host.id]) : null
    },
    save(catalog) {
      storage.setItem(key, JSON.stringify({ destination, owner, catalog: projectCatalog(catalog) }))
    },
  }
}

import type { GithubProject } from './github-project-owner'
import type { RemoteWorkspace } from './remote-workspace-mount'

type Remotes = Pick<RemoteWorkspace['remotes'], 'terminalScopeFor' | 'identityFor' | 'clientFor'>
type CachedProject = { path: string; value?: string; pending?: Promise<void> }
type Checkout = { id: string; path: string; identity?: object }
export type ProjectBookmark = { kind: 'projects'; id: string; bookmark: string }

// The configured transport and checkout must both match. Never serialize a
// live identity, remote path or transport settings into the navigation record.
export function createProjectBookmarks() {
  const cache = new WeakMap<object, Map<string, CachedProject>>()

  function lookup({ id, path, identity }: Checkout) {
    const row = identity && cache.get(identity)?.get(id)
    return row?.path === path ? row.value : undefined
  }

  async function prepare(project: GithubProject, remotes: Remotes) {
    if (!project.remote) return
    const { hostId, identity } = project.remote
    const current = () =>
      remotes.identityFor(hostId) === identity && remotes.clientFor(hostId)?.connected
    if (!current()) return
    let projects = cache.get(identity)
    if (!projects) {
      projects = new Map()
      cache.set(identity, projects)
    }
    const { key, path } = project
    const previous = projects.get(key)
    if (previous?.path === path && (previous.value || previous.pending)) return previous.pending
    const row: CachedProject = { path }
    projects.set(key, row)
    row.pending = (async () => {
      const scope = await remotes.terminalScopeFor(hostId, identity)
      if (!scope || !current()) return
      const input = JSON.stringify(['one-project-v1', scope, project.id, path])
      const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(input))
      if (current())
        row.value = Array.from(new Uint8Array(digest), (byte) =>
          byte.toString(16).padStart(2, '0'),
        ).join('')
    })().finally(() => {
      row.pending = undefined
    })
    return row.pending
  }

  // Undefined means the host is still unavailable. A verified mismatch is
  // final for this startup, even if the old address is configured later.
  function match(saved: ProjectBookmark, projects: readonly GithubProject[], remotes: Remotes) {
    const project = projects.find(item => item.key === saved.id && item.remote)
    if (!project?.remote) return
    const { hostId, identity } = project.remote
    if (remotes.identityFor(hostId) !== identity || !remotes.clientFor(hostId)?.connected) return
    const value = lookup({ id: project.key, path: project.path, identity })
    if (value) return value === saved.bookmark ? project : null
  }

  return { lookup, prepare, match }
}

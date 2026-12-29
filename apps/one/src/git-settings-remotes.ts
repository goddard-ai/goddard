import type { WakuClient } from '@waku/client'
import { proxy } from 'onyxia/valtio'

// Expansion is a user gesture. Neither initial origin visibility nor a search
// that reveals remote rows should fetch anything.
export function createRemoteGroups(client: WakuClient | null, cwd: string) {
  const state = proxy({ expanded: ['origin'], fetching: [] as string[], revision: 0 })
  const attempted = new Set<string>()
  async function toggle(remote: string) {
    if (state.expanded.includes(remote)) {
      state.expanded = state.expanded.filter((name) => name !== remote)
      return
    }
    state.expanded.push(remote)
    // Tracking refs can outlive the configured remote. Do not pass option-like
    // names to the daemon, which uses the name as a positional Git argument.
    if (!client?.connected || !remote || remote.startsWith('-') || attempted.has(remote)) return
    attempted.add(remote)
    state.fetching.push(remote)
    try {
      await client.request({ type: 'workspace', operation: { type: 'fetchRemote', cwd, remote } })
    } catch {
      // As in GPUI, local refs remain browsable offline. A partial fetch
      // may also have updated some refs, so always reread the local list.
    } finally {
      state.fetching = state.fetching.filter((name) => name !== remote)
      state.revision++
    }
  }
  return { state, toggle }
}

// Keep remote state across tab changes, but never share it across daemons.
const sessions = new WeakMap<WakuClient, Map<string, ReturnType<typeof createRemoteGroups>>>()
export function repositoryRemotes(client: WakuClient | null, project: string, cwd: string) {
  if (!client) return createRemoteGroups(null, cwd)
  let repositories = sessions.get(client)
  if (!repositories) {
    repositories = new Map()
    sessions.set(client, repositories)
  }
  const key = JSON.stringify([project, cwd])
  let groups = repositories.get(key)
  if (!groups) {
    groups = createRemoteGroups(client, cwd)
    repositories.set(key, groups)
  }
  return groups
}

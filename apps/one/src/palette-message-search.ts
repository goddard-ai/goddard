import type { AgentSession, SessionMessageMatch, WakuClient } from '@waku/client'
import type { SessionMessageSearchQuery } from '@waku/client/session-search'
import type { RemotePaletteTask } from './remote-palette'

const connections = new WeakMap<WakuClient, number>()
let sequence = 0

export function paletteSearchJobs(
  local: WakuClient | null,
  tasks: readonly AgentSession[],
  remote: ReadonlyMap<string, RemotePaletteTask>,
  visible: ReadonlySet<string>,
) {
  const groups = new Map<string, { client: WakuClient; ids: Map<string, string> }>()
  let offline = false
  for (const task of tasks) {
    const row = remote.get(task.id)
    const client = row ? row.client : local
    if (!client?.connected) {
      offline = true
      continue
    }
    if (!connections.has(client)) connections.set(client, ++sequence)
    const key = JSON.stringify([connections.get(client), row?.target.hostId, visible.has(task.id)])
    let group = groups.get(key)
    if (!group) {
      group = { client, ids: new Map() }
      groups.set(key, group)
    }
    group.ids.set(row?.target.sessionId ?? task.id, task.id)
  }
  // Keep debouncing stable across renders but invalidate replies on client replacement.
  const key = JSON.stringify([offline, ...Array.from(groups, ([id, job]) => [id, ...job.ids])])
  return { key, offline, groups }
}

export async function searchPaletteMessages(
  jobs: ReturnType<typeof paletteSearchJobs>,
  query: string,
  parsed: SessionMessageSearchQuery,
  publish: (matches: SessionMessageMatch[]) => void,
) {
  let failed = jobs.offline
  await Promise.all(
    Array.from(jobs.groups.values(), async ({ client, ids }) => {
      try {
        const response = await client.request({
          type: 'searchSessionMessages',
          query,
          limit: Math.min(parsed.limit ?? 40, 200),
          scope: parsed.scope ?? 'active',
          sessionIds: [...ids.keys()],
        })
        if (response.type !== 'sessionMessageMatches' || !client.connected) {
          failed = true
          return
        }
        publish(
          response.matches.flatMap((match) => {
            const id = ids.get(match.session_id)
            return id ? [{ ...match, session_id: id }] : []
          }),
        )
      } catch {
        failed = true
      }
    }),
  )
  return failed
}

import type { AgentSession } from '@waku/client'
import { proxy, ref } from 'onyxia/valtio'
import type { SubmissionProject } from './boss-commits'
import type { Pool } from './boss-resources'

let nextScope = 0

// One owner per connected daemon and Boss identity. A rotation changes the
// conversation, but does not create a new panel or move any task shortcuts.
export function createBossPanels(identity: string, counselId: string | null = null) {
  return {
    scope: 'boss:' + ++nextScope,
    identity,
    counselId,
    tasks: proxy({
      query: '',
      filter: undefined as string | undefined,
      handoffs: false,
      collapsed: ref(new Set(['pending'])),
      expanded: ref(new Set<string>()),
      older: ref(new Set<string>()),
    }),
    resources: proxy<Partial<Record<Pool, boolean>>>({}),
    commits: proxy({ query: '', project: undefined as SubmissionProject | undefined }),
  }
}

export type BossPanels = ReturnType<typeof createBossPanels>

export function bossPanelOwner(
  panels: BossPanels | null,
  sessionId: string | null | undefined,
  rows: readonly { role: 'boss' | 'counsel'; sessionId: string | null }[],
  sessions: readonly Pick<AgentSession, 'id' | 'project_id' | 'boss_managed' | 'planning'>[],
) {
  if (!sessionId || !panels || panels.counselId === sessionId) return null
  if (rows.some((row) => row.role === 'boss' && row.sessionId === sessionId)) return panels
  // The catalog and Boss document can arrive in either order during rotation.
  const task = sessions.find((item) => item.id === sessionId)
  return task?.boss_managed && !task.planning && task.project_id === panels.identity ? panels : null
}

export function toggleGoalGroup(
  tasks: BossPanels['tasks'],
  group: 'collapsed' | 'expanded' | 'older',
  key: string,
  enabled = !tasks[group].has(key),
) {
  const next = new Set(tasks[group])
  if (enabled) next.add(key)
  else next.delete(key)
  tasks[group] = ref(next)
}

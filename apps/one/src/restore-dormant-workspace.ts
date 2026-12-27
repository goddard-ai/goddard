import type { AgentSession } from '@waku/client'
import { withWorkspaceUse } from './workspace-use'
import { sidebarTaskDormant } from './sidebar-tasks'
import {
  requireConnection,
  restoreTaskWorkspace,
  type WorkspaceContext,
} from './workspace-restoration'

export async function restoreDormantWorkspace(
  context: WorkspaceContext,
  task: Pick<AgentSession, 'id' | 'project_id' | 'metadata_revision'>,
  days: number | null,
) {
  return withWorkspaceUse(task.id, () => restore(context, task, days))
}

async function restore(
  context: WorkspaceContext,
  task: Pick<AgentSession, 'id' | 'project_id' | 'metadata_revision'>,
  days: number | null,
) {
  requireConnection(context)
  const { client } = context
  const fresh = await client.request({ type: 'loadTaskState' })
  requireConnection(context)
  if (fresh.type !== 'taskState') throw new Error('Could not load the task project.')
  const latest = fresh.sessions.find((session) => session.id === task.id)
  if (
    !latest ||
    latest.project_id !== task.project_id ||
    latest.archived_at != null ||
    (latest.metadata_revision ?? 0) !== (task.metadata_revision ?? 0) ||
    !sidebarTaskDormant(latest, Math.floor(Date.now() / 1000), days)
  )
    throw new Error('The task changed elsewhere. Refresh before restoring it.')
  await restoreTaskWorkspace(context, latest, fresh, current => activate(context, current, days))
}

async function activate(context: WorkspaceContext, current: AgentSession, days: number | null) {
  const { client } = context
  requireConnection(context)
  const placement = {
    type: 'placement' as const,
    dormant_at: current.dormant_at ?? null,
    dormant_exempt_until: current.dormant_exempt_until ?? null,
    pinned_at: current.pinned_at ?? null,
  }
  const now = Math.floor(Date.now() / 1000)
  const response = await client.request({
    type: 'applySidebarIntent',
    intent: {
      client_id: context.clientId,
      generation: context.generation(),
      operation_id: crypto.randomUUID(),
      expected_revision: current.metadata_revision ?? 0,
      expected: { type: 'task', id: current.id, edit: placement },
      edit: {
        type: 'task',
        id: current.id,
        edit: {
          ...placement,
          dormant_at: null,
          dormant_exempt_until: days == null ? null : now + days * 86400,
        },
      },
    },
  })
  if (response.type !== 'sidebarIntent' || response.result.type !== 'task')
    throw new Error(
      response.type === 'sidebarIntent' && response.result.type === 'blocked'
        ? response.result.reason
        : 'Could not restore the task.',
    )
  const saved = response.result.session
  if (!saved || saved.id !== current.id || saved.project_id !== current.project_id ||
      saved.archived_at != null || saved.dormant_at != null)
    throw new Error('The daemon did not confirm the restored task placement.')
  return saved
}

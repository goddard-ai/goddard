import { recordOperation } from './action-journal'
import type { AgentSession, WakuClient } from '@waku/client'
import { retireWorkspace } from './workspace-use'

export function canMoveTaskToWorktree(task: AgentSession) {
  return (!task.workspace || task.workspace.kind === 'local') &&
    (task.status === 'idle' || task.status === 'failed') &&
    !task.boss_managed && !task.incognito && task.archived_at == null
}

export async function copyCheckoutForWorktree(client: WakuClient, projectPath: string, name: string | null = null) {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'createWorktreeFromCheckout', project_path: projectPath, name },
  })
  if (response.type !== 'workspace' || response.result.type !== 'worktreeCreated')
    throw new Error('The daemon did not confirm the worktree copy.')
  return response.result.worktree
}

export async function moveTaskToWorktree(
  client: WakuClient,
  target: AgentSession,
  projectPath: string,
  current: () => boolean,
  requestedName: string | null = null,
) {
  async function reload() {
    if (!current() || !client.connected) throw new Error('The task connection changed.')
    const catalog = await client.request({ type: 'loadTaskState' })
    const task = catalog.type === 'taskState' ? catalog.sessions.find((row) => row.id === target.id) : null
    if (!current() || !task || !canMoveTaskToWorktree(task) ||
        task.project_id !== target.project_id ||
        (task.metadata_revision ?? 0) !== (target.metadata_revision ?? 0) ||
        catalog.type !== 'taskState' ||
        !catalog.projects.some((row) => row.id === task.project_id && row.path === projectPath))
      throw new Error('The task or its checkout changed. Review it before moving.')
    return task
  }

  const reserved = await retireWorkspace([target.id], async () => {
    await reload()
    const { path, name } = await copyCheckoutForWorktree(client, projectPath, requestedName)
    try {
      const task = await reload()
      const attached = await client.request({ type: 'attachSession' }, task.id)
      if (attached.type !== 'sessionRuntime' || !current())
        throw new Error('Could not verify the task runtime.')
      const expected = {
        type: 'workspace' as const, workspace: task.workspace ?? { kind: 'local' as const },
        moved_from: task.workspace_moved_from ?? null,
      }
      const result = await client.request({
        type: 'applySidebarIntent',
        intent: {
          client_id: crypto.randomUUID(),
          generation: 1,
          operation_id: crypto.randomUUID(),
          expected_revision: task.metadata_revision ?? 0,
          expected: { type: 'task', id: task.id, edit: expected },
          edit: {
            type: 'task', id: task.id,
            edit: { type: 'workspace', workspace: { kind: 'worktree', path, name }, moved_from: projectPath },
          },
        },
      })
      const saved = result.type === 'sidebarIntent' && result.result.type === 'task' ? result.result.session : null
      if (saved?.id !== task.id || saved.workspace?.kind !== 'worktree' || saved.workspace.path !== path)
        throw new Error('The daemon did not confirm the task move.')
      recordOperation(client, task, 'new-worktree')
      if (attached.runtimeId) {
        const closed = await client.request({ type: 'closeSession' }, task.id, attached.runtimeId)
        if (closed.type !== 'ack') throw new Error('The old runtime could not be closed.')
      }
    } catch (cause) {
      const reason = cause instanceof Error ? cause.message : 'The daemon did not acknowledge the operation.'
      throw new Error(`The worktree copy is at ${path}. ${reason}`)
    }
  })
  if (!reserved) throw new Error('The task workspace is in use. Try again when it is idle.')
}

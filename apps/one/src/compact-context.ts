import type { GoalDraftOwner } from './goal-draft'
import {
  sameSessionRuntimeOptions,
  type AgentSession,
  type SlashCommand,
  type WakuClient,
} from '@waku/client'
import { discoverTaskCommands } from './command-submission'
import { startTaskRuntime } from './start-task-runtime'
import { withWorkspaceUse } from './workspace-use'

export type CompactTarget = {
  task: AgentSession
  client: WakuClient
  cwd: string
  draft: boolean
  draftGoal?: GoalDraftOwner
  current: () => boolean
  observe: (task: AgentSession) => Promise<void>
  remote?: boolean
  providerSwitched?: (session: AgentSession) => void
  goalChanged?: (session: AgentSession) => void
  saveModelOptions?: (next: AgentSession) => Promise<void>
  notify: (message: string) => void
}
export function reservedCompact(task: AgentSession) {
  return task.provider === 'codex' || task.provider === 'openCode'
}
export function hasCompactPath(commands: readonly SlashCommand[]) {
  return commands.some(
    (command) =>
      command.name === 'compact' &&
      (command.scope === 'Waku' || command.scope === 'Builtin') &&
      command.template == null,
  )
}
export async function supportsCompact(target: CompactTarget) {
  return (
    reservedCompact(target.task) ||
    hasCompactPath(await discoverTaskCommands(target.client, target.task, target.cwd))
  )
}
function blocked(task: AgentSession, draft: boolean) {
  if (['working', 'connecting', 'waiting', 'background'].includes(task.status))
    return 'Wait for the current turn to finish before compacting'
  if (
    draft ||
    (task.detail_loaded !== false &&
      !task.turns.length &&
      !task.messages.length &&
      !task.provider_cursor)
  )
    return 'Nothing to compact yet — send a message first'
  return null
}
const running = new WeakMap<WakuClient, Set<string>>()
export async function compactContext(target: CompactTarget) {
  const { client, task, notify, cwd } = target
  function check() {
    if (!client.connected || !target.current())
      throw new Error('The selected task changed before compaction.')
  }
  check()
  const reason = blocked(task, target.draft)
  if (reason) return notify(reason)
  let active = running.get(client)
  if (!active) running.set(client, (active = new Set()))
  if (active.has(task.id)) return
  active.add(task.id)
  try {
    await withWorkspaceUse(task.id, async () => {
      check()
      const loaded = await client.request({ type: 'hydrateSession', sessionId: task.id })
      check()
      const live = loaded.type === 'session' ? loaded.session : null
      if (
        !live ||
        live.id !== task.id ||
        live.archived_at != null ||
        live.project_id !== task.project_id ||
        !sameSessionRuntimeOptions(task, live) ||
        (live.history_generation ?? 0) !== (task.history_generation ?? 0) ||
        live.workspace?.kind === 'newWorktree' ||
        (live.workspace?.kind === 'worktree'
          ? live.workspace.adoptedBy || live.workspace.path !== cwd
          : task.workspace?.kind === 'worktree')
      )
        throw new Error('Task settings or workspace changed. Reopen the task before compacting.')
      const reason = blocked(live, false)
      if (reason) return notify(reason)
      const attached = await client.request({ type: 'attachSession' }, task.id)
      check()
      if (attached.type !== 'sessionRuntime') throw new Error('Could not attach to the task.')
      const runtime = attached.runtimeId ?? (await startTaskRuntime(client, live, cwd, check))
      check()
      await target.observe(live)
      check()
      // Starting or observing a runtime can take long enough for another client to begin a turn.
      const catalog = await client.request({ type: 'loadTaskState' })
      check()
      const latest =
        catalog.type === 'taskState' ? catalog.sessions.find((row) => row.id === task.id) : null
      const path =
        latest?.workspace?.kind === 'worktree'
          ? latest.workspace.path
          : catalog.type === 'taskState'
            ? catalog.projects.find((row) => row.id === task.project_id)?.path
            : null
      if (
        !latest ||
        latest.archived_at != null ||
        latest.project_id !== task.project_id ||
        path !== cwd ||
        latest.workspace?.kind === 'newWorktree' ||
        (latest.workspace?.kind === 'worktree' && latest.workspace.adoptedBy) ||
        (latest.history_generation ?? 0) !== (live.history_generation ?? 0) ||
        !sameSessionRuntimeOptions(live, latest)
      )
        throw new Error('The task changed before compaction.')
      const busy = blocked(latest, false)
      if (busy) return notify(busy)
      const result = await client.request({ type: 'compact' }, task.id, runtime)
      if (result.type !== 'ack') throw new Error('Could not confirm the compaction request.')
    })
  } finally {
    active.delete(task.id)
  }
}

export async function consumeCompact(
  text: string,
  target: CompactTarget | null,
  unchanged: () => boolean,
  clear: () => void,
) {
  if (text.trim() !== '/compact') return false
  if (!target || !target.current()) throw new Error('The task is unavailable. The draft was kept.')
  const supported = await supportsCompact(target)
  if (!target.current() || !unchanged()) return true
  if (!supported) return false
  clear()
  await compactContext(target)
  return true
}

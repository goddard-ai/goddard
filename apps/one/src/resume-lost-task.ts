import {
  promptConfigurationForSession,
  sameSessionRuntimeOptions,
  type AgentSession,
  type WakuClient,
} from '@waku/client'
import { startTaskRuntime } from './start-task-runtime'
import { withWorkspaceUse } from './workspace-use'

/** Resume only a provider-confirmed turn, with the daemon guarding admission. */
export function resumeLostTask(
  client: WakuClient,
  settled: AgentSession,
  current: () => boolean,
  onDispatch: () => void = () => {},
) {
  return withWorkspaceUse(settled.id, async () => {
    function checkConnection() {
      if (!current()) throw new Error('The daemon connection changed.')
    }
    function checkTask(task: AgentSession) {
      const expectedTurn = settled.turns.at(-1)
      const turn = task.turns.at(-1)
      if (
        Boolean(task.incognito) !== Boolean(settled.incognito) ||
        task.id !== settled.id ||
        task.status !== 'idle' ||
        task.archived_at != null ||
        task.project_id !== settled.project_id ||
        (task.history_generation ?? 0) !== (settled.history_generation ?? 0) ||
        (task.metadata_revision ?? 0) !== (settled.metadata_revision ?? 0) ||
        !sameSessionRuntimeOptions(task, settled) ||
        JSON.stringify(task.workspace ?? { kind: 'local' }) !==
          JSON.stringify(settled.workspace ?? { kind: 'local' }) ||
        JSON.stringify(task.provider_cursor ?? null) !==
          JSON.stringify(settled.provider_cursor ?? null) ||
        !task.provider_cursor ||
        !turn ||
        turn.id !== expectedTurn?.id ||
        turn.status !== 'interrupted' ||
        turn.interruption !== 'daemon' ||
        !turn.provider_turn_started ||
        task.workspace?.kind === 'newWorktree' ||
        (task.workspace?.kind === 'worktree' && task.workspace.adoptedBy)
      )
        throw new Error('The task changed before recovery.')
    }
    async function loadTask() {
      checkConnection()
      const reply = await client.request({
        type: 'hydrateSession',
        sessionId: settled.id,
      })
      checkConnection()
      if (reply.type !== 'session' || !reply.session)
        throw new Error('The task is unavailable.')
      checkTask(reply.session)
      return reply.session
    }
    let task = await loadTask()
    const catalog = await client.request({ type: 'loadTaskState' })
    checkConnection()
    if (catalog.type !== 'taskState')
      throw new Error('The task project is unavailable.')
    const project = catalog.projects.find((item) => item.id === task.project_id)
    if (!project) throw new Error('The task project is unavailable.')
    const cwd =
      task.workspace?.kind === 'worktree' ? task.workspace.path : project.path
    const runtimeId = await startTaskRuntime(
      client,
      task,
      cwd,
      checkConnection,
      'ifAbsent',
    )
    checkConnection()
    task = await loadTask()
    checkConnection()
    onDispatch()
    const result = await client.request(
      {
        type: 'resumeLostTurnPrompt',
        configuration: promptConfigurationForSession(task),
        providerCursor: task.provider_cursor!,
        turnId: crypto.randomUUID(),
        messageId: crypto.randomUUID(),
        historyGeneration: task.history_generation ?? 0,
        metadataRevision: task.metadata_revision ?? 0,
        expectedTurns: task.turns.map((turn) => turn.id),
        projectId: task.project_id,
        workspace: task.workspace ?? { kind: 'local' },
        cwd,
      },
      task.id,
      runtimeId,
    )
    if (result.type !== 'ack')
      throw new Error('The daemon did not acknowledge recovery.')
  })
}

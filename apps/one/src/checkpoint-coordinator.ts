import { capturesGitCheckpoints } from './managed-chats'
import { proxy, readonly } from 'onyxia/valtio'
import type { AgentSession, Checkpoint, WakuClient } from '@waku/client'

export type CapturedTurnCheckpoint = {
  cwd: string
  turnId: string
  historyGeneration: number
  checkpoint: Omit<Checkpoint, 'files'> & { files: readonly Readonly<Checkpoint['files'][number]>[] }
}

/** Capture endings observed by this connection before a queued turn starts. */
export function createCheckpointCoordinator(onError?: (message: string) => void) {
  const state = proxy({
    errors: {} as Record<string, string | undefined>,
    capturing: {} as Record<string, string | undefined>,
    captured: {} as Record<string, CapturedTurnCheckpoint | undefined>,
  })
  let client: WakuClient | null = null
  let generation = 0
  const observed = new Map<string, { turn?: string; cwd?: string }>()
  const pending = new Map<string, Promise<void>>()
  const statuses = new Map<string, string>()

  function setClient(next: WakuClient | null) {
    if (client === next) return
    client = next
    generation++
    state.errors = {}
    state.capturing = {}
    state.captured = {}
    observed.clear()
    pending.clear()
    statuses.clear()
  }

  function observe(tasks: readonly AgentSession[]) {
    for (const task of tasks) {
      if (client && !capturesGitCheckpoints(client, task)) {
        observed.delete(task.id)
        statuses.delete(task.id)
        delete state.errors[task.id]
        delete state.captured[task.id]
        delete state.capturing[task.id]
        continue
      }
      const busy = ['connecting', 'working', 'waiting', 'background'].includes(task.status)
      const previous = statuses.get(task.id)
      if (
        busy &&
        (!previous || !['connecting', 'working', 'waiting', 'background'].includes(previous))
      ) {
        delete state.errors[task.id]
        delete state.capturing[task.id]
        pending.delete(task.id)
        observed.set(task.id, {})
      }
      statuses.set(task.id, task.status)
      if (!busy && observed.has(task.id) && previous !== task.status) {
        capture(task.id)
      }
    }
  }

  function capture(taskId: string) {
    const turn = observed.get(taskId)
    if (turn === undefined || pending.has(taskId)) return
    void ensure(taskId).catch((cause) => {
      if (observed.get(taskId) !== turn) return
      const message =
        cause instanceof Error ? cause.message : 'Could not capture the turn checkpoint.'
      state.errors[taskId] = message
      onError?.(message)
    })
  }

  function retry(taskId: string) {
    if (state.errors[taskId]) capture(taskId)
  }

  function ensure(taskId: string): Promise<void> {
    const observedTurn = observed.get(taskId)
    if (!observedTurn) return Promise.resolve()
    const active = pending.get(taskId)
    if (active) return active
    const current = client
    const request = generation
    if (!current) return Promise.reject(new Error('The daemon is disconnected.'))
    const operation = (async () => {
      const response = await current.request({ type: 'hydrateSession', sessionId: taskId })
      if (generation !== request) throw new Error('The daemon connection changed.')
      if (response.type !== 'session' || response.session?.id !== taskId)
        throw new Error('Could not load the settled task.')
      const task = response.session
      // A list projection can predate a privacy change. Recheck the hydrated
      // session and the final catalog before asking the daemon to write a ref.
      function skipCapture() {
        if (observed.get(taskId) === observedTurn) {
          observed.delete(taskId)
          delete state.errors[taskId]
          delete state.captured[taskId]
        }
      }
      if (!capturesGitCheckpoints(current, task)) return skipCapture()
      if (['connecting', 'working', 'waiting', 'background'].includes(task.status))
        throw new Error('The task is still running.')
      const turn = task.turns.at(-1)
      if (!turn || turn.status === 'running') throw new Error('The turn has not settled yet.')
      // A second client can advance or rewind between attempts without this
      // connection ever observing a busy status. Never retarget a failed capture.
      const identity = JSON.stringify([
        task.project_id,
        task.history_generation ?? 0,
        turn.id,
        turn.turn_count,
        task.workspace?.kind === 'worktree' ? task.workspace.path : null,
      ])
      if (observedTurn.turn !== undefined && observedTurn.turn !== identity) {
        if (observed.get(taskId) === observedTurn) {
          observed.delete(taskId)
          delete state.errors[taskId]
        }
        throw new Error('The original turn or checkout changed before checkpoint recovery.')
      }
      observedTurn.turn = identity
      if (!turn.checkpoint) {
        if (observed.get(taskId) !== observedTurn)
          throw new Error('The task started another turn.')
        state.capturing[taskId] = turn.id
        const catalog = await current.request({ type: 'loadTaskState' })
        if (generation !== request) throw new Error('The daemon connection changed.')
        if (catalog.type !== 'taskState') throw new Error('Could not load the task project.')
        const listed = catalog.sessions.find((item) => item.id === taskId)
        if (listed && !capturesGitCheckpoints(current, listed)) return skipCapture()
        const project = catalog.projects.find((item) => item.id === task.project_id)
        if (!project) throw new Error('Could not find the task project for its checkpoint.')
        // The task can transfer its checkout while hydration is in flight.
        const workspace = task.workspace
        const cwd = workspace?.kind === 'worktree' ? workspace.path : project.path
        if (
          !listed ||
          !cwd ||
          (observedTurn.cwd !== undefined && observedTurn.cwd !== cwd) ||
          task.archived_at != null ||
          listed.archived_at != null ||
          listed.project_id !== task.project_id ||
          listed.status !== task.status ||
          (listed.history_generation ?? 0) !== (task.history_generation ?? 0) ||
          observed.get(taskId) !== observedTurn ||
          workspace?.kind === 'newWorktree' ||
          listed.workspace?.kind === 'newWorktree' ||
          (workspace?.kind === 'worktree'
            ? workspace.adoptedBy ||
              listed.workspace?.kind !== 'worktree' ||
              listed.workspace.adoptedBy ||
              listed.workspace.path !== cwd
            : listed.workspace?.kind === 'worktree')
        )
          throw new Error('The task or workspace changed before the checkpoint could be captured.')
        observedTurn.cwd = cwd
        const untouched =
          turn.status === 'interrupted' &&
          !task.transcript_blocks.some(
            (block) =>
              block.turn_id === turn.id &&
              block.content.kind === 'activities' &&
              block.content.data.some(
                (activity) =>
                  (activity.file_changes?.length ?? 0) > 0 ||
                  ['command', 'fileChange', 'tool'].includes(activity.kind),
              ),
          )
        const captured = await current.request({
          type: 'workspace',
          operation: {
            type: 'captureTurn',
            cwd,
            session_id: task.id,
            turn_count: turn.turn_count,
            untouched,
            identity: { turn_id: turn.id, history_generation: task.history_generation ?? 0 },
          },
        })
        if (generation !== request) throw new Error('The daemon connection changed.')
        if (captured.type !== 'workspace' || captured.result.type !== 'checkpoint')
          throw new Error('The daemon did not return the turn checkpoint.')
        if (observed.get(taskId) === observedTurn && captured.result.checkpoint?.status === 'ready') {
          delete state.captured[taskId]
          state.captured[taskId] = {
            cwd, turnId: turn.id, historyGeneration: task.history_generation ?? 0,
            checkpoint: captured.result.checkpoint,
          }
          const tasks = Object.keys(state.captured)
          if (tasks.length > 64) delete state.captured[tasks[0]!]
        }
      }
      if (observed.get(taskId) !== observedTurn) throw new Error('The task started another turn.')
      delete state.errors[taskId]
      observed.delete(taskId)
    })()
    pending.set(taskId, operation)
    void operation
      .finally(() => {
        if (pending.get(taskId) === operation) {
          pending.delete(taskId)
          delete state.capturing[taskId]
        }
      })
      .catch(() => {})
    return operation
  }

  return { setClient, observe, ensure, retry, state: readonly(state) }
}

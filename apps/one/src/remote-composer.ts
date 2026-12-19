import type { PendingSubmission, remoteSubmission } from './remote-submission'
import { sameSessionRuntimeOptions } from '@waku/client'
import type { AgentSession, MessageAttachment, QueuedMessage, WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import type { RemoteQueue } from './remote-follow-ups'
import type { AnnotationSubmission } from './annotation-submission'
import { commandPresentation, resolveAnnotatedCommand } from './command-submission'
import { sendRemotePrompt } from './send-prompt'

const stores = new WeakMap<object, ReturnType<typeof createComposerDraftStore>>()

export function remoteDraftStore(identity: object) {
  let store = stores.get(identity)
  if (!store) {
    store = createComposerDraftStore()
    stores.set(identity, store)
  }
  return store
}

export function remoteComposerActions(
  client: WakuClient | null,
  current: () => boolean,
  observe: (task: AgentSession) => Promise<void>,
  refresh: () => void,
  pick: (client: WakuClient) => Promise<MessageAttachment[]>,
  queue?: RemoteQueue | null,
) {
  function active() {
    if (!client?.connected || !current()) throw new Error('The remote connection changed.')
    return client
  }
  return {
    allowAnnotations: true,
    async pick() {
      const files = await pick(active())
      active()
      return files
    },
    async stop(task: AgentSession) {
      const attached = await active().request({ type: 'attachSession' }, task.id)
      if (attached.type !== 'sessionRuntime' || !attached.runtimeId)
        throw new Error('The task has no active runtime.')
      const response = await active().request({ type: 'cancel' }, task.id, attached.runtimeId)
      if (response.type !== 'ack') throw new Error('The daemon did not acknowledge stop.')
      if (current()) refresh()
    },
    async send(
      task: AgentSession,
      text: string,
      attachments: MessageAttachment[],
      steer: boolean,
      annotations?: AnnotationSubmission,
      recovery?: { journal: ReturnType<typeof remoteSubmission>; version: number },
    ) {
      if (recovery && (recovery.journal.read() || recovery.journal.sending()))
        throw new Error('Check the previous remote submission first.')
      const response = await active().request({ type: 'hydrateSession', sessionId: task.id })
      active()
      if (
        response.type !== 'session' ||
        !response.session ||
        response.session.id !== task.id ||
        response.session.project_id !== task.project_id ||
        !!response.session.incognito !== !!task.incognito ||
        response.session.archived_at != null
      )
        throw new Error('The remote task is unavailable.')
      const workspace = response.session.workspace
      if (workspace?.kind === 'worktree' && workspace.adoptedBy)
        throw new Error('This task cannot be resumed in its current workspace.')
      if (!sameSessionRuntimeOptions(task, response.session))
        throw new Error('Task settings changed. Reload the task before sending.')
      annotations = commandPresentation(text, annotations)
      if (annotations) {
        const session = response.session
        let root = session.workspace?.kind === 'worktree' ? session.workspace.path : undefined
        if (!root) {
          const catalog = await active().request({ type: 'loadTaskState' })
          if (catalog.type === 'taskState')
            root = catalog.projects.find((project) => project.id === session.project_id)?.path
        }
        if (!root) throw new Error('The remote project is unavailable.')
        annotations = await resolveAnnotatedCommand(
          active(),
          session,
          root,
          text,
          attachments,
          annotations,
        )
        active()
      }
      if (['connecting', 'working', 'waiting', 'background'].includes(response.session.status)) {
        if (!queue) throw new Error('The remote queue is unavailable.')
        if (steer) await queue.enqueueSteer(response.session, text, attachments, annotations)
        else await queue.enqueue(response.session, text, attachments, annotations)
        return
      }
      if (recovery && task.incognito) throw new Error('Incognito drafts cannot be persisted.')
      let pending: PendingSubmission | undefined
      try {
        await sendRemotePrompt(
          active(),
          task,
          text,
          async () => {
            active()
            await observe(task)
            active()
          },
          attachments,
          annotations,
          active,
          undefined,
          recovery
            ? (ids) => {
                pending = recovery.journal.begin(ids, recovery.version)
              }
            : undefined,
        )

        if (pending && recovery)
          await recovery.journal.finish(pending, 'confirmed', recovery.version)
      } catch (error) {
        if (!pending) throw error
        // The durable checkpoint owns recovery; do not also offer the in-memory retry.
        throw new Error('Check the remote task before sending again.', { cause: error })
      } finally {
        if (pending) recovery?.journal.release(pending)
      }
      if (current()) refresh()
    },
    async retryQueuedSave(taskId: string, message: QueuedMessage, steerTurnId?: string | null) {
      active()
      if (
        !queue ||
        !('retryUncertainSave' in queue) ||
        typeof queue.retryUncertainSave !== 'function'
      )
        throw new Error('The remote queue is unavailable.')
      await queue.retryUncertainSave(taskId, message, steerTurnId)
    },
  }
}

import type { PendingSubmission, remoteSubmission } from './remote-submission'
import { sameSessionRuntimeOptions } from '@waku/client'
import type { AgentSession, MessageAttachment, QueuedMessage, WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import type { RemoteQueue } from './remote-follow-ups'
import type { AnnotationSubmission } from './annotation-submission'
import { commandPresentation, resolveAnnotatedCommand } from './command-submission'
import { sendRemotePrompt } from './send-prompt'
import { remoteQueueJournal } from './remote-queue-journal'
import { stopTaskRecovery } from './recovery-stop'
import { stopRecoveringTask } from './stop-recovering-task'

const stores = new WeakMap<object, ReturnType<typeof createComposerDraftStore>>()

export function remoteDraftStore(identity: object) {
  let store = stores.get(identity)
  if (!store) {
    store = createComposerDraftStore(null, remoteQueueJournal(identity).journal)
    stores.set(identity, store)
  }
  return store
}

export function remoteComposerActions(
  client: WakuClient | null,
  current: () => boolean,
  observe: (task: AgentSession) => Promise<void>,
  refresh: () => void,
  pick: (client: WakuClient, current?: () => boolean) => Promise<MessageAttachment[]>,
  queue?: RemoteQueue | null,
  requireQueue = false,
) {
  function active() {
    if (!client?.connected || !current()) throw new Error('The remote connection changed.')
    return client
  }
  return {
    allowAnnotations: true,
    async pick(visit: () => boolean = () => true) {
      const owner = active()
      const files = await pick(owner, () => visit() && current() && owner.connected)
      active()
      return files
    },
    async stop(task: AgentSession) {
      const stoppingRecovery = stopTaskRecovery(active(), task.id)
      const attached = await active().request({ type: 'attachSession' }, task.id)
      if (attached.type === 'sessionRuntime' && !attached.runtimeId && stoppingRecovery) {
        await stopRecoveringTask(active(), task.id, current)
        if (current()) refresh()
        return
      }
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
      function activeSend() {
        const owner = active()
        if (requireQueue && (!queue || !queue.allowsComposerSend(task.id, owner)))
          throw new Error('Wait for remote task recovery before sending.')
        return owner
      }
      if (recovery && (recovery.journal.read() || recovery.journal.sending()))
        throw new Error('Check the previous remote submission first.')
      const response = await activeSend().request({ type: 'hydrateSession', sessionId: task.id })
      activeSend()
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
          const catalog = await activeSend().request({ type: 'loadTaskState' })
          if (catalog.type === 'taskState')
            root = catalog.projects.find((project) => project.id === session.project_id)?.path
        }
        if (!root) throw new Error('The remote project is unavailable.')
        annotations = await resolveAnnotatedCommand(
          activeSend(),
          session,
          root,
          text,
          attachments,
          annotations,
        )
        activeSend()
      }
      if (['connecting', 'working', 'waiting', 'background'].includes(response.session.status)) {
        if (!queue) throw new Error('The remote queue is unavailable.')
        const id = steer
          ? await queue.enqueueSteer(response.session, text, attachments, annotations)
          : await queue.enqueue(response.session, text, attachments, annotations)
        return response.session.incognito ? undefined : id
      }
      if (recovery && task.incognito) throw new Error('Incognito drafts cannot be persisted.')
      let pending: PendingSubmission | undefined
      try {
        await sendRemotePrompt(
          activeSend(),
          task,
          text,
          async () => {
            activeSend()
            await observe(task)
            activeSend()
          },
          attachments,
          annotations,
          activeSend,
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

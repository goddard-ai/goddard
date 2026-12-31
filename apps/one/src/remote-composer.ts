import { grantAgentRename } from './rename-submission'
import { managedProject } from './managed-chats'
import type { BackgroundWork } from './background-work'
import type { PendingSubmission, remoteSubmission } from './remote-submission'
import type { AgentSession, MessageAttachment, QueuedMessage, WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import type { RemoteQueue } from './remote-follow-ups'
import type { AnnotationSubmission } from './annotation-submission'
import { commandPresentation, resolveAnnotatedCommand } from './command-submission'
import { loadComposerTarget, needsFollowUpQueue, sendLocalComposerPrompt, sendRemotePrompt } from './send-prompt'
import { remoteQueueJournal } from './remote-queue-journal'
import { stopOwnedTask } from './stop-recovering-task'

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
  work?: BackgroundWork | null,
  localReceipt?: (taskId: string, messageId: string) => void,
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
      await stopOwnedTask(active(), task.id, current, work)
      if (current()) refresh()
    },
    async send(
      task: AgentSession,
      text: string,
      attachments: MessageAttachment[],
      steer: boolean,
      annotations?: AnnotationSubmission,
      options?: 'suggestion' | 'continue' | { journal: ReturnType<typeof remoteSubmission>; version: number; source?: 'suggestion' | 'continue' },
    ) {
      const recovery = typeof options === 'object' ? options : undefined
      const source = typeof options === 'string' ? options : recovery?.source
      function activeSend() {
        const owner = active()
        if (requireQueue && (!queue || !queue.allowsComposerSend(task.id, owner)))
          throw new Error('Wait for remote task recovery before sending.')
        return owner
      }
      if (recovery && (recovery.journal.read() || recovery.journal.sending()))
        throw new Error('Check the previous remote submission first.')
      let session = await loadComposerTarget(activeSend(), task, steer)
      activeSend()
      if (source !== 'continue') annotations = commandPresentation(text, annotations, source)
      if (annotations) {
        let root = session.workspace?.kind === 'worktree' ? session.workspace.path : undefined
        if (!root) {
          const catalog = await activeSend().request({ type: 'loadTaskState' })
          if (catalog.type === 'taskState')
            root = catalog.projects.find((project) => project.id === session.project_id)?.path ??
              (await managedProject(activeSend(), session, current))?.path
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
        if (annotations.requestAgentRename) await grantAgentRename(activeSend(), session)
        // Direct sends hydrate again in submitPrompt. Queued sends need the
        // same check after command discovery, including the original steer turn.
        if (annotations.requestAgentRename || needsFollowUpQueue(session)) {
          session = await loadComposerTarget(activeSend(), session, steer)
          activeSend()
          if (annotations.requestAgentRename && !session.agent_rename_allowed)
            throw new Error('Rename permission changed.')
        }
      }
      if (needsFollowUpQueue(session)) {
        if (source === 'continue') throw new Error('The task already resumed.')
        if (!queue) throw new Error('The remote queue is unavailable.')
        const id = steer
          ? await queue.enqueueSteer(session, text, attachments, annotations)
          : await queue.enqueue(session, text, attachments, annotations)
        return session.incognito ? undefined : id
      }
      if (localReceipt) {
        const receipt = await sendLocalComposerPrompt(
          activeSend(), task, text, () => observe(task), attachments, annotations,
          activeSend, localReceipt, source === 'continue',
        )
        if (current()) refresh()
        return receipt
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
                pending = recovery.journal.begin(ids, recovery.version, source === 'continue')
              }
            : undefined,
          source === 'continue',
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
    async checkQueuedSave(taskId: string, message: QueuedMessage, steerTurnId?: string | null) {
      active()
      if (!queue) throw new Error('The remote queue is unavailable.')
      const found = await queue.checkUncertainSave(taskId, message, steerTurnId)
      active()
      return found
    },
  }
}

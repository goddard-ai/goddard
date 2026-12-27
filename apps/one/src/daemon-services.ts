import type { AgentSession, WakuClient } from '@waku/client'
import { createCheckpointCoordinator } from './checkpoint-coordinator'
import { createComposerDraftStore } from './composer-draft-store'
import { createFollowUpStore } from './follow-up-store'
import { createLiveRuntimeStore } from './live-runtime-store'
import { createTranscriptStore } from './transcript-store'
import { createUnseenReplies } from './unseen-replies'
import { createQueueSaveJournal } from './queue-save-journal'

type Checkpoints = ReturnType<typeof createCheckpointCoordinator>
type Options = {
  changed(identity: string): void
  isSelected(identity: string, task: AgentSession): boolean
  beforeDispatch(identity: string, taskId: string, checkpoints: Checkpoints): Promise<void>
  checkMutation(identity: string, taskId: string): void
  checkpointError(identity: string, message: string): void
}

/** Keep task state, draft state and runtime handoffs owned by one daemon identity. */
export function createDaemonServices(identity: string, options: Options) {
  let client: WakuClient | null = null
  let bindingCurrent: () => boolean = () => false
  let binding = 0
  const transcript = createTranscriptStore()
  const queueSaveJournal = createQueueSaveJournal(identity)
  const drafts = createComposerDraftStore(null, queueSaveJournal)
  const live: ReturnType<typeof createLiveRuntimeStore> = createLiveRuntimeStore(
    () => options.changed(identity),
    undefined,
    (taskId, id) => {
      const item = followUps.queues[taskId]?.find((entry) => entry.id === id) ??
        followUps.previews[taskId]?.find((entry) => entry.id === id)
      if (!item) return
      return {
        id,
        content: item.content,
        created_at: item.created_at,
        display_content: item.display_content,
        attachments: item.attachments?.map((attachment) => ({ ...attachment })),
        atoms: item.atoms?.map((atom) => ({ ...atom })),
      }
    },
  )
  const unseen = createUnseenReplies()
  const checkpoints = createCheckpointCoordinator((message) =>
    options.checkpointError(identity, message),
  )
  const followUps = createFollowUpStore(
    () => options.changed(identity),
    async (task, origin) => {
      if (client !== origin || !origin.connected || !bindingCurrent())
        throw new Error('The daemon connection changed.')
      if (options.isSelected(identity, task)) await live.open(origin, task)
      if (client !== origin || !origin.connected || !bindingCurrent())
        throw new Error('The daemon connection changed.')
    },
    async (taskId) => {
      if (!client || !bindingCurrent()) throw new Error('The daemon connection changed.')
      const current = binding
      await options.beforeDispatch(identity, taskId, checkpoints)
      if (binding !== current || !client || !bindingCurrent())
        throw new Error('The daemon connection changed.')
    },
    identity,
    (taskId) => {
      if (!client || !bindingCurrent()) throw new Error('The daemon connection changed.')
      options.checkMutation(identity, taskId)
    },
    queueSaveJournal,
  )
  function bindClient(next: WakuClient | null, isCurrent: () => boolean = () => true): () => void {
    const current = ++binding
    bindingCurrent = next ? isCurrent : () => false
    if (client !== next) {
      client = next
      transcript.clear()
      live.clear()
      checkpoints.setClient(next)
      followUps.setClient(next)
      drafts.setClient(next)
    }
    return () => {
      if (binding !== current) return
      binding++
      client = null
      bindingCurrent = () => false
      transcript.clear()
      live.clear()
      checkpoints.setClient(null)
      followUps.setClient(null)
      drafts.setClient(null)
    }
  }
  return {
    transcript,
    drafts,
    live,
    unseen,
    checkpoints,
    followUps,
    bindClient,
  }
}

/** Retain independent state even when a daemon disconnects or another is selected. */
export function createDaemonServiceRegistry(options: Options) {
  const entries = new Map<string, ReturnType<typeof createDaemonServices>>()
  return {
    forDaemon(identity: string) {
      let services = entries.get(identity)
      if (!services) {
        services = createDaemonServices(identity, options)
        entries.set(identity, services)
      }
      return services
    },
  }
}

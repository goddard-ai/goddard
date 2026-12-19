import type { AgentSession, MessageAttachment, WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { sendPrompt } from './send-prompt'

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
) {
  function active() {
    if (!client?.connected || !current()) throw new Error('The remote connection changed.')
    return client
  }
  return {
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
      annotations?: unknown,
    ) {
      if (annotations) throw new Error('Remote annotations are not supported yet.')
      if (steer && ['connecting', 'working', 'waiting', 'background'].includes(task.status))
        throw new Error('Remote steering is not supported yet.')
      await sendPrompt(
        active(),
        task,
        text,
        async () => {
          active()
          await observe(task)
          active()
        },
        undefined,
        undefined,
        attachments,
      )
      if (current()) refresh()
    },
    async retryQueuedSave() {
      throw new Error('Remote queue recovery is not supported yet.')
    },
  }
}

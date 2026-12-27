import type {
  WakuClient,
  WireframeCommentThread as Thread,
  WireframeCommentOperation as Operation,
} from '@waku/client'
import type { HtmlWireframe } from './html-wireframe'

export type Discussion = {
  client: WakuClient
  session: string
  path: string
  model: HtmlWireframe
}

type Mutation = Exclude<Operation, { type: 'get' | 'list' }>

function quote(text: string) {
  return text
    .replace(/\r\n/g, '\n')
    .replace(/\n$/, '')
    .split('\n')
    .map((line) => '> ' + line + '\n')
    .join('')
}

export function wireframeFeedback({ path, model }: Discussion, thread: Thread) {
  let text = `\nWireframe feedback: ${path}\nDocument: ${model.id}\nPreview revision: ${model.revision}\nScreen: ${thread.screen}\nAnchor: ${thread.anchor ?? 'screen'} (${thread.label})\nThread: ${thread.id}\nCreation revision: ${thread.revision}\n`
  for (const message of thread.messages)
    text += `\n${message.authorLabel} (message ${message.id}):\n${quote(message.body)}`
  return text + '\n'
}

function savedFeedback({ path, model }: Discussion, threads: Thread[], op: Operation) {
  if (op.type !== 'add' && op.type !== 'reply') return
  const target = op.type === 'reply' ? threads.find((t) => t.id === op.thread) : op
  if (!target) return
  let text = `Wireframe feedback: ${path}\nDocument: ${model.id}\nPreview revision: ${model.revision}\nScreen: ${target.screen}\nAnchor: ${target.anchor ?? 'screen'}\n`
  if ('id' in target) text += `Thread: ${target.id} (${target.label})\n`
  return text + '\nUser:\n' + quote(op.body)
}

export function watchWireframeComments(
  owner: Discussion,
  callbacks: {
    publish(threads: Thread[], key: string | null): Promise<void>
    feedback(): FeedbackTarget | undefined
    error(message: string): void
  },
) {
  const { client, session, path, model } = owner
  let threads: Thread[] = []
  let disposed = false
  let online = false
  let generation = 0
  let busy = false
  let refresh = false
  const queue: { operation: Mutation; target?: FeedbackTarget }[] = []
  async function drain() {
    if (disposed || busy || !online) return
    const pending = queue.shift()
    const next = pending?.operation
    if (!next && !refresh) return
    if (!next) refresh = false
    busy = true
    const visit = generation
    const current = () => !disposed && visit === generation
    const updates: Thread[] = []
    const feedback = next && savedFeedback(owner, threads, next)
    let operation: Operation = next ?? { type: 'list', offset: 0 }
    try {
      for (;;) {
        const result = await client.request(
          {
            type: 'wireframeComments',
            path,
            document: model.id,
            revision: model.revision,
            operation,
          },
          session,
        )
        if (generation !== visit) return
        if (
          result.type !== 'wireframeComments' ||
          result.page.document !== model.id ||
          result.page.path !== path
        )
          throw new Error('Unexpected wireframe comment response.')
        const { nextOffset, threads: page } = result.page
        if (nextOffset !== null && (!page.length || nextOffset !== updates.length + page.length))
          throw new Error('Invalid wireframe comment page.')
        // The mutation reply acknowledges the note. Later pages only refresh
        // the view, which may already have closed or switched documents.
        if (feedback && pending?.target && operation === next) {
          void pending.target.stage(feedback, false).catch(() => {
            if (current()) callbacks.error('Comment saved. Could not attach feedback to the draft.')
          })
        }
        if (!current()) return
        updates.push(...page)
        if (nextOffset === null) break
        operation = { type: 'list', offset: nextOffset }
      }
      threads = updates
      await callbacks.publish(threads, next && 'key' in next ? next.key : null)
    } catch (error) {
      if (current())
        callbacks.error(error instanceof Error ? error.message : 'Could not load comments.')
    } finally {
      busy = false
      void drain()
    }
  }
  function reload() {
    refresh = true
    void drain()
  }
  const broadcasts = client.subscribeWireframeComments((task, id) => {
    if (task === session && id === model.id) reload()
  })
  const connection = client.subscribeConnectionState((status) => {
    const connected = status === 'connected'
    if (connected === online) return
    online = connected
    generation++
    if (online) reload()
    else {
      queue.length = 0
      callbacks.error('Select a connected task to save comments.')
    }
  })
  return {
    mutate(operation: Mutation) {
      if (disposed) return
      if (!online) return callbacks.error('Select a connected task to save comments.')
      const target =
        operation.type === 'add' || operation.type === 'reply' ? callbacks.feedback() : undefined
      queue.push({ operation, target })
      void drain()
    },
    stage(id: string) {
      const thread = threads.find((t) => t.id === id)
      if (!thread || disposed) return
      void callbacks
        .feedback()
        ?.stage(wireframeFeedback(owner, thread), true)
        .catch(() => {
          if (!disposed) callbacks.error('Could not attach feedback to the draft.')
        })
    },
    stop() {
      disposed = true
      queue.length = 0
      broadcasts()
      connection()
    },
  }
}

export type FeedbackTarget = {
  stage(text: string, focus: boolean): Promise<void>
  focus(): void
}

// Only the controller can select a task, path or revision. Shell messages
// supply the fields of individual operations, never a daemon command.
export function commentMutation(
  message: Record<string, unknown>,
  model: HtmlWireframe,
  threads: Thread[],
): Mutation | null {
  const { type, screen, anchor, body, key, thread, message: id, resolved } = message
  if (type === 'add' || type === 'reply') {
    if (typeof key !== 'string' || !key || typeof body !== 'string' || !body.trim()) return null
    if (type === 'add') {
      const item = model.screens.find((s) => s.id === screen)
      if (
        !item ||
        !(
          anchor === null ||
          (typeof anchor === 'string' && item.anchors.some((a) => a.id === anchor))
        )
      )
        return null
      return { type, screen: item.id, anchor, body, key }
    }
    if (typeof thread === 'string' && threads.some((t) => t.id === thread))
      return { type, thread, body, key }
  }
  if (typeof thread !== 'string') return null
  const item = threads.find((t) => t.id === thread)
  if (!item) return null
  if (type === 'read' && typeof id === 'string' && item.messages.some((m) => m.id === id))
    return { type, thread, message: id }
  if (type === 'resolve' && typeof resolved === 'boolean') return { type, thread, resolved }
  return null
}

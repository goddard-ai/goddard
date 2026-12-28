import {
  atomVisibleText,
  isAgentQueuedMessage,
  mergeAgentQueuedMessages,
  type AgentSession,
  type QueuedMessage,
  type WakuClient,
} from '@waku/client'
import { continuePrompt } from './continue-turn'
import { counselReviewPrompt } from './managed-chats'
import type { SavedTranscript } from './transcript-data'

export function isQueueContinuation(message: QueuedMessage) {
  return (
    !!message.hidden &&
    (message.content.trim() === continuePrompt ||
      (!isAgentQueuedMessage(message) && message.content === counselReviewPrompt))
  )
}

export function queueCardRows(
  taskId: string,
  user: readonly QueuedMessage[],
  live: AgentSession | null | undefined,
  saved: SavedTranscript | null,
  boss: boolean,
  transcript: ReadonlySet<string>,
  pending: readonly QueuedMessage[] = [],
) {
  const source =
    live?.id === taskId
      ? live.queued_messages
      : saved?.kind === 'legacy' && saved.session.id === taskId
        ? saved.session.queued_messages
        : saved?.kind === 'window' &&
            saved.window.sessionId === taskId &&
            !saved.window.hasMoreAfter
          ? saved.window.queuedMessages
          : undefined
  const agent = boss ? [] : (source?.filter(isAgentQueuedMessage) ?? [])
  const ids = new Set(agent.map((message) => message.id))
  const merged = agent.length
    ? mergeAgentQueuedMessages(
        user.filter((row) => !ids.has(row.id)),
        agent,
      )
    : user.filter((row) => !isAgentQueuedMessage(row))
  const saving = new Set(pending.map((row) => row.id))
  if (pending.length) {
    const known = new Set(merged.map((row) => row.id))
    for (const row of pending) if (!known.has(row.id)) merged.push(row)
  }
  return merged.flatMap((message) => {
    const daemon = isAgentQueuedMessage(message)
    if (transcript.has(message.id)) return []
    const continuation = isQueueContinuation(message)
    return message.hidden && !continuation
      ? []
      : [{ message, daemon, continuation, saving: saving.has(message.id) }]
  })
}

export async function cancelAgentPrompt(
  client: WakuClient | null,
  taskId: string,
  message: QueuedMessage,
) {
  if (!client?.connected || !isAgentQueuedMessage(message))
    throw new Error('The queued agent message is unavailable.')
  const reply = await client.request(
    { type: 'cancelQueuedPrompt', queuedMessageId: message.id },
    taskId,
  )
  if (reply.type !== 'ack') throw new Error('The daemon did not confirm cancellation.')
}

// Recognize annotation blocks only when both the provider prefix and visible
// quotes agree. A user can type identical headings in an ordinary prompt.
function quotes(prompt: string, visible: string) {
  const labels: string[] = []
  while (prompt.startsWith('Annotation ' + (labels.length + 1) + ':\n> ')) {
    const end = prompt.indexOf('\nComment: ')
    if (end < 0) return
    const quote = prompt.slice(prompt.indexOf('\n') + 1, end)
    const blockEnd = prompt.indexOf('\n\n', end + 10)
    if (blockEnd < 0) return
    const comment = prompt
      .slice(end + 10, blockEnd)
      .replace(/\nSource: [^\n]*$/, '')
      .trim()
    const block = quote + '\n' + (comment ? '\n' + comment + '\n' : '') + '\n'
    if (!visible.startsWith(block)) return
    labels.push(comment.split('\n')[0]?.trim() || quote.slice(2).split('\n')[0]!.trim())
    prompt = prompt.slice(blockEnd + 2)
    visible = visible.slice(block.length)
  }
  if (
    labels.length &&
    prompt.startsWith('When responding, refer to the annotations above by their label')
  )
    return { labels, visible }
}

export function queuePreview(message: QueuedMessage) {
  const value = message.display_content ?? message.content
  const annotations = quotes(message.content, value)
  const parts: { text: string; chip?: boolean }[] = (annotations?.labels ?? []).map((text) => ({
    text,
    chip: true,
  }))
  const body = annotations?.visible ?? value
  for (const part of body.split(/(\uFFF9[^\uFFFA]*\uFFFA)/u)) {
    if (part)
      parts.push({
        text: atomVisibleText(part),
        chip: part.startsWith('\uFFF9') && part.endsWith('\uFFFA'),
      })
  }
  if (!value.trim())
    return [{ text: message.attachments?.map((a) => a.name).join(', ') ?? '', chip: false }]
  return parts
}

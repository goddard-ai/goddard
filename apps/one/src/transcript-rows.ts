import type { ActivityItem, Message, PayloadDescriptor } from '@waku/client'
import type { SavedTranscript } from './transcript-data'
import type { LiveTranscript } from './live-transcript'
import { utf8Length } from './utf8'

export type TranscriptRow =
  | {
      kind: 'message'
      key: string
      message: Message
      partial: boolean
      payload?: PayloadDescriptor
    }
  | {
      kind: 'activity-group'
      key: string
      items: Array<{ activity: ActivityItem; payloads: PayloadDescriptor[] }>
    }
  | { kind: 'reasoning'; key: string; content: string }

export function transcriptRows(data: SavedTranscript): TranscriptRow[] {
  if (data.kind === 'window') {
    const rows: TranscriptRow[] = []
    for (const entry of data.window.entries) {
      if (entry.data.kind === 'activity') {
        const key =
          entry.blockIndex == null
            ? `activity-${entry.data.activity.id}`
            : `block-${entry.blockIndex}`
        const previous = rows.at(-1)
        const item = { activity: entry.data.activity, payloads: entry.data.payloads }
        if (previous?.kind === 'activity-group' && previous.key === key) previous.items.push(item)
        else rows.push({ kind: 'activity-group', key, items: [item] })
        continue
      }
      const { message, payloads } = entry.data
      if (message.hidden) continue
      const field = message.display_content != null ? 'displayContent' : 'content'
      const payload = payloads?.find((descriptor) => descriptor.field === field)
      const text = message.display_content ?? message.content
      const partial = Boolean(payload && utf8Length(text) < payload.bytes)
      rows.push({ kind: 'message', key: `message-${message.id}`, message, partial, payload })
    }
    return rows
  }
  return sessionRows(data.session)
}

/** Render live reducer state with the loaded window's payload descriptors. */
export function liveTranscriptRows(data: LiveTranscript): TranscriptRow[] {
  const blockKeys = new Map<string, string>()
  for (const entry of data.window.entries) {
    if (entry.data.kind === 'activity') {
      blockKeys.set(
        entry.data.activity.id,
        entry.blockIndex == null
          ? `activity-${entry.data.activity.id}`
          : `block-${entry.blockIndex}`,
      )
    }
  }
  return sessionRows(data.session, data.payloads, blockKeys)
}

function sessionRows(
  session: Extract<SavedTranscript, { kind: 'legacy' }>['session'],
  payloads?: Map<string, PayloadDescriptor[]>,
  blockKeys?: Map<string, string>,
): TranscriptRow[] {
  const { messages, transcript_blocks: blocks } = session
  const rows: TranscriptRow[] = []
  const byAnchor = new Map<number, Array<{ block: (typeof blocks)[number]; blockIndex: number }>>()
  blocks.forEach((block, blockIndex) => {
    const anchor = Math.min(block.after_message, messages.length)
    const group = byAnchor.get(anchor) ?? []
    group.push({ block, blockIndex })
    byAnchor.set(anchor, group)
  })
  for (let index = 0; index <= messages.length; index++) {
    for (const { block, blockIndex } of byAnchor.get(index) ?? []) {
      if (block.content.kind === 'reasoning')
        rows.push({
          kind: 'reasoning',
          key: `reasoning-${blockIndex}`,
          content: block.content.data.content,
        })
      else if (block.content.data.length)
        rows.push({
          kind: 'activity-group',
          key:
            blockKeys?.get(block.content.data[0]!.id) ??
            (blockKeys ? `live-block-${blockIndex}` : `block-${blockIndex}`),
          items: block.content.data.map((activity) => ({
            activity,
            payloads: payloads?.get(activity.id) ?? [],
          })),
        })
    }
    const message = messages[index]
    if (message && !message.hidden) {
      const field = message.display_content != null ? 'displayContent' : 'content'
      const payload = payloads?.get(message.id)?.find((descriptor) => descriptor.field === field)
      const text = message.display_content ?? message.content
      rows.push({
        kind: 'message',
        key: `message-${message.id}`,
        message,
        partial: Boolean(payload && utf8Length(text) < payload.bytes),
        payload,
      })
    }
  }
  return rows
}

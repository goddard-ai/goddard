import type { ActivityItem, Message } from '@waku/client'
import type { SavedTranscript } from './transcript-data'

export type TranscriptRow =
  | { kind: 'message'; key: string; message: Message; partial: boolean }
  | { kind: 'activity'; key: string; activity: ActivityItem }
  | { kind: 'reasoning'; key: string; content: string }

export function transcriptRows(data: SavedTranscript): TranscriptRow[] {
  if (data.kind === 'window') {
    return data.window.entries.flatMap((entry): TranscriptRow[] => {
      if (entry.data.kind === 'activity') return [{ kind: 'activity', key: `activity-${entry.data.activity.id}`, activity: entry.data.activity }]
      const { message, contentWindow } = entry.data
      if (message.hidden) return []
      return [{ kind: 'message', key: `message-${message.id}`, message, partial: Boolean(contentWindow && contentWindow.offset + contentWindow.len < contentWindow.total) }]
    })
  }
  const { messages, transcript_blocks: blocks } = data.session
  const rows: TranscriptRow[] = []
  const byAnchor = new Map<number, Array<{ block: typeof blocks[number]; blockIndex: number }>>()
  blocks.forEach((block, blockIndex) => {
    const anchor = Math.min(block.after_message, messages.length)
    const group = byAnchor.get(anchor) ?? []
    group.push({ block, blockIndex })
    byAnchor.set(anchor, group)
  })
  for (let index = 0; index <= messages.length; index++) {
    for (const { block, blockIndex } of byAnchor.get(index) ?? []) {
      if (block.content.kind === 'reasoning') rows.push({ kind: 'reasoning', key: `reasoning-${blockIndex}`, content: block.content.data.content })
      else for (const activity of block.content.data) rows.push({ kind: 'activity', key: `activity-${activity.id}`, activity })
    }
    const message = messages[index]
    if (message && !message.hidden) rows.push({ kind: 'message', key: `message-${message.id}`, message, partial: false })
  }
  return rows
}

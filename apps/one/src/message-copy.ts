import { displayMessage } from './message-display'
import {
  assistantResponseFooters,
  atomVisibleText,
  isContextCompaction,
  turnAnswerStart,
  type Message,
} from '@waku/client'
import type { SavedTranscript } from './transcript-data'
import type { LiveTranscript } from './live-transcript'
import { utf8Length } from './utf8'

// The footer for a turn can represent several assistant parts. Do not offer
// a partial answer until all of those parts are available.
export function canCopyMessage(message: Message, partial: boolean): boolean {
  return (
    !partial &&
    (message.role === 'user' ||
      (message.role === 'assistant' && !message.turn_id && !message.streaming))
  )
}

/** Plain-text clipboard fallback matching the desktop's folded-paste expansion. */
export function messageCopyText(message: Message): string {
  const { text, atoms } = displayMessage(message)
  let rest = text
  let result = ''
  let index = 0
  while (true) {
    const start = rest.indexOf('\uFFF9')
    if (start < 0) break
    const inner = rest.slice(start + 1)
    const end = inner.indexOf('\uFFFA')
    if (end < 0) break
    result += rest.slice(0, start)
    const span = inner.slice(0, end)
    const atom = atoms?.[index++]
    const selectors = span.match(/^[\uFE00-\uFE0F]+/)?.[0].length ?? 0
    if (!span.startsWith('\uFFFB') && selectors !== 32 && atom) {
      result += `\n\n> **Pasted text**\n>${atom.payload
        .split('\n')
        .map((line) => `\n> ${line}`)
        .join('')}\n\n`
    } else {
      result += atomVisibleText(`\uFFF9${span}\uFFFA`)
    }
    rest = inner.slice(end + 1)
  }
  return result + rest
}

/** Use live message content while retaining the bounded window's completeness checks. */
export function liveAssistantCopies(live: LiveTranscript): Map<string, string> {
  const copies = assistantCopies({ kind: 'legacy', session: live.session })
  const prompts = new Set(
    live.session.messages.flatMap((message) =>
      message.role === 'user' && message.turn_id ? [message.turn_id] : [],
    ),
  )
  const incompleteTurns = new Set<string>()
  const byId = new Map(live.session.messages.map((message) => [message.id, message]))
  for (const message of live.session.messages) {
    if (message.role !== 'assistant' || !message.turn_id) continue
    const field = message.display_content != null ? 'displayContent' : 'content'
    const text = message.display_content ?? message.content
    const descriptors = live.payloads.get(message.id) ?? []
    const payload = descriptors.find((item) => item.field === field)
    if (
      message.streaming ||
      descriptors.some((item) => item.field === 'atoms') ||
      (payload &&
        (payload.available === false || payload.truncated || payload.bytes > utf8Length(text)))
    )
      incompleteTurns.add(message.turn_id)
  }
  for (const [id] of copies) {
    const message = byId.get(id)
    const turnId = message?.turn_id
    if (
      !turnId ||
      incompleteTurns.has(turnId) ||
      live.window.hasMoreAfter ||
      (live.window.hasMoreBefore && !prompts.has(turnId))
    )
      copies.delete(id)
  }
  return copies
}

/** Copy the settled visible answer only when its boundaries and text are loaded. */
export function assistantCopies(data: SavedTranscript): Map<string, string> {
  const result = new Map<string, string>()
  if (data.kind === 'legacy') {
    const rowsByTurn = new Map<string, Array<Message | null>>()
    const blocksByAnchor = new Map<number, typeof data.session.transcript_blocks>()
    const transcript_blocks = data.session.transcript_blocks.filter(
      ({ content }) =>
        content.kind !== 'activities' ||
        !content.data.length ||
        !content.data.every(isContextCompaction),
    )
    for (const block of transcript_blocks) {
      if (!block.turn_id) continue
      const anchor = Math.min(block.after_message, data.session.messages.length)
      const blocks = blocksByAnchor.get(anchor) ?? []
      blocks.push(block)
      blocksByAnchor.set(anchor, blocks)
    }
    for (let index = 0; index <= data.session.messages.length; index++) {
      for (const block of blocksByAnchor.get(index) ?? []) {
        const rows = rowsByTurn.get(block.turn_id!) ?? []
        rows.push(null)
        rowsByTurn.set(block.turn_id!, rows)
      }
      const message = data.session.messages[index]
      if (message?.role === 'assistant' && message.turn_id) {
        const rows = rowsByTurn.get(message.turn_id) ?? []
        rows.push(message)
        rowsByTurn.set(message.turn_id, rows)
      }
    }
    for (const [index, footer] of assistantResponseFooters({
      ...data.session,
      transcript_blocks,
    })) {
      const message = data.session.messages[index]
      if (!message?.turn_id) continue
      const rows = rowsByTurn.get(message.turn_id) ?? []
      const answerStart = turnAnswerStart(rows, (row) => Boolean(row?.content.trim()))
      const parts = rows.slice(answerStart).filter((row): row is Message => !!row?.content.trim())
      const hasAtoms = parts.some((part) => part.atoms?.length)
      result.set(
        message.id,
        hasAtoms ? parts.map(messageCopyText).join('\n\n') : atomVisibleText(footer.content),
      )
    }
    return result
  }
  const { entries, turns, hasMoreBefore, hasMoreAfter } = data.window
  const groups = new Map<
    string,
    { entries: typeof entries; hasPrompt: boolean; lastIndex: number }
  >()
  entries.forEach((entry, index) => {
    if (!entry.turnId) return
    const group = groups.get(entry.turnId) ?? { entries: [], hasPrompt: false, lastIndex: index }
    group.lastIndex = index
    if (entry.data.kind === 'message' && entry.data.message.role === 'user') group.hasPrompt = true
    if (
      (entry.data.kind === 'activity' && !isContextCompaction(entry.data.activity)) ||
      (entry.data.kind === 'message' &&
        entry.data.message.role === 'assistant' &&
        !entry.data.message.hidden)
    )
      group.entries.push(entry)
    groups.set(entry.turnId, group)
  })
  const turnsById = new Map(turns.map((turn) => [turn.id, turn]))
  for (const [id, group] of groups) {
    const turn = turnsById.get(id)
    if (!turn || turn.status === 'running') continue
    const turnEntries = group.entries
    const answerStart = turnAnswerStart(
      turnEntries,
      (entry) => entry.data.kind === 'message' && Boolean(entry.data.message.content.trim()),
    )
    const answer = turnEntries.slice(answerStart)
    const parts = answer.flatMap((entry) => (entry.data.kind === 'message' ? [entry.data] : []))
    const last = parts.at(-1)?.message
    if (!last || parts.some(({ message }) => message.streaming)) continue
    if (hasMoreBefore && answerStart === 0 && !group.hasPrompt) continue
    if (hasMoreAfter && group.lastIndex === entries.length - 1) continue
    if (
      parts.some(({ message, payloads }) => {
        const field = message.display_content != null ? 'displayContent' : 'content'
        const text = message.display_content ?? message.content
        const payload = payloads.find((item) => item.field === field)
        return (
          payloads.some((item) => item.field === 'atoms') ||
          Boolean(
            payload &&
            (payload.available === false || payload.truncated || payload.bytes > utf8Length(text)),
          )
        )
      })
    )
      continue
    result.set(
      last.id,
      parts
        .filter(({ message }) => message.content.trim())
        .map(({ message }) => messageCopyText(message))
        .join('\n\n'),
    )
  }
  return result
}

// Match GPUI's fenced_code, including an unfinished final fence.
export function messageCode(content: string) {
  if (!content.includes('```')) return ''
  const segments = content.split('```')
  const blocks: string[] = []
  for (let i = 1; i < segments.length; i += 2) {
    const fenced = segments[i]!
    const code = fenced.slice(fenced.indexOf('\n') + 1).trimEnd()
    if (code) blocks.push(code)
  }
  return blocks.join('\n\n')
}

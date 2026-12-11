import {
  assistantResponseFooters,
  atomVisibleText,
  turnAnswerStart,
  type Message,
} from '@waku/client'
import type { SavedTranscript } from './transcript-data'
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
  let rest = message.display_content ?? message.content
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
    const atom = message.atoms?.[index++]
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

/** Copy the settled visible answer only when its boundaries and text are loaded. */
export function assistantCopies(data: SavedTranscript): Map<string, string> {
  const result = new Map<string, string>()
  if (data.kind === 'legacy') {
    const structuredTurns = new Set(
      data.session.messages.flatMap((message) =>
        message.turn_id && message.atoms?.length ? [message.turn_id] : [],
      ),
    )
    for (const [index, footer] of assistantResponseFooters(data.session)) {
      const message = data.session.messages[index]
      if (message?.turn_id && !structuredTurns.has(message.turn_id)) {
        result.set(message.id, atomVisibleText(footer.content))
      }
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
      entry.data.kind === 'activity' ||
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
    if (!last || last.streaming || !parts.length) continue
    if (hasMoreBefore && answerStart === 0 && !group.hasPrompt) continue
    if (hasMoreAfter && group.lastIndex === entries.length - 1) continue
    if (
      parts.some(
        ({ message, payloads }) =>
          message.atoms?.length ||
          (payloads.find((item) => item.field === 'content')?.bytes ?? 0) >
            utf8Length(message.content),
      )
    )
      continue
    result.set(
      last.id,
      atomVisibleText(
        parts
          .map(({ message }) => message.content)
          .filter((text) => text.trim())
          .join('\n\n'),
      ),
    )
  }
  return result
}

import type { Message } from '@waku/client'

const open = '<boss-session-rotation>'
const close = '</boss-session-rotation>'

// Work only on the presentation copy. Payload paging, search offsets, and
// rewind identity all refer to the original bytes stored by the daemon.
export function displayMessage(message: Message, partial = false) {
  const source = message.display_content ?? message.content
  if (message.role !== 'user' || !source.includes(open))
    return { text: source, atoms: message.atoms }
  const atoms: NonNullable<Message['atoms']> = []
  let index = 0
  let text = ''
  function append(part: string, visible: boolean) {
    if (visible) text += part
    if (!message.atoms?.length) return
    for (const _ of part.matchAll(/\uFFF9[^\uFFFA]*\uFFFA/g)) {
      const atom = message.atoms[index++]
      if (visible && atom) atoms.push(atom)
    }
  }
  let cursor = 0
  while (cursor < source.length) {
    const start = source.indexOf(open, cursor)
    if (start < 0) {
      append(source.slice(cursor), true)
      break
    }
    append(source.slice(cursor, start), true)
    const end = source.indexOf(close, start + open.length)
    if (end < 0) {
      // A partial payload may stop inside injected text. A complete message
      // with an unmatched opening tag preserves it literally, as in GPUI.
      if (!partial) append(source.slice(start), true)
      break
    }
    cursor = end + close.length
    append(source.slice(start, cursor), false)
  }
  return { text, atoms }
}

import type { InlinePaste } from './composer-inline-pastes'

type ListAction = 'newline' | 'indent' | 'outdent' | 'backspace'
type Key = Pick<KeyboardEvent, 'key' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey'>

// Called after IME, picker completion, newline, suggestion and Continue handling.
export function composerSubmitAction(
  key: Pick<Key, 'metaKey' | 'ctrlKey'>,
  enterSteers: boolean,
  draft?: { text?: string; attachments?: readonly unknown[]; annotations?: readonly unknown[] },
) {
  if (Boolean(key.metaKey || key.ctrlKey) === enterSteers) return 'send'
  return draft?.text?.trim() || draft?.attachments?.length || draft?.annotations?.length
    ? 'steer'
    : 'oldest'
}

export function composerListKey(event: Key, mac: boolean): ListAction | null {
  if (event.metaKey) return null
  if (event.key === 'Enter' && (event.shiftKey || event.altKey || (mac && event.ctrlKey)))
    return 'newline'
  if (event.altKey || event.ctrlKey) return null
  if (event.key === 'Tab') return event.shiftKey ? 'outdent' : 'indent'
  if (event.key === 'Backspace' && !event.shiftKey) return 'backspace'
  return null
}

// Same marker grammar as waku-ui's highlight::list_item. Offsets here are
// UTF-16 positions in the textarea, including the caret after a split.
function listItem(line: string) {
  const match = /^( *)([-*+]|(\d{1,9})[.)])(?=[ \t]|$) *(\[[ xX]\](?=[ \t]|$) *)?/.exec(line)
  if (!match) return null
  return {
    indent: match[1].length,
    marker: match[2].slice(-1),
    markerEnd: match[1].length + match[2].length,
    number: match[3] === undefined ? null : Number(match[3]),
    checkbox: !!match[4],
    body: match[0].length,
  }
}

function lineStart(value: string, cursor: number) {
  return cursor === 0 ? 0 : value.lastIndexOf('\n', cursor - 1) + 1
}

function lineEnd(value: string, start: number) {
  const end = value.indexOf('\n', start)
  return end < 0 ? value.length : end
}

function previousBullet(value: string, start: number) {
  while (start > 0) {
    const end = start - 1
    start = lineStart(value, end)
    const line = value.slice(start, end)
    const item = listItem(line)
    if (item) return item.number === null
    if (!line.startsWith(' ') || !line.trim()) break
  }
  return false
}

// Only rewrite siblings. Keep deeper items verbatim and stop at a paragraph,
// a shallower list or a bullet at the same depth.
function renumber(value: string, end: number, indent: number, expected: number) {
  const lines: string[] = []
  while (end < value.length) {
    const next = lineEnd(value, end + 1)
    const line = value.slice(end + 1, next)
    const item = listItem(line)
    if (!item || item.indent < indent) break
    if (item.indent > indent) lines.push(line)
    else {
      if (item.number === null) break
      lines.push(line.slice(0, indent) + expected++ + line.slice(item.markerEnd - 1))
    }
    end = next
  }
  return lines.length ? '\n' + lines.join('\n') + value.slice(end) : value.slice(end)
}

export function composerListEdit(value: string, cursor: number, action: ListAction) {
  const start = lineStart(value, cursor)
  const end = lineEnd(value, cursor)
  const line = value.slice(start, end)
  const item = listItem(line)
  if (!item) return null
  const { indent, number } = item
  if (action === 'indent' || action === 'outdent') {
    if (number !== null) return null
    // Consume Tab on the first bullet without inserting a literal tab.
    if (!previousBullet(value, start)) return { value, cursor }
    const remove = action === 'outdent' ? Math.min(indent, 2) : 0
    const insert = action === 'indent' ? '  ' : ''
    return {
      value: value.slice(0, start) + insert + value.slice(start + remove),
      cursor: Math.max(start, cursor + insert.length - remove),
    }
  }

  if (!line.slice(item.body).trim()) {
    if (action === 'newline')
      return { value: value.slice(0, start) + value.slice(end), cursor: start }
    const before = Math.max(0, start - 1)
    const tail = number === null ? value.slice(end) : renumber(value, end, indent, number)
    return { value: value.slice(0, before) + (start ? tail : tail.slice(1)), cursor: before }
  }

  if (action !== 'newline' || cursor - start < item.body) return null
  const marker = (number === null ? '' : String(number + 1)) + item.marker + ' '
  const insert = '\n' + line.slice(0, indent) + marker + (item.checkbox ? '[ ] ' : '')
  const tail = number === null ? value.slice(end) : renumber(value, end, indent, number + 2)
  return {
    value: value.slice(0, cursor) + insert + value.slice(cursor, end) + tail,
    cursor: cursor + insert.length,
  }
}

// Use the same one-character attachment representation as TextKit. Otherwise
// list continuation and sibling renumbering can edit lines inside a paste.
export function listProjection(text: string, caret: number, pastes: readonly InlinePaste[]) {
  let value = ''
  let cursor = caret
  let offset = 0
  for (const paste of pastes) {
    if (paste.start < caret && caret < paste.end) return null
    if (paste.end <= caret) cursor -= paste.end - paste.start - 1
    const before = text.slice(offset, paste.start)
    if (before.includes('\uFFFC')) return null
    value += before + '\uFFFC'
    offset = paste.end
  }
  const tail = text.slice(offset)
  if (tail.includes('\uFFFC')) return null
  return { value: value + tail, cursor }
}

export function draftListEdit(
  text: string,
  caret: number,
  action: ListAction,
  pastes?: readonly InlinePaste[],
): { value: string; cursor: number; pastes?: InlinePaste[] } | null {
  if (!pastes?.length) return composerListEdit(text, caret, action)
  const projected = listProjection(text, caret, pastes)
  if (!projected) return null
  const edit = composerListEdit(projected.value, projected.cursor, action)
  if (!edit) return null
  // A single prefix/suffix diff would discard intervening paste identities.
  const parts = edit.value.split('\uFFFC')
  if (parts.length !== pastes.length + 1) return null
  let value = parts[0]
  let cursor = edit.cursor
  const moved = pastes.map((paste, index) => {
    const start = value.length
    value += text.slice(paste.start, paste.end)
    const end = value.length
    if (start < cursor) cursor += end - start - 1
    value += parts[index + 1]
    return { ...paste, start, end }
  })
  return { value, cursor, pastes: moved }
}

// Editor-only UTF-16 offsets in the expanded textarea value. Like the native
// selection, these never cross the daemon boundary.
export type InlinePaste = { start: number; end: number; revision: string; category?: string }

export function pasteLabel(text: string, category = 'Pasted text') {
  const lines = text.split('\n').length - Number(text.endsWith('\n'))
  return lines > 1 ? `${category} (${lines} lines)` : category
}

export function splicePastes(
  pastes: readonly InlinePaste[],
  start: number,
  end: number,
  cursor: number,
  inserted: boolean | readonly InlinePaste[] = false,
): InlinePaste[] {
  const delta = cursor - end
  const result: InlinePaste[] = []
  for (const paste of pastes) {
    if (paste.end <= start) result.push(paste)
  }
  if (inserted === true && cursor > start)
    result.push({ start, end: cursor, revision: crypto.randomUUID() })
  if (typeof inserted !== 'boolean') {
    for (const paste of inserted)
      result.push({ ...paste, start: start + paste.start, end: start + paste.end })
  }
  // An edit inside a paste leaves its text intact but retires its identity.
  for (const paste of pastes) {
    if (paste.start >= end)
      result.push({ ...paste, start: paste.start + delta, end: paste.end + delta })
  }
  return result
}

// Native input reports the full value. Match the unchanged suffix after the new
// caret to disambiguate typing repeated characters on either side of a paste.
export function editedPastes(
  pastes: readonly InlinePaste[] | undefined,
  previous: string,
  next: string,
  caret = next.length,
) {
  if (!pastes?.length || !next) return []
  if (previous === next) return pastes
  let start = 0
  let end = previous.length
  let cursor = next.length
  while (end > 0 && cursor > caret && previous[end - 1] === next[cursor - 1]) {
    end--
    cursor--
  }
  while (start < end && start < cursor && previous[start] === next[start]) start++
  while (end > start && cursor > start && previous[end - 1] === next[cursor - 1]) {
    end--
    cursor--
  }
  return splicePastes(pastes, start, end, cursor)
}

// The card can outlive a move of the chip. Resolve its current span by
// revision and refuse to replace a different snapshot at the old offset.
export function replaceInlinePaste(
  value: string,
  pastes: readonly InlinePaste[],
  source: { revision: string; text: string },
  replacement: string,
) {
  const chip = pastes.find((item) => item.revision === source.revision)
  if (!chip || value.slice(chip.start, chip.end) !== source.text) return
  const text = replacement.trim() ? replacement : ''
  if (text === source.text) return
  const cursor = chip.start + text.length
  return {
    value: value.slice(0, chip.start) + text + value.slice(chip.end),
    cursor,
    pastes: splicePastes(pastes, chip.start, chip.end, cursor, !!text),
  }
}

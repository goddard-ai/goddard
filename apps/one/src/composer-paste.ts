import { markedPaste } from './composer-paste-submit'

const inlinePasteBytes = 4 * 1024
const inlinePasteNewlines = 20
export const attachmentPasteBytes = 64 * 1024

type ComposerPaste =
  | { kind: 'plain' | 'collapsed'; text: string }
  | { kind: 'attachment'; text: string; bytes: Uint8Array }

/** Match the desktop editor's thresholds after normalizing clipboard line endings. */
export function classifyComposerPaste(raw: string): ComposerPaste {
  const text = raw.replace(/\r\n?/g, '\n')
  return classifyNormalizedPaste(text)
}

function classifyNormalizedPaste(text: string): ComposerPaste {
  const bytes = new TextEncoder().encode(text)
  if (bytes.length > attachmentPasteBytes) return { kind: 'attachment', text, bytes }
  if (bytes.length > inlinePasteBytes) return { kind: 'collapsed', text }
  let newlines = 0
  for (const character of text) {
    if (character === '\n' && ++newlines === inlinePasteNewlines)
      return { kind: 'collapsed', text }
  }
  return { kind: 'plain', text }
}

// Match TextInput::quote_continued. Only ASCII spaces separate markers.
// Empty lines keep the quote depth without trailing spaces.
function continueQuote(value: string, caret: number, text: string) {
  if (!text.includes('\n')) return text
  const line = caret ? value.lastIndexOf('\n', caret - 1) + 1 : 0
  const prefix = /^(?: *>)+ */.exec(value.slice(line))?.[0]
  if (!prefix) return text
  const bare = prefix.trimEnd()
  if (caret - line < bare.length) return text
  return text.replace(/\n([^\n]*)/g, (_, body) => '\n' + (body ? prefix : bare) + body)
}

type PasteField = {
  value: string
  selectionStart: number | null
  selectionEnd: number | null
  selectionDirection?: string | null
}

export function composerPasteEdit(raw: string, submitWords: string | null, field: PasteField) {
  const marked = submitWords === null ? null : markedPaste(raw, submitWords)
  const { value } = field
  const start = field.selectionStart ?? value.length
  const end = field.selectionEnd ?? start
  const caret = field.selectionDirection === 'backward' ? start : end
  const text = continueQuote(value, caret, (marked ?? raw).replace(/\r\n?/g, '\n'))
  // The marked paste is inserted before submit even when an ordinary paste
  // would be staged as paste.txt. A marker alone leaves the selection intact.
  if (marked === '') return { kind: 'submit' as const }
  let fold = false
  if (marked === null) {
    const paste = classifyNormalizedPaste(text)
    if (paste.kind === 'attachment') return paste
    fold = paste.kind === 'collapsed' && !!text.trim()
    if (!fold && text === raw) return { kind: 'native' as const }
  }
  return {
    kind: 'insert' as const,
    value: value.slice(0, start) + text + value.slice(end),
    cursor: start + text.length,
    submit: marked !== null,
    ...(fold && { fold }),
  }
}

const inlinePasteBytes = 4 * 1024
const inlinePasteNewlines = 20
const attachmentPasteBytes = 64 * 1024

type ComposerPaste =
  | { kind: 'plain' | 'collapsed'; text: string }
  | { kind: 'attachment'; text: string; bytes: Uint8Array }

/** Match the desktop editor's thresholds after normalizing clipboard line endings. */
export function classifyComposerPaste(raw: string): ComposerPaste {
  const text = raw.replace(/\r\n?/g, '\n')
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

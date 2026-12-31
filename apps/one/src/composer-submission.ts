import type { ComposerDraftAnnotation, Message } from '@waku/client'
import { prepareAnnotationSubmission, type AnnotationSubmission } from './annotation-submission'
import type { InlinePaste } from './composer-inline-pastes'
import { canOpenAllPastes } from './sent-paste'

type Submission = { text: string; annotations?: AnnotationSubmission }

// Match GPUI's atom_display_content and splice_inline_atoms. The draft stays
// expanded so a failed send can restore the original selection and whitespace.
export function prepareComposerSubmission(
  text: string,
  quotes: readonly ComposerDraftAnnotation[] = [],
  pastes: readonly InlinePaste[] = [],
): Submission {
  const annotations = quotes.length ? prepareAnnotationSubmission(quotes, text) : undefined
  const plain = { text, annotations }
  if (!pastes.length) return plain
  const base = annotations ?? prepareAnnotationSubmission([], text)
  const prefix = base.bubble.slice(0, base.bubble.length - text.length)
  const atoms: NonNullable<Message['atoms']> = []
  let cursor = 0
  let body = ''
  let display = ''
  for (const { start, end, category = 'Pasted text' } of pastes) {
    if (start < cursor || end <= start || end > text.length) return plain
    const before = text.slice(cursor, start)
    const raw = text.slice(start, end)
    const payload = raw.trim()
    if (!payload) return plain
    const lines = raw.split('\n').length - Number(raw.endsWith('\n'))
    const label = lines > 1 ? `${category} (${lines} lines)` : category
    atoms.push({ label, payload })
    body += before + payload
    display += before + '\uFFF9' + label + '\uFFFA'
    cursor = end
  }
  const tail = text.slice(cursor)
  const bubble = prefix + (display + tail).trim()
  // A literal marker or a span in code could hide text or open the wrong
  // payload. Only fold when every generated label will be actionable.
  if (
    /[\uFFF9\uFFFA]/.test(base.bubble) ||
    bubble.includes('<boss-session-rotation>') ||
    !canOpenAllPastes(bubble, atoms)
  )
    return plain
  return { text: (body + tail).trim(), annotations: { ...base, bubble, atoms } }
}

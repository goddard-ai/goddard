import type { ComposerDraftAnnotation, ComposerDraftAnnotationSpan, Message } from '@waku/client'

const instruction =
  'When responding, refer to the annotations above by their label (e.g. "Annotation 1") when appropriate.\n\n'
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i

export type AnnotationSubmission = {
  providerPrefix: string
  bubble: string
  atoms?: Message['atoms']
  human: string
  providerBody?: string
  requestAgentRename?: true
  draft: { text: string; annotations: ComposerDraftAnnotation[] }
}

function spanText(span: ComposerDraftAnnotationSpan): string {
  const bytes = new TextEncoder().encode(span.text)
  if (new TextDecoder('utf-8', { fatal: true }).decode(bytes) !== span.text)
    throw new Error('An annotation has invalid text. Review the draft before sending.')
  const { start, end } = span
  if (
    !Number.isSafeInteger(start) ||
    !Number.isSafeInteger(end) ||
    start < 0 ||
    end < start ||
    end > bytes.length ||
    (start < bytes.length && (bytes[start]! & 0xc0) === 0x80) ||
    (end < bytes.length && (bytes[end]! & 0xc0) === 0x80)
  )
    throw new Error('An annotation has an invalid text range. Review the draft before sending.')
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(bytes.subarray(start, end))
  } catch {
    throw new Error('An annotation has invalid text. Review the draft before sending.')
  }
}

export function annotationQuote(annotation: ComposerDraftAnnotation): string {
  if (
    !Array.isArray(annotation.spans) ||
    !annotation.spans.length ||
    ('memory' in annotation && annotation.memory != null)
  )
    throw new Error('This annotation cannot be sent here yet. Review the draft before sending.')
  return annotation.spans
    .map((span, index) => `${index ? (span.block_break ? '\n\n' : '\n') : ''}${spanText(span)}`)
    .join('')
}

function passage(annotation: ComposerDraftAnnotation): string {
  const quote = annotationQuote(annotation)
  const file = annotation.file
  if (!file) return quote
  if (
    !file.path ||
    !Number.isSafeInteger(file.start_line) ||
    !Number.isSafeInteger(file.end_line) ||
    file.start_line < 1 ||
    file.end_line < file.start_line
  )
    throw new Error('An annotation has an invalid file location. Review the draft before sending.')
  const marker =
    file.start_line === file.end_line
      ? `[Selected line ${file.start_line}]`
      : `[Selected lines ${file.start_line}-${file.end_line}]`
  return `@${file.path}\n${marker}\n\`\`\`\n${quote.trimEnd()}\n\`\`\``
}

function quoteLines(text: string): string {
  if (!text) return ''
  const lines = text.split('\n')
  if (lines.at(-1) === '') lines.pop()
  return lines
    .map(
      (line, index) =>
        `> ${(index < lines.length - 1 || text.endsWith('\n')) && line.endsWith('\r') ? line.slice(0, -1) : line}\n`,
    )
    .join('')
}

function provenance(annotation: ComposerDraftAnnotation): string {
  const history = annotation.history
  if (!history) return ''
  if (
    !uuid.test(history.session_id) ||
    !uuid.test(annotation.message_id) ||
    (history.turn != null && (!Number.isSafeInteger(history.turn) || history.turn < 0))
  )
    throw new Error(
      'An annotation has invalid history provenance. Review the draft before sending.',
    )
  const command = `goddard-agent read ${history.session_id}${history.turn != null ? ` --turn ${history.turn}` : ''}`
  return `Source: an earlier Boss chat — session ${history.session_id}, message ${annotation.message_id}. To pull the original turn, run \`${command}\`.\n`
}

/** Construct the desktop's provider and display representations without mutating a draft. */
export function prepareAnnotationSubmission(
  annotations: readonly ComposerDraftAnnotation[],
  typed: string,
): AnnotationSubmission {
  const ordered = [...annotations]
  if (ordered.some((item) => !Number.isSafeInteger(item.id) || item.id < 0))
    throw new Error('An annotation has an invalid identity. Review the draft before sending.')
  ordered.sort((a, b) => a.id - b.id)
  let providerPrefix = ''
  let bubble = ''
  const comments: string[] = []
  const fallbacks: string[] = []
  ordered.forEach((annotation, index) => {
    const quoted = quoteLines(passage(annotation))
    const comment = (annotation.comment ?? '').trim()
    providerPrefix += `Annotation ${index + 1}:\n${quoted}\nComment: ${comment}\n${provenance(annotation)}\n`
    bubble += `${quoted}${comment ? `\n${comment}\n` : ''}\n`
    if (comment) comments.push(comment)
    fallbacks.push(annotation.file ? `@${annotation.file.path}` : annotationQuote(annotation))
  })
  if (ordered.length) providerPrefix += instruction
  return {
    providerPrefix,
    bubble: bubble + typed,
    human: typed.trim() || (comments.length ? comments : fallbacks).join('\n'),
    draft: { text: typed, annotations: JSON.parse(JSON.stringify(ordered)) },
  }
}

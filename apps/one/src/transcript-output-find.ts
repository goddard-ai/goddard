import { foldTranscriptAscii, type FindMatch } from './live-transcript-find'

export type OutputFind = {
  entryId: string
  query: string
  offsets: number[]
  active: number
}

export function outputFind(query: string, matches: FindMatch[], index: number): OutputFind | null {
  const selected = matches[index]
  if (!query || selected?.field !== 'output' || selected.offset == null) return null
  const entryId = selected.entryId
  // Keep the active hit in a bounded neighborhood of highlighted spans.
  const start = Math.max(0, Math.min(index - 250, matches.length - 500))
  const offsets = matches.slice(start, start + 500).flatMap((match) =>
    match.entryId === entryId && match.field === 'output' && match.offset != null
      ? [match.offset]
      : [],
  )
  return { entryId, query, offsets, active: selected.offset }
}

// The daemon counts UTF-8 bytes in raw output. The disclosure trims that text
// and may append a truncation notice. Never include the notice in a match.
export function outputFindRanges(raw: string, find: OutputFind) {
  const ranges: Array<{ start: number; end: number; active: boolean }> = []
  const leading = raw.length - raw.trimStart().length
  const visibleEnd = raw.trimEnd().length
  const needle = foldTranscriptAscii(find.query)
  let bytes = 0
  let index = 0
  let previousEnd = leading
  for (const offset of find.offsets) {
    while (bytes < offset && index < visibleEnd) {
      const point = raw.codePointAt(index)!
      bytes += point <= 0x7f ? 1 : point <= 0x7ff ? 2 : point <= 0xffff ? 3 : 4
      index += point > 0xffff ? 2 : 1
    }
    const end = index + needle.length
    if (bytes !== offset || index < previousEnd || end > visibleEnd) continue
    if (foldTranscriptAscii(raw.slice(index, end)) !== needle) continue
    ranges.push({ start: index - leading, end: end - leading, active: offset === find.active })
    previousEnd = end
  }
  return ranges
}

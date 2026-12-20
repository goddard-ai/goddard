import type { FileEntry } from '@waku/client'
import { fuzzyScore } from '@waku/client/fuzzy-search'

/** The desktop starts @ completion only at the beginning of a whitespace-delimited token. */
export function fileMentionTrigger(text: string, cursor: number) {
  const end = Math.max(0, Math.min(cursor, text.length))
  const before = text.slice(0, end)
  const lineStart = before.lastIndexOf('\n') + 1
  if (text[lineStart] === '/') return null
  const whitespace = /\s(?=\S*$)/u.exec(before)
  const start = whitespace ? whitespace.index + whitespace[0].length : 0
  if (text[start] !== '@' || end <= start) return null
  return { start, end, query: text.slice(start + 1, end) }
}

export function insertFileMention(
  text: string,
  trigger: NonNullable<ReturnType<typeof fileMentionTrigger>>,
  path: string,
) {
  const prefix = text.slice(0, trigger.start) + '@' + path + ' '
  return { text: prefix + text.slice(trigger.end), cursor: prefix.length }
}

/** Yield between batches so a large file index does not stall the composer. */
export async function rankFileMentions(
  entries: readonly FileEntry[],
  query: string,
  current: () => boolean,
) {
  let best: { entry: FileEntry; score: number; index: number }[] = []
  for (let start = 0; start < entries.length; start += 512) {
    if (!current()) return null
    for (let index = start; index < Math.min(start + 512, entries.length); index++) {
      const entry = entries[index]!
      const score = fuzzyScore(query, entry.path)
      if (score !== null) best.push({ entry, score, index })
    }
    best.sort((a, b) => b.score - a.score || a.index - b.index)
    best = best.slice(0, 64)
    await new Promise<void>((resolve) => setTimeout(resolve, 0))
  }
  return current() ? best.map((item) => item.entry) : null
}

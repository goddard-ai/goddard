import { atomVisibleText, type Message, type TranscriptWindow } from '@waku/client'
import type { PresentedRow } from './transcript-tail'

export const tickHeight = 12
export const railMinWidth = 720 + 2 * (16 + 44 + 16)
export type RailTurn = { id: string; row?: number; prompt: string; response?: string }

export function railLayout(width: number, height: number, count: number, scrollable: boolean) {
  // GPUI centers a 720px column, reserving 16 + 44 + 16 on its left.
  if (!scrollable || count < 2 || width < railMinWidth || height <= 0) return null
  const size = Math.min(count * tickHeight, height * 0.8)
  return { height: size, top: (height - size) / 2, max: count * tickHeight - size }
}

export function tickWidth(index: number, emphasized: number | undefined) {
  const distance = emphasized === undefined ? Infinity : Math.abs(index - emphasized)
  return 32 * (distance === 0 ? 1 : distance === 1 ? 0.68 : distance === 2 ? 0.44 : 0.25)
}

export function revealTick(index: number, offset: number, height: number) {
  const y = index * tickHeight
  return Math.max(0, Math.min(y, Math.max(offset, y + tickHeight - height)))
}

export function previewTop(index: number, top: number, offset: number, viewport: number) {
  const y = top + (index + 0.5) * tickHeight - offset - 63
  return Math.max(12, Math.min(y, viewport - 138))
}

const segmenter =
  typeof Intl !== 'undefined' && typeof Intl.Segmenter === 'function'
    ? new Intl.Segmenter(undefined, { granularity: 'grapheme' })
    : undefined
export function snippet(text: string, limit: number) {
  const normalized = text.trim().replace(/\s+/gu, ' ')
  if (normalized.length <= limit) return normalized
  let count = 0
  let result = ''
  for (const part of segmenter?.segment(normalized) ?? normalized) {
    if (count++ === limit) return result + '…'
    result += typeof part === 'string' ? part : part.segment
  }
  return result
}

const previewCache = new WeakMap<RailTurn, string>()
export function promptPreview(turn: RailTurn) {
  const saved = previewCache.get(turn)
  if (saved !== undefined) return saved
  const text = snippet(atomVisibleText(turn.prompt), 100)
  previewCache.set(turn, text)
  return text
}

export function railTurns(
  rows: readonly PresentedRow[],
  messages: readonly Message[] | undefined,
  page: TranscriptWindow | undefined,
  running: ReadonlySet<string>,
) {
  const turns: RailTurn[] = []
  const loaded: { row: number; index: number }[] = []
  if (page && (page.hasMoreBefore || page.hasMoreAfter) && !page.navigation)
    return { turns, loaded }
  const positions = new Map<string, number>()
  rows.forEach((row, index) => {
    if (row.kind === 'message' && row.message.role === 'user') positions.set(row.message.id, index)
  })
  const base = page?.messageBase ?? 0
  const navigation = page?.navigation ?? []
  for (const item of navigation) {
    if (item.messageIndex >= base) break
    turns.push({ id: item.messageId, prompt: item.prompt })
  }
  // At a page starting inside a reply, its off-page prompt remains active
  // until the first loaded prompt reaches the top.
  if (turns.length) loaded.push({ row: 0, index: turns.length - 1 })
  let current: RailTurn | undefined
  let messageCount = 0
  function visit(message: Message) {
    messageCount++
    if (message.role === 'user') {
      // A hidden continue ends the preceding reply without adding a tick.
      current = undefined
      const row = positions.get(message.id)
      if (message.hidden || row === undefined) return
      const text = message.display_content ?? message.content
      const prompt = text.trim()
        ? text
        : (message.attachments?.map((item) => item.name).join(', ') ?? '')
      const turn = { id: message.id, row, prompt }
      loaded.push({ row, index: turns.length })
      turns.push(turn)
      if (!message.turn_id || !running.has(message.turn_id)) current = turn
    } else if (
      current &&
      message.role === 'assistant' &&
      !message.hidden &&
      message.content.trim()
    ) {
      current.response = message.content
    }
  }
  if (messages) messages.forEach(visit)
  else
    for (const entry of page?.entries ?? [])
      if (entry.data.kind === 'message') visit(entry.data.message)
  if (page?.hasMoreAfter) {
    for (const item of navigation)
      if (item.messageIndex >= base + messageCount)
        turns.push({ id: item.messageId, prompt: item.prompt })
  }
  return { turns, loaded }
}

export function tickDestination(key: string, index: number, count: number) {
  if (key === 'Home') return 0
  if (key === 'End') return count - 1
  if (key === 'ArrowUp') return Math.max(0, index - 1)
  if (key === 'ArrowDown') return Math.min(count - 1, index + 1)
  return null
}

export function activeTick(model: ReturnType<typeof railTurns>, first: number, tail: boolean) {
  if (tail) return model.turns.length - 1
  let low = 0,
    high = model.loaded.length
  while (low < high) {
    const mid = Math.floor((low + high) / 2)
    if (model.loaded[mid]!.row <= first) low = mid + 1
    else high = mid
  }
  return model.loaded[Math.max(0, low - 1)]?.index
}

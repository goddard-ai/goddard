import { utf8Length } from './utf8'

const maximum = 18 * 1024
const target = 6 * 1024

// GPUI budgets the live preview in UTF-8 bytes. Keep a UTF-16 index for slicing,
// and only examine the bounded suffix of the stream on each update.
export function reasoningStart(content: string, cached: number): number {
  if (cached > content.length || isLowSurrogate(content.charCodeAt(cached))) cached = 0
  const length = content.length - cached
  if (length <= maximum / 3 || (length <= maximum && utf8Length(content.slice(cached)) <= maximum))
    return cached
  let start = content.length
  let remaining = target
  while (start > 0 && remaining > 0) {
    const last = content.charCodeAt(start - 1)
    const pair =
      isLowSurrogate(last) &&
      start > 1 &&
      content.charCodeAt(start - 2) >= 0xd800 &&
      content.charCodeAt(start - 2) <= 0xdbff
    remaining -= pair ? 4 : last <= 0x7f ? 1 : last <= 0x7ff ? 2 : 3
    if (remaining < 0) break
    start -= pair ? 2 : 1
  }
  const boundary = content.indexOf('\n\n', start)
  return boundary < 0 ? start : boundary + 2
}

function isLowSurrogate(unit: number) {
  return unit >= 0xdc00 && unit <= 0xdfff
}

export type ActivityScroll = { top: number; max: number; following: boolean }

// A layout change can move the offset without the user leaving the tail.
export function activityScroll(
  previous: ActivityScroll | undefined,
  top: number,
  max: number,
): ActivityScroll {
  const atBottom = max - top <= 0.5
  const moved =
    previous && Math.abs(top - previous.top) > 0.5 && Math.abs(max - previous.max) <= 0.5
  return { top, max, following: atBottom || (!moved && (previous?.following ?? true)) }
}

export function activityEdges({ top, max }: ActivityScroll) {
  if (max <= 0.5) return 'none'
  const above = top > 0.5
  const below = max - top > 0.5
  return above ? (below ? 'both' : 'top') : below ? 'bottom' : 'none'
}

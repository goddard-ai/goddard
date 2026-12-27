import { expect, test } from 'bun:test'
import { activityEdges, activityScroll, reasoningStart } from './activity-viewport'
import { utf8Length } from './utf8'

test('live reasoning slides from 18 KiB to 6 KiB and holds its anchor across deltas', () => {
  const full = 'a'.repeat(18 * 1024)
  expect(reasoningStart(full, 0)).toBe(0)
  const start = reasoningStart(full + 'b', 0)
  expect(start).toBe(12 * 1024 + 1)
  expect(reasoningStart(full + 'bc', start)).toBe(start)
  expect(reasoningStart(full + '\n\nlast', 0)).toBe(full.length + 2)
  expect(reasoningStart('restarted', start)).toBe(0)
})

test('UTF-8 limits preserve scalar boundaries and discard stale surrogate offsets', () => {
  for (const char of ['界', '🚀', 'é']) {
    const source = char.repeat(10000) + '!'
    const tail = source.slice(reasoningStart(source, 0))
    expect(utf8Length(tail)).toBeLessThanOrEqual(6144)
    expect(utf8Length(tail)).toBeGreaterThan(6140)
    expect(tail.startsWith(char)).toBe(true)
  }
  expect(reasoningStart('🚀text', 1)).toBe(0)
})

test('live output follows growth, pauses on scroll back, and resumes at the bottom', () => {
  let scroll = activityScroll(undefined, 0, 80)
  expect(scroll.following).toBe(true)
  scroll = activityScroll(scroll, 80, 80)
  scroll = activityScroll(scroll, 80, 100)
  expect(scroll.following).toBe(true)
  scroll = activityScroll(scroll, 55, 100)
  expect(scroll.following).toBe(false)
  scroll = activityScroll(scroll, 55, 140)
  expect(scroll.following).toBe(false)
  expect(activityScroll(scroll, 139.5, 140).following).toBe(true)
})

test('edge fades show only hidden content beyond the half-pixel tolerance', () => {
  const edges = (top: number, max: number) => activityEdges(activityScroll(undefined, top, max))
  expect(edges(0, 0)).toBe('none')
  expect(edges(-4, 0)).toBe('none')
  expect(edges(0.5, 20)).toBe('bottom')
  expect(edges(1, 20)).toBe('both')
  expect(edges(19.5, 20)).toBe('top')
})

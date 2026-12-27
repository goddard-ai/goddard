import { expect, test } from 'bun:test'
import { proxy } from 'onyxia/valtio'
import { markerBelowFold, markerSlot, markerViewport } from './marker-viewport'

function view() {
  return {
    top: 500,
    height: 400,
    range: { first: 2, end: 9 },
    first: 4,
    frame: { y: 600, height: 1000 },
  }
}
test('the inline marker bottom decides visibility independently of trailing changes', () => {
  const viewport = view()
  expect(markerBelowFold(5, viewport, 283)).toBe(true)
  expect(markerBelowFold(5, viewport, 282)).toBe(false)
  expect(markerBelowFold(5, viewport, 0)).toBe(false)
  expect(markerBelowFold(5, viewport)).toBeUndefined()
  expect(markerBelowFold(5, { ...viewport, content: 900 })).toBe(false)
  expect(markerBelowFold(4, { ...viewport, first: 5 })).toBe(false)
  expect(markerBelowFold(10, { ...viewport, frame: undefined })).toBe(true)
  expect(markerBelowFold(5, { ...viewport, height: 0 })).toBeUndefined()
})

test('the last known answer survives a missing frame but never moves to a different turn', () => {
  const tracker = markerViewport()
  const slot = proxy(markerSlot())
  const viewport: Parameters<typeof markerBelowFold>[1] = view()
  const jumps: unknown[] = []
  const unbind = tracker.bind(
    'turn',
    slot,
    5,
    () => viewport,
    (...args) => jumps.push(args),
  )
  expect(slot.visible).toBe(false)
  tracker.measure('turn', 5, 300)
  expect(slot.visible).toBe(true)
  slot.reveal?.()
  expect(jumps).toEqual([[5, 551]])
  viewport.frame = undefined
  tracker.update()
  expect(slot.visible).toBe(true)
  const old = slot.reveal
  unbind()
  expect(slot.visible).toBe(false)
  const next = markerSlot()
  tracker.bind(
    'next',
    next,
    5,
    () => viewport,
    () => {},
  )
  viewport.frame = view().frame
  tracker.update()
  old?.()
  expect(next.visible).toBe(false)
  expect(jumps).toHaveLength(1)
})

test('a virtualized footer is revealed by index and corrected after measurement unless the reader scrolls', () => {
  for (const cancel of [false, true]) {
    const tracker = markerViewport()
    const slot = markerSlot()
    const viewport = view()
    const jumps: unknown[] = []
    const unbind = tracker.bind(
      'turn',
      slot,
      25,
      () => viewport,
      (...args) => jumps.push(args),
    )
    expect(slot.visible).toBe(true)
    slot.reveal?.()
    expect(jumps).toEqual([[25]])
    if (cancel) tracker.cancelReveal()
    viewport.range = { first: 23, end: 28 }
    viewport.first = 25
    viewport.top = 1200
    tracker.measure('turn', 25, 100)
    expect(jumps).toEqual(cancel ? [[25]] : [[25], [25, 351]])
    expect(slot.visible).toBe(false)
    unbind()
  }
})

test('cleanup for a stale mount cannot disable the current reveal handler', () => {
  const slot = proxy(markerSlot())
  const old = markerViewport(),
    current = markerViewport()
  let calls = 0
  const prior = view()
  const unbind = old.bind(
    'turn',
    slot,
    15,
    () => prior,
    () => {
      throw Error('stale')
    },
  )
  const stale = slot.reveal
  current.bind('turn', slot, 15, view, () => {
    calls++
  })
  prior.first = 16
  old.update()
  expect(slot.visible).toBe(true)
  unbind()
  stale?.()
  slot.reveal?.()
  expect(calls).toBe(1)
})

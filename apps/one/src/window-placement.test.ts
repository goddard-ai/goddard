import { expect, test } from 'bun:test'
import { savedDisplay } from './display-lookup'
import { legacyWindowPlacement, windowFrame } from './window-placement-core'

const screen = { x: 0, y: 0, width: 1440, height: 900 }
const floating = { x: 72, y: 48, width: 1200, height: 760 }
const state = { app_state_version: 1, window_state: floating }

test('imports GPUI floating bounds before zooming and converts the top-left origin', () => {
  const saved = legacyWindowPlacement({
    ...state,
    window_state: { ...floating, maximized: true },
  })!
  expect(saved.maximized).toBeTrue()
  expect(windowFrame(saved, screen)).toEqual({ ...floating, y: 92 })
  expect(legacyWindowPlacement(state)?.maximized).toBeFalse()
})

test('re-anchoring after a display change keeps a titlebar grip and the desktop minimum', () => {
  const saved = legacyWindowPlacement({
    ...state,
    window_state: { x: 3500, y: 1300, width: 420, height: 300 },
  })!
  expect(windowFrame(saved, screen)).toEqual({ x: 1280, y: -658, width: 980, height: 680 })
  expect(windowFrame({ ...saved, x: -1800, y: -200 }, screen)).toEqual({
    x: -820,
    y: 220,
    width: 980,
    height: 680,
  })
})

test('unknown and malformed desktop state cannot supply a native frame', () => {
  expect(legacyWindowPlacement(undefined)).toBeNull()
  expect(legacyWindowPlacement({ ...state, app_state_version: 2 })).toBeNull()
  for (const width of [undefined, '1200', NaN, Infinity]) {
    expect(legacyWindowPlacement({ ...state, window_state: { ...floating, width } })).toBeNull()
  }
})

test('GPUI display identity follows the monitor across enumeration order and falls back on unplug', () => {
  const uuid = 'cafefeed-1234-4567-89ab-123456789abc'
  const saved = legacyWindowPlacement({
    ...state,
    window_state: { ...floating, display: uuid.toUpperCase() },
  })!
  const left = { x: -1920, y: -100, width: 1920, height: 1080 }
  const output = JSON.stringify({ [uuid]: [-1920, -100, 1920, 1080] })
  const target = savedDisplay(saved.display!, output, [screen, left])
  expect(target).toBe(left)
  expect(windowFrame(saved, target!)).toEqual({ ...floating, x: -1848, y: 172 })
  expect(savedDisplay(saved.display!, output, [left, screen])).toBe(left)
  expect(savedDisplay(saved.display!, output, [screen])).toBeUndefined()
  expect(savedDisplay(saved.display!, output, [screen, { ...left, y: 0 }])).toBeUndefined()
  expect(savedDisplay(saved.display!, 'broken', [left, screen])).toBeUndefined()
})

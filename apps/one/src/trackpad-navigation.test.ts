import { expect, test } from 'bun:test'
import { trackpadNavigation } from './trackpad-navigation'

function fixture() {
  const moves: number[] = []
  const sample = trackpadNavigation((direction) => moves.push(direction))
  sample(0, 3, 3, 0, false, 60, 0)
  return { moves, sample }
}

test('trackpad navigation includes final motion as one or all fingers lift', () => {
  for (const ended of [1, 3]) {
    const { moves, sample } = fixture()
    sample(0.02, 3, 0, 0, false, 42, 0)
    expect(moves).toEqual([])
    sample(0.03, 3 - ended, 0, ended, false, 35, 0)
    expect(moves).toEqual([-1])
  }
})

test('a brief interruption reanchors without counting the centroid jump or firing twice', () => {
  const { moves, sample } = fixture()
  sample(0.02, 3, 0, 0, false, 45, 0)
  sample(0.03, 2, 0, 1, false, 45, 0)
  sample(0.05, 3, 1, 0, false, 80, 0)
  expect(moves).toEqual([])
  sample(0.07, 3, 0, 0, false, 67, 0)
  sample(0.08, 2, 0, 1, false, 67, 0)
  sample(0.09, 3, 1, 0, false, 67, 0)
  sample(0.1, 3, 0, 0, false, 40, 0)
  expect(moves).toEqual([-1])
})

test('long interruptions discard travel and only dominant horizontal motion navigates', () => {
  const { moves, sample } = fixture()
  sample(0.02, 3, 0, 0, false, 45, 0)
  sample(0.03, 2, 0, 1, false, 45, 0)
  sample(0.5, 3, 1, 0, false, 40, 0)
  sample(0.52, 3, 0, 0, false, 30, 0)
  sample(0.53, 3, 0, 0, false, 60, 15)
  expect(moves).toEqual([])
  sample(0.54, 3, 0, 0, false, 60, 10)
  expect(moves).toEqual([1])
})

test('four fingers or cancellation suppress the rest of the gesture until a fresh start', () => {
  for (const cancelled of [false, true]) {
    const { moves, sample } = fixture()
    sample(0.01, cancelled ? 3 : 4, 0, 0, cancelled, 60, 0)
    sample(0.02, 3, 0, 0, false, 30, 0)
    expect(moves).toEqual([])
    sample(0.3, 1, 1, 0, false, 0, 0)
    sample(0.4, 3, 2, 0, false, 30, 0)
    sample(0.5, 3, 0, 0, false, 50, 0)
    expect(moves).toEqual([1])
  }
})

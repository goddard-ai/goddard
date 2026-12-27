import { expect, test } from 'bun:test'
import { historyRows } from '../terminal/scrollback'
import { scrollbackWindow } from '../terminal/scrollback-window'

class Row {
  constructor(readonly line: number) {}
  isEqualNode(other: Row) {
    return this.line === other.line
  }
}

function transition(previous: number, count: number, added: number) {
  const rows = Array.from({ length: Math.min(previous, historyRows) }, (_, i) => new Row(i))
  const newest = rows.length - 1 + added
  return scrollbackWindow(count, previous, rows, offset => new Row(newest - offset))
}

test('limits initial history and drops only the displaced portion on append', () => {
  expect(transition(0, 23000, 23000)).toEqual({ drop: 0, append: 10000 })
  expect(transition(9998, 10004, 6)).toEqual({ drop: 4, append: 6 })
  expect(transition(12000, 12001, 1)).toEqual({ drop: 1, append: 1 })
  expect(transition(12000, 12000, 0)).toEqual({ drop: 0, append: 0 })
  expect(transition(12000, 0, 0)).toEqual({ drop: 10000, append: 0 })
})

test('handles page eviction even if the backend row count shrinks or stays unchanged', () => {
  for (const added of [1, 134, 150]) {
    expect(transition(15100, 15100 + added - 134, added)).toEqual({ drop: added, append: added })
  }
})

test('replaces stale rows when one burst crosses the history and byte limits', () => {
  expect(transition(8200, 15010, 16000)).toEqual({ drop: 8200, append: 10000 })
  expect(transition(15030, 15010, 16000)).toEqual({ drop: 10000, append: 10000 })
})

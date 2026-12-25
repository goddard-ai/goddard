import { expect, test } from 'bun:test'
import { createDesktopNavigationHistory, type DesktopLocation } from './desktop-navigation-history'

const task = (id: string): DesktopLocation => ({ kind: 'task', id })
const available = () => true

test('moves back and forward and branches when the user visits another task', () => {
  const history = createDesktopNavigationHistory()
  const first = task('first')
  const second = task('second')
  const terminal: DesktopLocation = { kind: 'terminal', id: 'terminal' }
  history.visit(first)
  history.visit(second)
  history.visit(terminal)
  expect(history.begin(-1, available)).toEqual(second)
  history.visit(second)
  expect(history.begin(1, available)).toEqual(terminal)
  history.visit(terminal)
  expect(history.begin(-1, available)).toEqual(second)
  history.visit(second)
  history.visit(task('branched'))
  expect(history.canMove(1, available)).toBe(false)
  expect(history.begin(-1, available)).toEqual(second)
})

test('skips dead or repointed hosts and allows retrying an unsuccessful remote hop', () => {
  const history = createDesktopNavigationHistory()
  const old = { kind: 'remote', id: 'same', hostId: 'host', identity: {} } as const
  const next = { ...old, identity: {} }
  history.visit(task('local'))
  history.visit(old)
  history.visit(next)
  history.visit(task('current'))
  expect(history.begin(-1, (entry) => entry !== old)).toBe(next)
  history.cancel(next)
  expect(history.begin(-1, (entry) => entry !== old && entry !== next)).toEqual(task('local'))
  history.visit(task('local'))
  expect(history.begin(1, (entry) => entry !== old && entry !== next)).toEqual(task('current'))
})

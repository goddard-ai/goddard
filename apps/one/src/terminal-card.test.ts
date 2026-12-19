import { test, expect } from 'bun:test'
import { terminalCardHeight, terminalCardLocation } from './terminal-card'
test('card uses the Rust viewport fraction and bounds', () => {
  expect([400, 550, 700, 850, 1300].map(terminalCardHeight)).toEqual([220, 220, 280, 340, 340])
})
test('location uses the deepest project, folds long ancestors and excludes sibling prefixes', () => {
  const projects = [
    { path: '/dev/app', name: 'Outer' },
    { path: '/dev/app/ui', name: 'One' },
  ]
  expect(terminalCardLocation('/dev/app/ui/src', projects)).toBe('One/src')
  expect(terminalCardLocation('/dev/app/ui', projects)).toBe('One')
  expect(terminalCardLocation('/dev/apple/lib', projects)).toBe('lib')
  expect(terminalCardLocation('/dev/app/ui/very-long-ancestor-directory-name/src', projects)).toBe(
    'One/…/src',
  )
  expect(terminalCardLocation('/', projects)).toBe('/')
})

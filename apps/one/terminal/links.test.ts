import { expect, test } from 'bun:test'
import { ownsTerminalClick, rowLinks, terminalLinks, terminalLinkTarget } from './links'

test('modifier ownership follows the program mouse preference with a Shift bypass', () => {
  const prefs = { modifier: 'cmd_or_ctrl' as const, openInMouseMode: false }
  const cmd = { metaKey: true, altKey: false, shiftKey: false }
  expect(ownsTerminalClick(prefs, cmd, false)).toBe(true)
  expect(ownsTerminalClick(prefs, cmd, true)).toBe(false)
  expect(ownsTerminalClick({ ...prefs, openInMouseMode: true }, cmd, true)).toBe(true)
  expect(ownsTerminalClick(prefs, { ...cmd, shiftKey: true }, true)).toBe(true)
  expect(ownsTerminalClick({ ...prefs, modifier: 'alt' }, cmd, false)).toBe(false)
  expect(
    ownsTerminalClick(
      { ...prefs, modifier: 'alt' },
      { ...cmd, metaKey: false, altKey: true },
      false,
    ),
  ).toBe(true)
})

test('link hints preserve balanced delimiters, avoid ordinary words and split adjacent matches', () => {
  const text =
    'Build foo.ts (https://example.test/docs_(api)). [http://[::1]:3000/ok], src/file.ts:8:3! ~/log/out ./next ../top'
  const links = terminalLinks(text)
  expect(links.map((link) => link.value)).toEqual([
    'https://example.test/docs_(api)',
    'http://[::1]:3000/ok',
    'src/file.ts:8:3',
    '~/log/out',
    './next',
    '../top',
  ])
  for (const link of links) expect(text.slice(link.start, link.end)).toBe(link.value)
  expect(terminalLinks('https://a.test/x)https://b.test/y').map((link) => link.value)).toEqual([
    'https://a.test/x',
    'https://b.test/y',
  ])
})

test('soft-wrapped targets keep UTF-16 offsets and remote terminal rows omit local paths', () => {
  const lines = ['Σ 😀 https://exa', 'mple.test/file', '?q=1 src/x.ts ']
  const link = {
    value: 'https://example.test/file?q=1',
    start: { row: 0, offset: 5 },
    end: { row: 2, offset: 4 },
  }
  expect(rowLinks(lines, 0, true)).toEqual([link])
  expect(rowLinks(lines, 1, true)).toEqual([link])
  expect(rowLinks(lines, 2, false)).toEqual([link])
  expect(rowLinks(lines, 2, true)[1]?.value).toBe('src/x.ts')
  expect(rowLinks(['x ', 'https://a.test'], 1, false)[0]?.start).toEqual({ row: 1, offset: 0 })
  expect(rowLinks(['file:///Users/someone/notes'], 0, false)).toEqual([])
})

test('the native link boundary rechecks schemes and resolves only real local files', () => {
  const files = new Set(['/repo/src/main.ts', '/repo/src/file:3', '/Users/u/a b', '/Users/u/log'])
  const local = { cwd: '/repo', home: '/Users/u', exists: (path: string) => files.has(path) }
  expect(terminalLinkTarget('src/main.ts:123:45', local)).toEqual({
    kind: 'file',
    path: '/repo/src/main.ts',
  })
  expect(terminalLinkTarget('src/file:3', local)).toEqual({
    kind: 'file',
    path: '/repo/src/file:3',
  })
  expect(terminalLinkTarget('~/log', local)).toEqual({ kind: 'file', path: '/Users/u/log' })
  expect(terminalLinkTarget('file:///Users/u/a%20b', local)).toEqual({
    kind: 'file',
    path: '/Users/u/a b',
  })
  expect(terminalLinkTarget('https://example.test')).toEqual({
    kind: 'url',
    url: 'https://example.test/',
  })
  for (const value of ['src/main.ts', 'file:///Users/u/log', '~/log'])
    expect(terminalLinkTarget(value)).toBeUndefined()
  for (const value of [
    'file://elsewhere/Users/u/log',
    'file:///Users/u/%00',
    'src/missing.ts',
    'javascript:alert(1)',
    'data:text/html,example',
    'https://a.test\nnext',
  ])
    expect(terminalLinkTarget(value, local)).toBeUndefined()
})

import { expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { GhosttyCore } from '@wterm/ghostty'
import { terminalScrollback } from '../terminal/scrollback'
import { legacyScrollbackPath, scrollbackOutput } from './terminal-scrollback-snapshot'
const bytes = (text: string) => new TextEncoder().encode(text)

test('sidecars are restricted to a single UUID in the Rust scrollback directory', () => {
  const id = crypto.randomUUID()
  expect(legacyScrollbackPath('/fixture', id)).toBe('/fixture/terminal-scrollback/' + id + '.txt')
  for (const invalid of ['../state', id + '/other', id + '.txt', id + '\n', ''])
    expect(legacyScrollbackPath('/fixture', invalid)).toBeNull()
})

test('only plain text and normalized CRLF reach the renderer', () => {
  expect(scrollbackOutput(bytes('one\t二\r\n\n\x1b[2J\x1b]0;title\x07\u009b6n\x00\x7f'))).toBe(
    'one 二\r\n\r\n[2J]0;title6n\r\n',
  )
  expect(scrollbackOutput(bytes('\u009b\r\x00'))).toBe('')
})

test('large snapshots retain the newest 1200 lines and at most 128 KiB before CRLF expansion', () => {
  const text = Array.from({ length: 1500 }, (_, i) => 'line' + i).join('\n')
  const lines = scrollbackOutput(bytes(text)).split('\r\n')
  expect(lines).toHaveLength(1201)
  expect(lines[0]).toBe('line300')
  expect(lines[1199]).toBe('line1499')
  const large = scrollbackOutput(bytes('界'.repeat(50000) + '\nend'))
  expect(bytes(large.slice(0, -2)).length).toBeLessThanOrEqual(128 * 1024)
  expect(large.endsWith('end\r\n')).toBe(true)
})

test('Ghostty shows restored history above the fresh prompt without executing control sequences', async () => {
  const wasm = readFileSync(fileURLToPath(import.meta.resolve('@wterm/ghostty/ghostty-vt.wasm')))
  const core = await GhosttyCore.load({
    wasmPath: 'data:application/wasm;base64,' + wasm.toString('base64'),
  })
  core.init(24, 3)
  core.writeString(scrollbackOutput(bytes('previous\n\x1b[2J\n二')))
  core.writeString('fresh> ')
  expect(terminalScrollback(core)).toBe('previous\n[2J\n二\nfresh>')
})

import { commandContext } from '../terminal/command-context'
import { expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { GhosttyCore } from '@wterm/ghostty'
import { commandTail, historyBytes, terminalScrollback } from '../terminal/scrollback'

test('copies oldest history through the active screen without styles or wide-cell padding', async () => {
  const wasm = readFileSync(fileURLToPath(import.meta.resolve('@wterm/ghostty/ghostty-vt.wasm')))
  const core = await GhosttyCore.load({
    wasmPath: 'data:application/wasm;base64,' + wasm.toString('base64'),
  })
  core.init(12, 3)
  core.writeString('  one\r\n二 two\r\n\r\n\x1b[31mthree\r\n四 end')
  const text = '  one\n二 two\n\nthree\n四 end'
  expect(terminalScrollback(core)).toBe(text)
  core.writeString('\x1b[?1049h\x1b[Halt')
  expect(terminalScrollback(core)).toBe('alt\n\n')
  core.writeString('\x1b[?1049l')
  expect(terminalScrollback(core)).toBe(text)
})

test('snapshot reading excludes concealed cells in scrollback and the visible screen', async () => {
  const wasm = readFileSync(fileURLToPath(import.meta.resolve('@wterm/ghostty/ghostty-vt.wasm')))
  const core = await GhosttyCore.load({
    wasmPath: 'data:application/wasm;base64,' + wasm.toString('base64'),
  })
  core.init(20, 3)
  core.writeString('old\r\na\x1b[8mhidden\x1b[0mb\r\nnext\r\nline\r\n\x1b[8minvisible\x1b[0mend')
  expect(terminalScrollback(core, 4)).toBe('a      b\nnext\nline\n         end')
  expect(terminalScrollback(core, 2)).toBe('line\n         end')
  expect(commandTail(core)).toBe('next\nline\n         end')
  core.writeString('\x1b[2J\x1b[H  new')
  expect(commandTail(core)).toBe('  new')
})

test('command generation reads the last 60 grid rows and a valid 12 KiB UTF-8 tail', async () => {
  const wasm = readFileSync(fileURLToPath(import.meta.resolve('@wterm/ghostty/ghostty-vt.wasm')))
  const core = await GhosttyCore.load({
    wasmPath: 'data:application/wasm;base64,' + wasm.toString('base64'),
  })
  core.init(240, 4)
  core.writeString(Array.from({ length: 70 }, (_, i) => 'row' + i).join('\r\n'))
  expect(commandContext(core).split('\n')).toEqual(Array.from({ length: 60 }, (_, i) => 'row' + (i + 10)))
  core.writeString(('\r\n' + '界'.repeat(110)).repeat(65))
  const text = commandContext(core)
  expect(Buffer.byteLength(text)).toBeLessThanOrEqual(12288)
  expect(Buffer.byteLength(text)).toBeGreaterThan(12285)
  expect(text).not.toContain('\ufffd')
})

test('live history keeps the last 10,000 rows in addition to the viewport', async () => {
  const wasm = readFileSync(fileURLToPath(import.meta.resolve('@wterm/ghostty/ghostty-vt.wasm')))
  const core = await GhosttyCore.load({
    wasmPath: 'data:application/wasm;base64,' + wasm.toString('base64'),
    scrollbackLimit: historyBytes,
  })
  core.init(300, 24)
  core.writeString(Array.from({ length: 10100 }, (_, i) => 'row' + i).join('\r\n'))
  const lines = terminalScrollback(core).split('\n')
  expect(lines).toHaveLength(10024)
  expect(lines[0]).toBe('row76')
  expect(lines.at(-1)).toBe('row10099')
  expect(terminalScrollback(core, 2)).toBe('row10098\nrow10099')
})

test('OSC 8 destinations follow cells through history, overwrites and alternate screens', async () => {
  const wasm = readFileSync(fileURLToPath(import.meta.resolve('@wterm/ghostty/ghostty-vt.wasm')))
  const core = await GhosttyCore.load({
    wasmPath: 'data:application/wasm;base64,' + wasm.toString('base64'),
  })
  core.init(12, 3)
  const label = (id: string) => '\x1b]8;;https://example.test/' + id + '\x07open\x1b]8;;\x07'
  core.writeString(label('a') + ' ' + label('b'))
  expect(core.getCell(0, 0).linkUri).toBe('https://example.test/a')
  expect(core.getCell(0, 4).linkUri).toBeUndefined()
  expect(core.getCell(0, 5).linkUri).toBe('https://example.test/b')
  core.writeString('\r\n\r\n\r\n' + label('c'))
  expect(core.getScrollbackCell(0, 5).linkUri).toBe('https://example.test/b')
  expect(terminalScrollback(core)).toBe('open open\n\n\nopen')
  core.writeString('\x1b[?1049h\x1b[H' + label('alt'))
  expect(core.getCell(0, 0).linkUri).toBe('https://example.test/alt')
  core.writeString('\x1b[?1049l')
  expect(core.getCell(2, 0).linkUri).toBe('https://example.test/c')
  core.writeString('\ropen')
  expect(core.getCell(2, 0).linkUri).toBeUndefined()
  core.writeString('\x1bc')
  expect(core.getScrollbackCount()).toBe(0)
})

test('command preview skips empty rows and keeps the last three visible lines in order', async () => {
  const wasm = readFileSync(fileURLToPath(import.meta.resolve('@wterm/ghostty/ghostty-vt.wasm')))
  const core = await GhosttyCore.load({
    wasmPath: 'data:application/wasm;base64,' + wasm.toString('base64'),
  })
  core.init(30, 8)
  core.writeString('first\r\n二 two\r\n\r\n  three   \r\n\x1b[8mhidden\x1b[0m\r\nfour')
  expect(commandTail(core)).toBe('二 two\n  three\nfour')
})

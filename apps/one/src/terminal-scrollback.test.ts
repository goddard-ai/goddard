import { expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { GhosttyCore } from '@wterm/ghostty'
import { terminalScrollback } from '../terminal/scrollback'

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
})

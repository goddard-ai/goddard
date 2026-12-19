import { expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { GhosttyCore } from '@wterm/ghostty'
import { clearScrollbackSequence } from '../terminal/clear-scrollback'

test('clear keeps styled prompt and cursor, erases history and leaves alternate screens alone', async () => {
  const wasm = readFileSync(fileURLToPath(import.meta.resolve('@wterm/ghostty/ghostty-vt.wasm')))
  const core = await GhosttyCore.load({
    wasmPath: 'data:application/wasm;base64,' + wasm.toString('base64'),
  })
  core.init(40, 4)
  core.writeString('one\r\ntwo\r\nthree\r\nfour\r\n\x1b[31mprompt$ abc\r\nbelow\x1b[1A\x1b[9G')
  expect(core.getScrollbackCount()).toBeGreaterThan(0)
  const prompt = Array.from({ length: 11 }, (_, col) => core.getCell(2, col))
  core.writeString(clearScrollbackSequence(core))
  expect(core.getScrollbackCount()).toBe(0)
  expect(core.getCursor()).toMatchObject({ row: 0, col: 8 })
  expect(Array.from({ length: 11 }, (_, col) => core.getCell(0, col))).toEqual(prompt)
  expect([0, 32]).toContain(core.getCell(1, 0).char)
  core.writeString(clearScrollbackSequence(core))
  expect(core.getCell(0, 0).char).toBe(112)
  core.writeString('\x1b[?1049hfull screen')
  expect(clearScrollbackSequence(core)).toBe('')
})

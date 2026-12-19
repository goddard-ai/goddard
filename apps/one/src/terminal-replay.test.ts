import { expect, test } from 'bun:test'
import { TerminalReplay } from './terminal-replay'

test('claim boundaries preserve incomplete escape and UTF-8 sequences byte for byte', () => {
  const replay = new TerminalReplay()
  replay.observe(Uint8Array.of(27, 91))
  replay.observe(Uint8Array.of(109, 226))
  expect(replay.consume(Uint8Array.of(27, 91, 109, 226, 130, 172))).toEqual({
    reset: false,
    skip: 4,
  })
  expect(replay.consume(Uint8Array.of(226))).toEqual({ reset: false, skip: 0 })
})

test('matches the daemon window across growth, wrap and oversized writes', () => {
  const limit = 256 * 1024
  const bytes = Uint8Array.from({ length: limit + 7231 }, (_, i) => i % 251)
  for (const size of [4096, 5555, bytes.length]) {
    const replay = new TerminalReplay()
    for (let i = 0; i < bytes.length; i += size) replay.observe(bytes.subarray(i, i + size))
    expect(replay.consume(bytes.subarray(-limit))).toEqual({ reset: false, skip: limit })
  }
})

test('only a full prefix match can suppress output', () => {
  const replay = new TerminalReplay()
  for (const tail of [Uint8Array.of(1), Uint8Array.of(2, 3, 4), Uint8Array.of(1, 2, 4)]) {
    replay.observe(Uint8Array.of(1, 2, 3))
    expect(replay.consume(tail)).toEqual({ reset: true, skip: 0 })
  }
  replay.observe(Uint8Array.of(1))
  expect(replay.consume()).toEqual({ reset: false, skip: 0 })
})

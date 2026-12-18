import { expect, test } from 'bun:test'
import { TerminalTitleParser, type TerminalTitleEvent } from './terminal-title'

test('reads UTF-8 titles and shell reports across arbitrary PTY chunk boundaries', () => {
  const events: TerminalTitleEvent[] = []
  const parser = new TerminalTitleParser((event) => events.push(event))
  const bytes = new TextEncoder().encode(
    'output\x1b]2;éclair\x1b\\\x1b]0;second\x07\x1b]2;goddard-shell:begin\x07' +
      '\x1b]2;waku-shell:cwd:/tmp/a b\x1b\\\x1b]2;goddard-shell:end: 127\x07' +
      '\x1b]2;goddard-command-exit:0\x07\x1b]8;;https://example.com\x07',
  )
  for (const byte of bytes) parser.write(Uint8Array.of(byte))
  expect(events).toEqual([
    { type: 'title', title: 'éclair' },
    { type: 'title', title: 'second' },
    { type: 'begin' },
    { type: 'cwd', path: '/tmp/a b' },
    { type: 'end', code: 127 },
    { type: 'command-exit', code: 0 },
  ])
})

test('oversized or interrupted titles cannot leak into the next report', () => {
  const events: TerminalTitleEvent[] = []
  const parser = new TerminalTitleParser((event) => events.push(event))
  const encoder = new TextEncoder()
  parser.write(encoder.encode(`\x1b]2;${'x'.repeat(9000)}\x07`))
  parser.write(encoder.encode('\x1b]2;partial'))
  parser.reset()
  parser.write(encoder.encode('\x1b]2;valid\x07'))
  expect(events).toEqual([{ type: 'title', title: 'valid' }])
})

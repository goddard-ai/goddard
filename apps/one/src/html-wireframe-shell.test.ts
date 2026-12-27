import { expect, test } from 'bun:test'
import { wireframeEvent } from './html-wireframe-shell'

test('only the current document and webview can signal readiness', () => {
  const event = { instance: 'a', document: 'plan', type: 'ready' }
  const accept = (value: unknown) => wireframeEvent(value, 'a', 'plan')?.type === 'ready'
  expect(accept(JSON.stringify(event))).toBe(true)
  for (const other of [
    { instance: 'b' },
    { document: 'task' },
    { type: 'viewState' },
    { extra: 'x'.repeat(65536) },
  ])
    expect(accept(JSON.stringify({ ...event, ...other }))).toBe(false)
  for (const malformed of [null, event, '{', 'null', '[]']) expect(accept(malformed)).toBe(false)
})

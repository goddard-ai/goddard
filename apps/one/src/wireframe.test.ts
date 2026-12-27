import { expect, test } from 'bun:test'
import { parseWireframe } from './wireframe'

const screen = { name: 'Main', width: 360, height: 640, root: { type: 'frame' } }
function parse(root: unknown) {
  return parseWireframe(
    JSON.stringify({ version: 1, name: 'Plan', screens: [{ ...screen, root }] }),
  ).screens[0].root
}

test('One accepts the shared Boss redesign fixture and keeps the annotated layout', async () => {
  const fixture = new URL(
    '../../../crates/waku-protocol/tests/fixtures/boss-brain-redesign.wireframe.json',
    import.meta.url,
  )
  const document = parseWireframe(await Bun.file(fixture).text())
  expect(document.screens[0]).toMatchObject({ width: 1200, height: 800 })
  const root = document.screens[0].root
  if (root.type !== 'frame') throw new Error('Expected a frame')
  expect(root.children[0]).toMatchObject({
    type: 'frame',
    direction: 'row',
    padding: { x: 16, y: 12 },
    gap: 10,
    align: 'center',
    annotations: 'Shared header — Boss name and host, Identity menu, Chat action',
  })
})

test('wireframes decode protocol defaults and discard extra fields', () => {
  expect(parseWireframe('{"version":1,"name":"Draft"}').screens).toEqual([])
  const root = parse({
    type: 'frame',
    padding: 5,
    children: [
      { type: 'divider' },
      { type: 'text', text: 'Title', style: 'ignored' },
      { type: 'rect', label: 'Logo', width: 'fill', height: 24, fill: 'ink' },
    ],
  })
  expect(root).toMatchObject({
    direction: 'column',
    align: 'stretch',
    justify: 'start',
    gap: 0,
    padding: { x: 5, y: 5 },
    children: [
      { type: 'divider' },
      { role: 'body', tone: 'primary', align: 'start', width: 'hug', height: 'hug' },
      { type: 'rect', width: 'fill', height: 24, cornerRadius: 0, fill: 'ink' },
    ],
  })
  if (root.type === 'frame') expect(root.children[1]).not.toHaveProperty('style')
})

test('version errors precede shape checks and unsupported nodes cannot reach layout', () => {
  expect(() => parseWireframe('{"version":2,"screens":false}')).toThrow(
    'unsupported wireframe version 2',
  )
  for (const value of ['{', '{}', '{"version":1,"name":"" ,"screens":null}'])
    expect(() => parseWireframe(value)).toThrow('malformed')
  for (const root of [
    { type: 'html' },
    { type: 'text' },
    { type: 'rect', fill: 'blue' },
    { type: 'text', text: 'hello', width: '100%' },
    { type: 'frame', children: [null] },
    { type: 'frame', align: null },
    { type: 'frame', padding: { x: '1' } },
  ])
    expect(() => parse(root)).toThrow('malformed')
  for (const width of [-1, 0, 1e-90])
    expect(() =>
      parseWireframe(JSON.stringify({ version: 1, name: '', screens: [{ ...screen, width }] })),
    ).toThrow('dimensions')
})

test('the 2000-node budget covers all screens, including their roots', () => {
  const root = { type: 'frame', children: Array(999).fill({ type: 'divider' }) }
  const screens = Array(2).fill({ ...screen, root })
  const read = () => parseWireframe(JSON.stringify({ version: 1, name: '', screens }))
  expect(read().screens).toHaveLength(2)
  screens.push(screen)
  expect(read).toThrow('2000-node limit')
})

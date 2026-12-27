import { test, expect } from 'bun:test'
import { parseWireframe } from './wireframe'
import { fitScreen, scrollWireframe, wireNodeStyle } from './wireframe-layout'

function screen(root: unknown) {
  return parseWireframe(
    JSON.stringify({
      version: 1,
      name: '',
      screens: [{ name: 'Main', width: 800, height: 600, root }],
    }),
  ).screens[0]
}

test('screens shrink proportionally, never enlarge and fill their root', () => {
  const doc = screen({
    type: 'frame',
    width: 100,
    height: 50,
    direction: 'row',
    padding: { x: 12, y: 8 },
    justify: 'space_between',
    gap: 8,
    cornerRadius: 10,
    stroke: 'accent',
  })
  expect(fitScreen(doc, 400)).toEqual({ scale: 0.5, width: 400, height: 300 })
  expect(fitScreen(doc, 1200)).toEqual({ scale: 1, width: 800, height: 600 })
  expect(wireNodeStyle(doc.root, null, 0.5)).toMatchObject({
    width: '100%',
    height: '100%',
    flexDirection: 'row',
    justifyContent: 'space-between',
    gap: 4,
    padding: '4px 6px',
    borderRadius: 5,
    border: '0.5px solid var(--accent)',
  })
})

test('fill uses remaining space on the main axis and full size across it', () => {
  const rect = screen({ type: 'rect', width: 'fill', height: 'fill', fill: 'ink' }).root
  expect(wireNodeStyle(rect, 'row', 0.5)).toMatchObject({
    flex: 1,
    minWidth: 0,
    height: '100%',
    color: 'var(--on-inverse)',
  })
  expect(wireNodeStyle(rect, 'column', 0.5)).toMatchObject({ flex: 1, minHeight: 0, width: '100%' })
  const divider = screen({ type: 'divider' }).root
  expect(wireNodeStyle(divider, 'row', 0.5)).toMatchObject({ height: '100%', width: 0.5 })
  expect(wireNodeStyle(divider, 'column', 0.5)).toMatchObject({ width: '100%', height: 0.5 })
  const title = screen({
    type: 'text',
    text: 'Headline',
    role: 'title',
    tone: 'secondary',
    width: 200,
    align: 'end',
  }).root
  expect(wireNodeStyle(title, 'column', 0.5)).toMatchObject({
    width: 100,
    fontSize: 'calc(8px * var(--ui-font-scale, 1))',
    fontWeight: 600,
    textAlign: 'right',
    color: 'var(--text-secondary)',
  })
})

test('wireframe keyboard scrolling matches desktop increments and leaves other keys alone', () => {
  const view = { scrollLeft: 0, scrollTop: 0, scrollHeight: 1700 }
  for (const key of ['ArrowRight', 'ArrowDown', 'PageDown'])
    expect(scrollWireframe(view, key)).toBe(true)
  expect(view).toMatchObject({ scrollTop: 440, scrollLeft: 40 })
  for (const key of ['ArrowLeft', 'ArrowUp', 'PageUp']) scrollWireframe(view, key)
  expect(view).toMatchObject({ scrollTop: 0, scrollLeft: 0 })
  scrollWireframe(view, 'End')
  expect(view.scrollTop).toBe(1700)
  scrollWireframe(view, 'Home')
  expect(view.scrollTop).toBe(0)
  expect(scrollWireframe(view, 'Escape')).toBe(false)
})

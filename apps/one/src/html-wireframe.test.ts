import { expect, test } from 'bun:test'
import { parseHtmlWireframe } from './html-wireframe'

const proposal = await Bun.file(
  new URL('../../../crates/waku-protocol/tests/fixtures/tasks.wireframe.html', import.meta.url),
).text()

test('the protocol fixture retains screen order, anchor scope and the exact source revision', async () => {
  const doc = await parseHtmlWireframe(proposal)
  expect(doc.id).toBe('task-review')
  expect(doc.name).toBe('Task review proposal')
  expect(doc.revision).toBe('404495916224101f1e4aa0f51b3c729724d585a35ba2b8cc3e06236fb04a87b2')
  expect(doc.screens.map(({ id, width, height }) => [id, width, height])).toEqual([
    ['tasks', 960, 640],
    ['empty', 800, 600],
  ])
  expect(doc.screens[0].anchors).toContainEqual({ id: 'task-sidebar', label: 'Task navigation' })
  expect(doc.screens[1].anchors.some((item) => item.id === 'task-sidebar')).toBe(true)
  expect((await parseHtmlWireframe(proposal + '\n')).revision).not.toBe(doc.revision)
})

test('ambiguous document identity, sizes and orphaned anchors fail validation', async () => {
  for (const invalid of [
    proposal.replace('content="1"', 'content="2"'),
    proposal.replace('goddard-wireframe-id', 'other'),
    proposal.replace('</head>', '<meta name="goddard-wireframe-id" content="other"></head>'),
    proposal.replace('data-wireframe-screen="empty"', 'data-wireframe-screen="tasks"'),
    proposal.replace('</aside>', '<span data-wireframe-id="task-sidebar"></span></aside>'),
    proposal.replace('</aside>', '<span data-wireframe-screen="nested"></span></aside>'),
    proposal.replace('</body>', '<span data-wireframe-id="orphan"></span></body>'),
    proposal.replace('data-wireframe-id="task-sidebar"', 'data-wireframe-id="bad id"'),
    ...['0', '16385', 'Infinity', 'NaN', '1e-60', '0x100'].map((width) =>
      proposal.replace('data-wireframe-width="960"', `data-wireframe-width="${width}"`),
    ),
  ])
    await expect(parseHtmlWireframe(invalid)).rejects.toThrow()
})

test('HTML wireframes reject active content and over-budget inputs', async () => {
  for (const payload of [
    '<script>bad()</script>',
    '<svg onload="bad()"></svg>',
    '<iframe srcdoc="bad"></iframe>',
    '<template><script>x</script></template>',
    '<meta HTTP-EQUIV="refresh" content="0">',
    '<link rel="stylesheet">',
    '<base href="/">',
    '<object></object>',
    '<embed>',
    '<div srcdoc="x"></div>',
    '<div>'.repeat(65),
    '<br>'.repeat(2001),
    Array.from(
      { length: 63 },
      (_, index) => `<section data-wireframe-screen="id${index}"></section>`,
    ).join(''),
  ])
    await expect(
      parseHtmlWireframe(proposal.replace('</body>', payload + '</body>')),
    ).rejects.toThrow()
  await expect(parseHtmlWireframe('é'.repeat(524289))).rejects.toThrow('1 MiB')
})

test('labels decode entities, collapse whitespace and truncate by Unicode scalar', async () => {
  const source = proposal.replace(
    '</aside>',
    '<div data-wireframe-id="one">  A &amp; <b>B</b>   C</div><div data-wireframe-id="two">' +
      '𠮷'.repeat(161) +
      '</div></aside>',
  )
  const { screens } = await parseHtmlWireframe(source)
  expect(screens[0].anchors).toContainEqual({ id: 'one', label: 'A & B C' })
  expect(screens[0].anchors).toContainEqual({ id: 'two', label: '𠮷'.repeat(160) })
})

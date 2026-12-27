import { expect, test } from 'bun:test'
import {
  captureEditorView,
  createEditorViews,
  editorLineAt,
  editorRevealTop,
  pendingEditorScroll,
  restoreEditorView,
} from './file-editor-view'
import { editorKey } from './git-file-editors'

function field(value: string) {
  return {
    value,
    selectionStart: 0,
    selectionEnd: 0,
    selectionDirection: 'none' as HTMLTextAreaElement['selectionDirection'],
    scrollTop: 0,
    scrollLeft: 0,
    setSelectionRange(
      start: number,
      end: number,
      direction?: HTMLTextAreaElement['selectionDirection'],
    ) {
      this.selectionStart = start
      this.selectionEnd = end
      this.selectionDirection = direction ?? 'none'
      this.scrollTop = 0
      this.scrollLeft = 0
    },
  }
}

test('editor restoration preserves backward selections and both axes without storing file contents', () => {
  const source = field('first\nsecond\nthird')
  source.setSelectionRange(2, 12, 'backward')
  source.scrollTop = 47
  source.scrollLeft = 19
  const saved = captureEditorView(source)
  expect(saved).toEqual({ start: 2, end: 12, direction: 'backward', top: 47, left: 19 })
  const restored = field(source.value)
  restoreEditorView(restored, saved)
  expect(captureEditorView(restored)).toEqual(saved)
})

test('a previously valid range clamps after a reload without splitting an emoji', () => {
  const text = field('a😀b')
  restoreEditorView(text, { start: 2, end: 55, direction: 'forward', top: 0, left: 0 })
  expect([text.selectionStart, text.selectionEnd]).toEqual([1, 4])
  restoreEditorView(text, { start: 20, end: 20, direction: 'none', top: 0, left: 0 })
  expect([text.selectionStart, text.selectionEnd]).toEqual([4, 4])
})

test('the view and consumed jump belong only to this editor and oldest entries expire', () => {
  const views = createEditorViews(2)
  const file = { path: 'notes.txt', source: 'worktree' as const }
  const scope = { daemon: 'local', taskId: 'task', cwd: '/repo', privateTask: false }
  const key = editorKey(scope, file)
  const saved = captureEditorView(field('text'))
  views.save(key, saved, 'jump-1')
  expect(views.get(key)).toEqual({ view: saved, positionId: 'jump-1' })
  for (const change of [
    { taskId: 'other' },
    { daemon: 'ssh' },
    { privateTask: true },
    { cwd: '/other' },
  ])
    expect(views.get(editorKey({ ...scope, ...change }, file))).toBeUndefined()
  expect(views.get(editorKey(scope, { ...file, source: 'head' }))).toBeUndefined()
  views.save('second', saved, null)
  views.save(key, saved, 'jump-2')
  views.save('third', saved, null)
  expect(views.get('second')).toBeUndefined()
  expect(views.get(key)?.positionId).toBe('jump-2')
})

test('jump and search preserve visible lines and land clipped matches 35 percent down like Rust', () => {
  expect(editorRevealTop(100, 300, 800, 200, 16)).toBe(100)
  expect(editorRevealTop(100, 300, 800, 116, 16)).toBe(100)
  expect(editorRevealTop(100, 300, 800, 368, 16)).toBe(100)
  expect(editorRevealTop(100, 300, 800, 600, 16)).toBe(495)
  expect(editorRevealTop(100, 300, 420, 600, 16)).toBe(120)
  expect(editorRevealTop(100, 300, 800, 50, 16)).toBe(0)
  expect(editorRevealTop(100, 0, 800, 600, 16)).toBe(100)
})

test('line numbers account for UTF-16 selection endpoints and trailing blank lines', () => {
  const text = '😀\nabc\n'
  expect(editorLineAt(text, 2)).toBe(1)
  expect(editorLineAt(text, 3)).toBe(2)
  expect(editorLineAt(text, 7)).toBe(3)
  expect(editorLineAt('', 0)).toBe(1)
})

test('first layout retries clamped scroll offsets unless a new selection or scroll wins', () => {
  const input = field('abc')
  const saved = { ...captureEditorView(input), top: 100, left: 50 }
  const beforeScroll = pendingEditorScroll(input, saved)
  input.scrollTop = 20
  beforeScroll?.()
  expect(input.scrollTop).toBe(20)
  const beforeSelection = pendingEditorScroll(input, saved)
  input.setSelectionRange(1, 2)
  beforeSelection?.()
  expect(input.scrollTop).toBe(0)
  pendingEditorScroll(input, saved)?.()
  expect([input.scrollTop, input.scrollLeft]).toEqual([100, 50])
  expect(pendingEditorScroll(input, saved)).toBeUndefined()
})

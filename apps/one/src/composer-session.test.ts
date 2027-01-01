import { expect, test } from 'bun:test'
import { replaceInlinePaste } from './composer-inline-pastes'
import { createComposerSession, type ComposerFieldProps } from './composer-session'
import type { ComposerEditorEvent } from './composer-editor'
import { createComposerEditHistory, type ComposerSelection } from './composer-edit-history'

const initial = {
  text: '😀logs!',
  pastes: [{ start: 2, end: 6, revision: 'one' }],
  start: 6,
  end: 6,
}

async function fixture(requested?: ComposerSelection) {
  let receive!: (event: ComposerEditorEvent) => void
  let draft: ReturnType<ComposerFieldProps['read']> = initial
  const loads: ComposerSelection[] = []
  const events: string[] = []
  const props: ComposerFieldProps = {
    owner: {},
    input: { current: null },
    enabled: true,
    label: 'Message',
    picker: false,
    read: () => draft,
    change(text, pastes) {
      draft = { text, pastes }
    },
    focus() {},
    blur() {},
    select() {},
    openPaste({ revision, text }) {
      events.push('open-' + revision + '-' + text)
    },
    copyForCut() {
      return false
    },
    classifyPaste(revision) {
      events.push('classify-' + revision)
    },
    paste() {
      events.push('paste')
    },
    key(key, meta) {
      events.push(meta ? 'cmd-' + key : key)
    },
  }
  const editor = createComposerSession(
    async (callback) => {
      receive = callback
      return {
        view: null!,
        detach() {
          events.push('detach')
        },
        load(_, selection) {
          loads.push(selection)
        },
        relabel(revision, category, label) {
          events.push([revision, category, label].join(':'))
        },
        insertPaste(version, start, end, text, pastes) {
          events.push(JSON.stringify({ version, start, end, text, pastes }))
        },
        replacePaste(version, revision, text, nextRevision, label) {
          events.push(JSON.stringify({ version, revision, text, nextRevision, label }))
        },
        finishCut(version, start, end) {
          events.push(`cut-${version}-${start}-${end}`)
        },
        picker() {},
        focus() {},
        select() {},
      }
    },
    () => props,
    () => events.push('ready'),
    () => events.push('failed'),
    (hover) => events.push(hover ? [hover.text, hover.x, hover.y].join(':') : 'hide'),
  )
  if (requested) editor.request(requested)
  await Promise.resolve()
  return { editor, props, receive, loads, events }
}

test('wait for the latest textarea draft before switching to chips', async () => {
  const { editor, props, receive, loads, events } = await fixture()
  const latest = { ...initial, text: '😀logs!?' }
  props.change(latest.text, latest.pastes)
  receive({ kind: 'loaded', version: 1, draft: initial })
  expect(events).toEqual([])
  expect(loads.map((edit) => edit.value)).toEqual([initial.text, latest.text])
  receive({ kind: 'loaded', version: 2, draft: latest })
  expect(events).toEqual(['ready'])
  editor.detach()
})

test('return expanded selection to the textarea after deleting the final chip', async () => {
  const { editor, props, receive, events, loads } = await fixture()
  receive({ kind: 'loaded', version: 1, draft: initial })
  editor.attach({} as HTMLDivElement)
  receive({ kind: 'focus', version: 1 })
  receive({ kind: 'picker', version: 1, start: 6, end: 6, key: 'Tab', repeat: false })
  receive({ kind: 'copy', version: 1, start: 2, end: 6 })
  expect(editor.selection()).toMatchObject({ start: 2, end: 6 })
  receive({ kind: 'paste', version: 1, start: 6, end: 6 })
  receive({ kind: 'return', version: 1, start: 6, end: 6, metaKey: true, repeat: false })
  receive({ kind: 'changed', version: 2, draft: { text: '😀!', pastes: [], start: 2, end: 2 } })
  editor.sync()
  expect(loads).toHaveLength(1)
  expect(editor.focused).toBe(true)
  expect(editor.selection()).toMatchObject({ value: '😀!', start: 2, end: 2 })
  editor.detach()
  receive({ kind: 'changed', version: 3, draft: initial })
  expect(props.read()).toEqual({ text: '😀!', pastes: [] })
  expect(events).toEqual(['ready', 'Tab', 'cmd-c', 'paste', 'cmd-Enter', 'detach'])
})

test('an undo selection supplied before AppKit mounts takes precedence over the textarea caret', async () => {
  const restored = { value: initial.text, start: 2, end: 6, pastes: initial.pastes }
  const { editor, loads } = await fixture(restored)
  expect(loads).toEqual([restored])
  editor.detach()

  const stale = await fixture({ ...restored, value: 'another draft' })
  expect(stale.loads[0]).toMatchObject({ value: initial.text, start: 7, end: 7 })
  stale.editor.detach()
})

test('undo and redo cross the final chip deletion and replacement after native detach', async () => {
  for (const [start, end, replacement] of [
    [6, 6, ''], // Backspace
    [2, 2, ''], // Forward delete
    [2, 6, 'x'], // Type over the selected attachment
  ] as const) {
    const { editor, props, receive } = await fixture()
    const history = createComposerEditHistory()
    const change = props.change
    props.change = (text, pastes, handoff) => {
      change(text, pastes)
      history.nativeEdit(1, 2, handoff)
    }
    receive({ kind: 'loaded', version: 1, draft: initial })
    editor.attach({} as HTMLDivElement)
    receive({ kind: 'selection', version: 1, start, end })
    // Classification can finish between the last selection event and deletion.
    const labeled = [{ ...initial.pastes[0]!, category: 'Wireframe feedback' }]
    change(initial.text, labeled)
    const text = '😀' + replacement + '!'
    const cursor = 2 + replacement.length
    receive({ kind: 'changed', version: 2, draft: { text, start: cursor, end: cursor, pastes: [] } })
    editor.detach()
    const restored: ComposerSelection[] = []
    const write = (selection: ComposerSelection) => 2 + restored.push(selection)
    expect(history.move(2, text, false, write)).toBeTrue()
    expect(restored[0]).toMatchObject({ value: initial.text, start, end, pastes: labeled })
    expect(history.move(3, initial.text, true, write)).toBeTrue()
    expect(restored[1]).toMatchObject({ value: text, start: cursor, end: cursor, pastes: [] })
    expect(history.move(5, text, false, write)).toBeFalse()
  }
})

test('typing beside an existing chip stays undoable after the field switches', async () => {
  const { editor, props, receive } = await fixture()
  const history = createComposerEditHistory()
  let version = 1
  const change = props.change
  props.change = (text, pastes, edit) => {
    change(text, pastes)
    history.nativeEdit(version, ++version, edit)
  }
  receive({ kind: 'loaded', version, draft: initial })
  editor.attach({} as HTMLDivElement)
  receive({ kind: 'changed', version: 2, draft: { ...initial, text: '😀logs!a', start: 8, end: 8 } })
  receive({ kind: 'changed', version: 3, draft: { ...initial, text: '😀logs!ab', start: 9, end: 9 } })
  receive({ kind: 'selection', version, start: 2, end: 6 })
  receive({ kind: 'changed', version: 4, draft: { text: '😀!ab', start: 2, end: 2, pastes: [] } })
  editor.detach()
  const writes: ComposerSelection[] = []
  const write = (selection: ComposerSelection) => 4 + writes.push(selection)
  expect(history.move(4, '😀!ab', false, write)).toBeTrue()
  expect(history.move(5, '😀logs!ab', false, write)).toBeTrue()
  expect(history.move(6, initial.text, false, write)).toBeFalse()
  expect(writes[0]).toMatchObject({ value: '😀logs!ab', start: 2, end: 6, pastes: initial.pastes })
  expect(writes[1]).toMatchObject({ value: initial.text, start: 6, end: 6, pastes: initial.pastes })
})

test('a competing edit cannot overwrite a replaced draft with identical text', async () => {
  const { editor, props, receive, events } = await fixture()
  receive({ kind: 'loaded', version: 1, draft: initial })
  editor.attach({} as HTMLDivElement)
  props.change(initial.text, [{ ...initial.pastes[0]!, revision: 'replacement' }])
  receive({ kind: 'changed', version: 2, draft: { ...initial, text: '😀logs?' } })
  expect(events).toEqual(['ready', 'failed'])
  expect(props.read().pastes[0]?.revision).toBe('replacement')
  editor.detach()
})

test('a chip opens a snapshot from the matching draft revision only', async () => {
  const { editor, props, receive, events } = await fixture()
  receive({ kind: 'loaded', version: 1, draft: initial })
  editor.attach({} as HTMLDivElement)
  const click = { kind: 'openPaste' as const, version: 1, start: 2, end: 2, revision: 'one' }
  receive({ ...click, revision: 'unknown' })
  receive(click)
  expect(editor.selection().start).toBe(2)
  props.change(initial.text, [{ ...initial.pastes[0]!, revision: 'next' }])
  receive(click)
  editor.detach()
  receive(click)
  expect(events).toEqual(['ready', 'open-one-logs', 'detach'])
})

test('paste editor anchors are relative to the owning view and side chats only preview', async () => {
  const { editor, props, receive, events } = await fixture()
  receive({ kind: 'loaded', version: 1, draft: initial })
  editor.attach({ getBoundingClientRect: () => ({ left: 50, top: 120 }) } as HTMLDivElement)
  const click = {
    kind: 'editPaste' as const,
    version: 1,
    start: 2,
    end: 6,
    revision: 'one',
    left: 7,
    top: 2,
    bottom: 18,
  }
  receive(click)
  expect(events).toEqual(['ready', 'open-one-logs'])
  const targets: unknown[] = []
  props.editPaste = (target) => targets.push(target)
  receive(click)
  receive({ ...click, revision: 'expired' })
  expect(targets).toEqual([{ revision: 'one', text: 'logs', left: 57, top: 122, bottom: 138 }])
  editor.detach()
})

test('category updates bypass draft reload and survive native typing in flight', async () => {
  const { editor, props, receive, events, loads } = await fixture()
  receive({ kind: 'loaded', version: 1, draft: initial })
  editor.attach({} as HTMLDivElement)
  props.change(initial.text, [{ ...initial.pastes[0]!, category: 'Logs' }])
  editor.sync()
  expect(events).toEqual(['ready', 'one:Logs:Logs'])
  receive({ kind: 'changed', version: 2, draft: { ...initial, text: '😀logs!?' } })
  expect(props.read().pastes[0]?.category).toBe('Logs')
  expect(props.read().text).toBe('😀logs!?')
  expect(loads).toHaveLength(1)
  editor.detach()
})

test('previews use only the live revision and expire on hide, typing and detach', async () => {
  const { editor, receive, events } = await fixture()
  receive({ kind: 'loaded', version: 1, draft: initial })
  editor.attach({ getBoundingClientRect: () => ({ left: 70, top: 10 }) } as HTMLDivElement)
  const hover = { kind: 'preview' as const, revision: 'one', version: 1, x: 23, y: 2 }
  receive({ ...hover, revision: 'missing' })
  receive({ ...hover, version: 0 })
  receive(hover)
  expect(editor.selection().start).toBe(6)
  receive({ kind: 'hidePreview', version: 1 })
  receive(hover)
  receive({ kind: 'changed', version: 2, draft: { ...initial, text: '😀logs!?' } })
  receive(hover)
  receive({ ...hover, version: 2 })
  editor.detach()
  receive({ ...hover, version: 2 })
  expect(events).toEqual([
    'ready',
    'logs:93:12',
    'hide',
    'logs:93:12',
    'hide',
    'logs:93:12',
    'hide',
    'detach',
  ])
})

test('a chip cut keeps native undo only after a successful copy while another chip remains', async () => {
  const { editor, props, receive, loads, events } = await fixture()
  const draft = {
    ...initial,
    text: '😀logs!info',
    pastes: [...initial.pastes, { start: 7, end: 11, revision: 'two' }],
  }
  props.change(draft.text, draft.pastes)
  receive({ kind: 'loaded', version: 1, draft: initial })
  receive({ kind: 'loaded', version: 2, draft })
  editor.attach({} as HTMLDivElement)
  const cut = { kind: 'cut' as const, version: 2, start: 2, end: 7 }
  receive(cut)
  expect(events).toEqual(['ready'])
  props.copyForCut = (selection) => {
    expect(selection).toEqual({ value: draft.text, pastes: draft.pastes, start: 2, end: 7 })
    return true
  }
  receive(cut)
  expect(events).toEqual(['ready', 'cut-2-2-7'])
  receive({
    kind: 'changed',
    version: 3,
    draft: {
      text: '😀info',
      pastes: [{ start: 2, end: 6, revision: 'two' }],
      start: 2,
      end: 2,
    },
  })
  receive(cut)
  receive({ ...cut, version: 3, end: 6 })
  expect(events).toEqual(['ready', 'cut-2-2-7', 'cmd-x'])
  expect(loads).toHaveLength(2)
  editor.detach()
})

test('native paste classifies only an accepted fold and leaves the final-chip handoff to the textarea', async () => {
  const { editor, props, receive, loads, events } = await fixture()
  receive({ kind: 'loaded', version: 1, draft: initial })
  editor.attach({} as HTMLDivElement)
  const paste = { kind: 'paste' as const, version: 1, start: 2, end: 6 }
  props.paste = (insert) => {
    expect(insert('plain')).toBe(false)
  }
  receive(paste)
  expect(events).toEqual(['ready'])
  const text = 'line\n'.repeat(20)
  props.paste = (insert) => {
    expect(insert(text, true)).toBe(true)
  }
  receive(paste)
  expect(events).toHaveLength(2)
  const command = JSON.parse(events[1])
  const revision = command.pastes[0].revision
  expect(command).toEqual({
    version: 1,
    start: 2,
    end: 6,
    text,
    pastes: [{ start: 0, end: text.length, revision }],
  })
  expect(revision).not.toBe('one')
  const end = text.length + 2
  const draft = { text: '😀' + text + '!', start: end, end, pastes: [{ start: 2, end, revision }] }
  receive({ kind: 'changed', version: 2, draft })
  expect(props.read().text).toBe(draft.text)
  expect(events.at(-1)).toBe('classify-' + revision)
  receive({ kind: 'changed', version: 3, draft: initial })
  receive({ kind: 'changed', version: 4, draft })
  expect(events).toHaveLength(3)
  expect(loads).toHaveLength(1)
  editor.detach()
})

test('editing a chip classifies only its accepted replacement without reloading the draft', async () => {
  const { editor, props, receive, events, loads } = await fixture()
  props.editPaste = () => {}
  receive({ kind: 'loaded', version: 1, draft: initial })
  editor.attach({} as HTMLDivElement)
  const source = { revision: 'one', text: 'logs' }
  const edit = replaceInlinePaste(initial.text, initial.pastes, source, 'a\nb')!
  const revision = edit.pastes[0]!.revision
  expect(editor.replacePaste(source, edit)).toBe(true)
  expect(events).toHaveLength(2)
  expect(JSON.parse(events[1]!)).toEqual({
    version: 1,
    revision: 'one',
    text: 'a\nb',
    nextRevision: revision,
    label: 'Pasted text (2 lines)',
  })
  receive({
    kind: 'changed',
    version: 2,
    draft: {
      text: edit.value,
      pastes: edit.pastes,
      start: edit.cursor,
      end: edit.cursor,
    },
  })
  expect(events[2]).toBe('classify-' + revision)
  expect(loads).toHaveLength(1)
  const remove = replaceInlinePaste(edit.value, edit.pastes, { revision, text: 'a\nb' }, ' ')!
  expect(editor.replacePaste({ revision, text: 'a\nb' }, remove)).toBe(false)
  expect(editor.replacePaste(source, edit)).toBe(true)
  expect(events).toHaveLength(3)
  editor.detach()
})

test('deleting one of two chips targets only that revision and ignores a replaced draft', async () => {
  const { editor, props, receive, events } = await fixture()
  props.editPaste = () => {}
  const draft = {
    ...initial,
    text: '😀logs!info',
    pastes: [...initial.pastes, { start: 7, end: 11, revision: 'two' }],
  }
  props.change(draft.text, draft.pastes)
  receive({ kind: 'loaded', version: 1, draft })
  editor.attach({} as HTMLDivElement)
  const source = { revision: 'one', text: 'logs' }
  const edit = replaceInlinePaste(draft.text, draft.pastes, source, '')!
  expect(editor.replacePaste(source, edit)).toBe(true)
  expect(JSON.parse(events[1]!)).toEqual({ version: 1, revision: 'one', text: '' })
  props.change(initial.text, initial.pastes)
  expect(editor.replacePaste(source, edit)).toBe(true)
  expect(events).toHaveLength(2)
  editor.detach()
})

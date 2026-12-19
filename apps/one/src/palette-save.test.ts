import { expect, test } from 'bun:test'
import {
  draftCommands,
  registerSaveComposer,
  registerSavePreview,
  routeSaveShortcut,
} from './palette-save'

test('focused composer takes priority over a visible file, even when empty', () => {
  const actions: string[] = []
  let focused = true
  let populated = true
  const unregister = registerSaveComposer({
    focused: () => focused,
    saveIfPopulated: () => {
      if (populated) actions.push('draft')
      return populated
    },
  })
  const close = registerSavePreview(() => actions.push('file'))
  const press = () => routeSaveShortcut(() => actions.push('sync'))
  try {
    press()
    populated = false
    press()
    focused = false
    press()
    close()
    press()
    expect(actions).toEqual(['draft', 'sync', 'file', 'sync'])
  } finally {
    unregister()
    close()
  }
})
test('overlapping editors cannot save the wrong file or open sync', () => {
  const actions: string[] = []
  const a = registerSavePreview(() => actions.push('a'))
  const b = registerSavePreview(() => actions.push('b'))
  try {
    routeSaveShortcut(() => actions.push('sync'))
    a()
    routeSaveShortcut(() => actions.push('sync'))
    expect(actions).toEqual(['b'])
  } finally {
    a()
    b()
  }
})

test('palette draft actions only run for the original unambiguous composer', () => {
  const actions: string[] = []
  const owner = {
    focused: () => false,
    saveIfPopulated: () => {
      actions.push('create')
      return true
    },
    viewDrafts: () => actions.push('view'),
  }
  const close = registerSaveComposer(owner)
  const commands = draftCommands()
  try {
    commands?.create()
    commands?.view()
    const second = registerSaveComposer({ ...owner })
    try {
      expect(draftCommands()).toBeNull()
      commands?.create()
    } finally {
      second()
    }
  } finally {
    close()
  }
  commands?.view()
  expect(actions).toEqual(['create', 'view'])
})

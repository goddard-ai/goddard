import { expect, test } from 'bun:test'
import { registerSaveComposer, registerSavePreview, routeSaveShortcut } from './palette-save'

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

import { expect, test } from 'bun:test'
import { canDoubleCheck, doubleCheckKeys, doubleCheckPrompt } from './double-check'
import { newTask } from './new-task'
import { newSideChat } from './side-chat'
import { fileFindShortcuts } from './file-find-shortcut'

test('Double check requires a started parent, including unloaded catalog rows and goal notices', () => {
  const draft = newTask('project')
  const parent = { ...draft, detail_loaded: false }
  expect(canDoubleCheck()).toBe(false)
  expect(canDoubleCheck(draft)).toBe(false)
  expect(canDoubleCheck(parent)).toBe(true)
  expect(
    canDoubleCheck({
      ...draft,
      messages: [
        {
          id: 'notice',
          role: 'system',
          content: 'Set goal: test',
          turn_id: null,
          created_at: 0,
          streaming: false,
        },
      ],
    }),
  ).toBe(true)
  expect(canDoubleCheck({ ...parent, archived_at: 1 })).toBe(false)
  expect(canDoubleCheck({ ...newSideChat(parent), detail_loaded: false })).toBe(false)
})

test('Double check uses the Rust challenge verbatim', async () => {
  const source = await Bun.file(new URL('../../../src/app/composer.rs', import.meta.url)).text()
  expect(source).toContain(
    'const DOUBLE_CHECK_PROMPT: &str = ' + JSON.stringify(doubleCheckPrompt) + ';',
  )
})

test('Double check respects the physical Option key, file Find and saved composer bindings', () => {
  const event = {
    key: 'ç',
    code: 'KeyC',
    metaKey: true,
    altKey: true,
    ctrlKey: false,
    shiftKey: false,
  } as KeyboardEvent
  const keys = doubleCheckKeys()
  expect(keys.match(event, 'task')).toBe('focus')
  expect(keys.hint).toBe('⌥⌘C')
  expect(fileFindShortcuts().match(event, 'query')).toBe('case')
  const custom = (operation: string) =>
    doubleCheckKeys(
      new TextEncoder().encode(
        JSON.stringify({
          overrides: [
            {
              command_id: 'composer.double_check',
              context: 'ComposerExists && !Terminal',
              operation,
              sequence: operation === 'replace' ? [['cmd', 'g']] : undefined,
            },
          ],
        }),
      ).buffer,
    )
  expect(custom('replace').match(event, 'task')).toBeUndefined()
  expect(custom('replace').match({ ...event, key: 'g', altKey: false }, 'task')).toBe('focus')
  expect(custom('unbind').hint).toBeUndefined()
})

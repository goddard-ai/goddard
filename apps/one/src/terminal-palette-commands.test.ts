import { expect, test } from 'bun:test'
import { terminalPaletteCommands } from './terminal-palette-commands'
import { terminalShortcuts } from './terminal-shortcuts'

test('split commands stay available outside terminal focus and display desktop bindings', () => {
  const directions: boolean[] = []
  const commands = terminalPaletteCommands('ja', terminalShortcuts(), undefined, (down) =>
    directions.push(down),
  )
  expect(commands.map((item) => [item.label, item.hint])).toEqual([
    ['ターミナルを右に分割', '⌥⌘D'],
    ['ターミナルを下に分割', undefined],
  ])
  for (const command of commands) command.run()
  expect(directions).toEqual([false, true])
})

test('the focused pane owns both splits, scrollback and all three checkout actions', () => {
  const calls: string[] = []
  const bytes = new TextEncoder().encode(
    JSON.stringify({
      schema_version: 1,
      overrides: [
        { command_id: 'terminal.split', operation: 'unbind' },
        {
          command_id: 'terminal.split_down',
          operation: 'add',
          sequence: [
            ['ctrl', 'x'],
            ['cmd', 'd'],
          ],
        },
      ],
    }),
  )
  const commands = terminalPaletteCommands(
    'zh-CN',
    terminalShortcuts(bytes.buffer as ArrayBuffer),
    {
      restoreFocus: () => calls.push('focus'),
      split: (down) => calls.push(down ? 'down' : 'right'),
      copyScrollback: () => calls.push('copy'),
      navigate: (target) => calls.push(target),
    },
    () => calls.push('wrong surface'),
  )
  expect(commands[0]?.hint).toBeUndefined()
  expect(commands[1]?.hint).toBe('⌃X ⌘D')
  expect(commands[2]?.label).toBe('终端：复制滚动缓冲区')
  expect(commands.find((item) => item.id === 'terminal-previous')?.label).toBe(
    '终端：前往上一个工作树',
  )
  for (const command of commands) command.run()
  expect(calls).toEqual(['right', 'down', 'copy', 'primary', 'previous', 'default'])
})

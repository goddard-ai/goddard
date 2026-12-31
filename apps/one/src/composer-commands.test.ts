import { expect, test } from 'bun:test'
import type { SlashCommand } from '@waku/client'
import {
  commandKey,
  commandMatches,
  commandTrigger,
  insertCommand,
  mergeCommands,
  managedCommands,
} from './composer-commands'
import { hasCompactPath } from './compact-context'

function builtin(name: string): SlashCommand {
  return { name, scope: 'Builtin', description: '', template: null, argument_hint: null }
}

test('replace only the slash token before the caret on the current line', () => {
  const prefix = '🪴 notes\n'
  const text = prefix + '/rv後\nmore'
  const trigger = commandTrigger(text, prefix.length + 3)!
  expect(trigger.query).toBe('rv')
  expect(insertCommand(text, trigger, 'review')).toEqual({
    text: prefix + '/review 後\nmore',
    cursor: prefix.length + 8,
  })
  for (const value of ['x/y', ' /review', '/review args', '/review\t', '/review\n'])
    expect(commandTrigger(value, value.length)).toBeNull()
  expect(commandTrigger('/', 1)?.query).toBe('')
})

test('live descriptions fill gaps without replacing project templates or user commands', () => {
  const project: SlashCommand = {
    ...builtin('compact'),
    scope: 'Project',
    template: 'instructions',
  }
  const user: SlashCommand = { ...builtin('review'), scope: 'User', description: 'mine' }
  const commands = mergeCommands(
    [user, project],
    [
      { name: 'review', description: 'other' },
      { name: 'compact', description: 'summary' },
      { name: 'init', description: 'setup' },
    ],
  )
  expect(commands).toEqual([
    { ...builtin('init'), description: 'setup' },
    { ...project, description: 'summary' },
    user,
  ])
  expect(hasCompactPath(commands)).toBe(false)
})

test('match names, limit rows and only offer incognito for drafts', () => {
  const commands = ['review', 'rv', 'incognito'].map(builtin)
  expect(commandMatches(commands, 'RV', false).map((c) => c.name)).toEqual(['rv', 'review'])
  expect(commandMatches(commands, 'inc', false)).toEqual([])
  expect(commandMatches(commands, 'inc', true)).toEqual([commands[2]!])
  expect(
    commandMatches(
      Array.from({ length: 70 }, (_, i) => builtin(String(i))),
      '',
      true,
    ),
  ).toHaveLength(64)
})

test('wrap both directions and only intercept Escape while loading', () => {
  expect(commandKey('ArrowDown', 2, 3)).toBe(0)
  expect(commandKey('ArrowUp', 0, 3)).toBe(2)
  expect(commandKey('Escape', 0, 0)).toBe('dismiss')
  for (const key of ['Enter', 'Tab']) {
    expect(commandKey(key, 0, 0)).toBeNull()
    expect(commandKey(key, 0, 1)).toBe('accept')
  }
})

test('managed commands replace provider names and need no project discovery', () => {
  const reported = [builtin('clear'), builtin('counsel'), builtin('help')]
  expect(
    managedCommands(reported, 'Reset', 'Discuss').map(({ name, scope, description }) => [
      name,
      scope,
      description,
    ]),
  ).toEqual([
    ['clear', 'Waku', 'Reset'],
    ['counsel', 'Waku', 'Discuss'],
    ['help', 'Builtin', ''],
  ])
  expect(managedCommands([], 'Reset').map((c) => c.name)).toEqual(['clear'])
  expect(reported[0]!.scope).toBe('Builtin')
  expect(insertCommand('/cl', { start: 0, end: 3, query: 'cl' }, 'clear').text).toBe('/clear ')
})

test('side chat command menus exclude commands reserved for the main composer', () => {
  const commands = ['side', 'incognito', 'land', 'resume', 'goal', 'compact', 'rename', 'fast'].map(
    builtin,
  )
  expect(commandMatches(commands, '', true, true).map((item) => item.name)).toEqual([
    'goal',
    'compact',
    'rename',
    'fast',
  ])
  expect(commandMatches(commands, '', true)).toEqual(commands)
})

import { expect, test } from 'bun:test'
import {
  releasesTaskSwitch,
  taskNavigationMatcher,
  taskNavigationProfile,
} from './task-navigation-shortcuts'

function keys(...overrides: unknown[]) {
  const file = new TextEncoder().encode(JSON.stringify({ schema_version: 1, overrides }))
    .buffer as ArrayBuffer
  return taskNavigationMatcher(taskNavigationProfile(file))
}
function key(key: string, ctrlKey = false, shiftKey = false, metaKey = false) {
  return { key, ctrlKey, shiftKey, metaKey, altKey: false }
}
const cmd = (name: string) => key(name, false, false, true)

test('task cycling keeps the Control modifier through repeats, modal movement, commit and cancel', () => {
  const { match } = keys()
  expect(match(key('Tab', true), 'workspace')).toBe('forward')
  expect(match(key('Tab', true, true), 'switcher')).toBe('backward')
  expect(match({ ...key('Tab', true), repeat: true }, 'switcher')).toBe('forward')
  expect(match(key('Tab'), 'workspace')).toBeNull()
  for (const [name, action] of Object.entries({
    ArrowLeft: 'backward',
    ArrowUp: 'backward',
    ArrowDown: 'forward',
    ArrowRight: 'forward',
    Home: 'first',
    End: 'last',
    Enter: 'confirm',
    Escape: 'cancel',
  })) {
    expect(match(key(name), 'workspace')).toBeNull()
    expect(match(key(name), 'switcher')).toBe(action)
    expect(match(key(name, true), 'switcher')).toBe(action)
    expect(match(key(name, true, true), 'switcher')).toBe(action)
  }
  expect(releasesTaskSwitch(key('Tab'))).toBe(false)
  expect(releasesTaskSwitch(key('Shift', true))).toBe(false)
  expect(releasesTaskSwitch(key('Control'))).toBe(true)
  expect(releasesTaskSwitch(key('Meta'))).toBe(true)
})

test('catalog contexts distinguish opening the switcher, moving inside it and cancellation', () => {
  const { match } = keys(
    {
      command_id: 'switcher.task_forward',
      operation: 'replace',
      context: 'Workspace',
      sequence: [['ctrl', 'j']],
    },
    { command_id: 'switcher.task_backward', operation: 'unbind', context: 'TaskSwitcher' },
    { command_id: 'switcher.task_cancel', operation: 'unbind', context: 'Workspace' },
    {
      command_id: 'switcher.task_first',
      operation: 'add',
      context: 'TaskSwitcher',
      sequence: [['ctrl', 'u']],
    },
    {
      command_id: 'switcher.task_confirm',
      operation: 'replace',
      context: 'TaskSwitcher',
      sequence: [['ctrl', 'y']],
    },
  )
  expect(match(key('Tab', true), 'workspace')).toBeNull()
  expect(match(key('j', true), 'workspace')).toBe('forward')
  expect(match(key('j', true), 'switcher')).toBe('forward')
  expect(match(key('ArrowRight', true), 'switcher')).toBe('forward')
  expect(match(key('ArrowUp', true), 'switcher')).toBeNull()
  expect(match(key('Tab', true, true), 'switcher')).toBe('backward')
  expect(match(key('Escape', true), 'switcher')).toBeNull()
  expect(match(key('Escape', true, true), 'switcher')).toBeNull()
  expect(match(key('Escape'), 'switcher')).toBe('cancel')
  expect(match(key('u', true), 'workspace')).toBeNull()
  expect(match(key('u', true), 'switcher')).toBe('first')
  expect(match(key('Enter', true), 'switcher')).toBeNull()
  expect(match(key('y', true), 'switcher')).toBe('confirm')
})

test('sidebar positions and history use their desktop defaults only on eligible surfaces', () => {
  const { match } = keys()
  for (let i = 1; i <= 9; i++) {
    expect(match(cmd(String(i)), 'workspace')).toBe('sidebar.' + i)
    expect(match(cmd(String(i)), 'sidebar')).toBe('sidebar.' + i)
    expect(match(cmd(String(i)), 'cycle')).toBeNull()
    expect(match(cmd(String(i)), 'switcher')).toBeNull()
  }
  expect(match(cmd('['), 'workspace')).toBe('back')
  expect(match(cmd(']'), 'workspace')).toBe('next')
  expect(match(cmd('['), 'sidebar')).toBeNull()
  expect(match({ ...cmd(']'), repeat: true }, 'workspace')).toBe('prefix')
  expect(match({ ...cmd('1'), isComposing: true }, 'workspace')).toBeNull()
  expect(match({ ...cmd('1'), defaultPrevented: true }, 'workspace')).toBeNull()
  expect(match(key('Tab', true), 'cycle')).toBe('forward')
})

test('shared prefixes resolve across navigation commands and reset at context changes, blur and timeout', () => {
  const { match, reset } = keys(
    {
      command_id: 'workspace.navigate_back',
      operation: 'replace',
      context: 'Workspace',
      sequence: [['cmd', 'g'], ['b']],
    },
    { command_id: 'sidebar.task.2', operation: 'replace', sequence: [['cmd', 'g'], ['2']] },
    { command_id: 'switcher.task_forward', operation: 'add', sequence: [['cmd', 'g'], ['t']] },
    { command_id: 'sidebar.task.3', operation: 'unbind' },
    { command_id: 'workspace.navigate_forward', operation: 'unbind', platforms: ['linux'] },
  )
  expect(match(cmd('['), 'workspace')).toBeNull()
  expect(match(cmd(']'), 'workspace')).toBe('next')
  expect(match(cmd('2'), 'workspace')).toBeNull()
  expect(match(cmd('3'), 'workspace')).toBeNull()
  for (const [name, action] of Object.entries({ b: 'back', '2': 'sidebar.2', t: 'forward' })) {
    expect(match(cmd('g'), 'workspace', 0)).toBe('prefix')
    expect(match(key(name), 'workspace', 999)).toBe(action)
  }
  expect(match(cmd('g'), 'workspace', 0)).toBe('prefix')
  expect(match(key('b'), 'workspace', 1000)).toBeNull()
  expect(match(cmd('g'), 'workspace')).toBe('prefix')
  expect(match(key('2'), 'sidebar')).toBeNull()
  expect(match(cmd('g'), 'workspace')).toBe('prefix')
  reset()
  expect(match(key('t'), 'workspace')).toBeNull()
})

test('conflicting bindings never dispatch a task or select a sidebar position', () => {
  const { match } = keys({
    command_id: 'sidebar.task.1',
    operation: 'add',
    sequence: [['ctrl', 'tab']],
  })
  expect(match(key('Tab', true), 'workspace')).toBe('prefix')
  expect(match({ ...key('Tab', true), repeat: true }, 'workspace')).toBe('prefix')
})

test('explicit held-Control commands take priority over bare arrow aliases, including prefixes', () => {
  const { match } = keys(
    {
      command_id: 'switcher.task_last',
      operation: 'add',
      context: 'TaskSwitcher',
      sequence: [['ctrl', 'down']],
    },
    {
      command_id: 'switcher.task_first',
      operation: 'add',
      context: 'TaskSwitcher',
      sequence: [
        ['ctrl', 'up'],
        ['ctrl', 'u'],
      ],
    },
  )
  expect(match(key('ArrowDown', true), 'switcher')).toBe('last')
  expect(match(key('ArrowDown'), 'switcher')).toBe('forward')
  expect(match(key('ArrowUp', true), 'switcher')).toBe('prefix')
  expect(match(key('u', true), 'switcher')).toBe('first')
  expect(match(key('ArrowUp'), 'switcher')).toBe('backward')
})

test('workspace attention and task edits respect Option characters, repeat suppression and overlays', () => {
  const { match } = keys()
  const commands = [
    [cmd('d'), 'latest-unseen'],
    [{ ...cmd('D'), shiftKey: true }, 'park'],
    [{ ...cmd('¨'), code: 'KeyU', altKey: true }, 'unread'],
    [{ ...cmd('π'), code: 'KeyP', altKey: true }, 'pin'],
    [{ ...cmd('A'), shiftKey: true }, 'archive'],
  ] as const
  for (const [event, action] of commands) {
    expect(match(event, 'workspace')).toBe(action)
    expect(match({ ...event, repeat: true }, 'workspace')).toBe('prefix')
    expect(match({ ...event, isComposing: true }, 'workspace')).toBeNull()
    for (const surface of ['sidebar', 'switcher', 'cycle'] as const)
      expect(match(event, surface)).toBeNull()
  }
  expect(match({ ...cmd('π'), code: 'KeyP', altKey: true, shiftKey: true }, 'workspace')).toBeNull()
})

test('attention, archive and pin overrides can share a prefix without dispatching after a task change', () => {
  const { match, reset } = keys(
    {
      command_id: 'workspace.latest_unseen',
      operation: 'replace',
      context: 'Workspace',
      sequence: [['ctrl', 'j']],
    },
    { command_id: 'workspace.mark_unread_next', operation: 'unbind' },
    {
      command_id: 'workspace.mark_unread',
      operation: 'add',
      context: 'Workspace',
      sequence: [['cmd', 'g'], ['u']],
    },
    { command_id: 'workspace.pin_task', operation: 'replace', sequence: [['cmd', 'g'], ['p']] },
    { command_id: 'workspace.archive_task', operation: 'replace', sequence: [['cmd', 'g'], ['a']] },
  )
  expect(match(cmd('d'), 'workspace')).toBeNull()
  expect(match({ ...cmd('D'), shiftKey: true }, 'workspace')).toBeNull()
  expect(match({ ...cmd('A'), shiftKey: true }, 'workspace')).toBeNull()
  expect(match({ ...cmd('π'), altKey: true, code: 'KeyP' }, 'workspace')).toBeNull()
  expect(match({ ...cmd('¨'), altKey: true, code: 'KeyU' }, 'workspace')).toBe('unread')
  expect(match(key('j', true), 'workspace')).toBe('latest-unseen')
  for (const [name, action] of Object.entries({ p: 'pin', u: 'unread', a: 'archive' })) {
    expect(match(cmd('g'), 'workspace')).toBe('prefix')
    reset()
    expect(match(key(name), 'workspace')).toBeNull()
    expect(match(cmd('g'), 'workspace')).toBe('prefix')
    expect(match(key(name), 'workspace')).toBe(action)
  }
})

test('an archive binding cannot silently shadow a navigation command', () => {
  const { match } = keys({
    command_id: 'workspace.archive_task',
    operation: 'add',
    sequence: [['secondary', '1']],
  })
  expect(match(cmd('1'), 'workspace')).toBe('prefix')
})

test('settings history honors remaps without triggering task shortcuts', () => {
  const { match } = keys({
    command_id: 'workspace.navigate_back', operation: 'replace', context: 'Workspace',
    sequence: [['cmd', 'g'], ['b']],
  })
  expect(match(cmd('1'), 'history')).toBeNull()
  expect(match(cmd('['), 'history')).toBeNull()
  expect(match(cmd(']'), 'history')).toBe('next')
  expect(match(cmd('g'), 'history')).toBe('prefix')
  expect(match(key('b'), 'history')).toBe('back')
})

import { availableBindings } from './terminal-shortcuts'
import { terminalCloseTarget } from './terminal-dock-shortcuts'
import { expect, test } from 'bun:test'
import {
  terminalFindMatcher,
  terminalGridBindings,
  terminalGridMatcher,
} from './terminal-find-shortcuts'
import { terminalHtmlWithFont } from './terminal-font'

const plain = { key: 'Enter', metaKey: false, ctrlKey: false, altKey: false, shiftKey: false }
const find = { ...plain, metaKey: true, key: 'f' }
const next = { ...find, key: 'g' }
const escape = { ...plain, key: 'Escape' }
function profile(...overrides: unknown[]) {
  return new TextEncoder().encode(JSON.stringify({ overrides })).buffer
}

test('terminal grid leaves shell controls, Enter and Escape alone even while highlighting results', () => {
  const grid = terminalGridMatcher(terminalGridBindings())
  for (const active of [true, false]) {
    for (const event of [
      plain,
      escape,
      { ...plain, shiftKey: true },
      ...['f', 'g', 'c', 'v'].map((key) => ({ ...plain, key, ctrlKey: true })),
    ])
      expect(grid.match(event, active)).toBeNull()
    expect(grid.match(find, active)).toBe('find')
    expect(grid.match({ ...find, key: 't' }, active)).toBe('new')
    expect(grid.match({ ...find, key: 'd', altKey: true }, active)).toBe('split')
  }
  expect(grid.match(next, false)).toBeNull()
  expect(grid.match(next, true)).toBe('find-next')
  expect(grid.match({ ...next, repeat: true, shiftKey: true }, true)).toBe('find-previous')
  expect(grid.match({ ...next, isComposing: true }, true)).toBeNull()
  expect(grid.match({ ...next, defaultPrevented: true }, true)).toBeNull()
})

test('terminal Find keeps button activation distinct from input navigation', () => {
  const bar = terminalFindMatcher()
  expect(bar.match(plain, false)).toBeNull()
  expect(bar.match(plain, true)).toBe('find-next')
  expect(bar.match({ ...plain, shiftKey: true }, true)).toBe('find-previous')
  expect(bar.match({ ...plain, ctrlKey: true }, true)).toBeNull()
  expect(bar.match({ ...plain, isComposing: true }, true)).toBeNull()
  for (const editing of [true, false]) {
    expect(bar.match(find, editing)).toBe('find')
    expect(bar.match(next, editing)).toBe('find-next')
    expect(bar.match({ ...next, shiftKey: true }, editing)).toBe('find-previous')
    expect(bar.match(escape, editing)).toBe('close')
  }
})

test('WebKit receives only applicable shortcuts, escaping overrides and cancelling partial chords on blur', () => {
  const bytes = profile(
    { command_id: 'find.open', operation: 'unbind' },
    {
      command_id: 'find.open',
      operation: 'add',
      context: 'Terminal',
      sequence: [
        ['secondary', 'u'],
        ['secondary', 'o'],
      ],
    },
    {
      command_id: 'find.next',
      operation: 'add',
      context: 'Workspace',
      sequence: [['secondary', '</script>$&']],
    },
    {
      command_id: 'find.close',
      operation: 'replace',
      context: 'TerminalFind > TextInput',
      sequence: [['ctrl', 'x']],
    },
  )
  const html = terminalHtmlWithFont(
    '<script type="module">start()</script>',
    { family: null, size: 13 },
    undefined,
    terminalGridBindings(bytes),
  )
  expect(html).not.toContain('</script>$&')
  const grid = terminalGridMatcher(
    JSON.parse(html.split('window.terminalShortcuts=')[1]!.split(';start()')[0]!),
  )
  const start = { ...find, key: 'u' }
  const end = { ...find, key: 'o' }
  expect(grid.match(find, false)).toBeNull()
  expect(grid.match(start, false)).toBe('prefix')
  grid.reset()
  expect(grid.match(end, false)).toBe('newProject')
  expect(grid.match(start, false)).toBe('prefix')
  expect(grid.match(end, false)).toBe('find')
  const close = { ...plain, key: 'x', ctrlKey: true }
  expect(grid.match(close, true)).toBeNull()
  const bar = terminalFindMatcher(bytes)
  expect(bar.match(close, true)).toBe('close')
  expect(bar.match(escape, true)).toBeNull()
  expect(bar.match(escape, false)).toBe('close')
  expect(bar.match(start, true)).toBeNull()
})

test('File commands respect docked overrides, global chords and PTY focus changes', () => {
  const bytes = profile(
    {
      command_id: 'app.new_task',
      context: 'DockedTerminal',
      operation: 'replace',
      sequence: [['cmd', 'y']],
    },
    { command_id: 'app.new_task', context: '', operation: 'unbind' },
    { command_id: 'app.new_task_in', operation: 'unbind' },
    { command_id: 'app.new_project', operation: 'replace', sequence: [['cmd', 'o'], ['p']] },
  )
  const grid = terminalGridMatcher(terminalGridBindings(bytes))
  const dockKey = { ...find, key: 'y' }
  expect(grid.match(dockKey, false, false)).toBeNull()
  expect(grid.match(dockKey, false, true)).toBe('newTask')
  expect(grid.match({ ...dockKey, repeat: true }, false, true)).toBe('prefix')
  expect(grid.match({ ...dockKey, isComposing: true }, false, true)).toBeNull()
  for (const dock of [false, true]) {
    expect(grid.match({ ...find, key: 'n' }, false, dock)).toBeNull()
    expect(grid.match({ ...find, key: 'n', shiftKey: true }, false, dock)).toBeNull()
    expect(grid.match({ ...find, key: 'o' }, false, dock)).toBe('prefix')
    expect(grid.match({ ...plain, key: 'p' }, false, !dock)).toBeNull()
    expect(grid.match({ ...find, key: 'o' }, false, dock)).toBe('prefix')
    expect(grid.match({ ...plain, key: 'p' }, false, dock)).toBe('newProject')
  }
})

test('terminal shortcuts retain the task switcher when a server becomes available', () => {
  const bindings = terminalGridBindings()
  const scope = { inbox: false, projects: false, issue: false }
  const grid = terminalGridMatcher(availableBindings(bindings, scope))
  const server = { ...find, key: 'o', altKey: true }
  expect(grid.match(server, false)).toBeNull()
  expect(grid.match({ ...plain, key: 'Tab', ctrlKey: true }, false)).toBe('switch-forward')
  grid.updateBindings(availableBindings(bindings, { ...scope, server: true }))
  expect(grid.switching()).toBe(true)
  expect(grid.release({ key: 'Control', ctrlKey: false })).toBe(true)
  expect(grid.release({ key: 'Control', ctrlKey: false })).toBe(false)
  expect(grid.match(server, false)).toBe('openServer')
  grid.updateBindings(availableBindings(bindings, scope))
  expect(grid.match(server, false)).toBeNull()
})

test('a terminal chord survives unrelated command changes without changing its action', () => {
  const bindings = terminalGridBindings(profile(
    { command_id: 'app.new_project', operation: 'replace', sequence: [['cmd', 'y'], ['p'], ['n']] },
    { command_id: 'app.open_localhost', operation: 'replace', sequence: [['cmd', 'y'], ['s']] },
  ))
  const scope = { inbox: false, projects: false, issue: false }
  const withoutServer = availableBindings(bindings, scope)
  const withServer = availableBindings(bindings, { ...scope, server: true })
  const start = { ...find, key: 'y' }
  for (const [docked, floating] of [[false, false], [true, false], [true, true]] as const) {
    const grid = terminalGridMatcher(withoutServer)
    const press = (key: string) => grid.match({ ...plain, key }, false, docked, floating)
    expect(grid.match(start, false, docked, floating)).toBe('prefix')
    grid.updateBindings(withServer)
    expect(press('p')).toBe('prefix')
    expect(grid.match({ ...plain, key: 'n', repeat: true }, false, docked, floating)).toBe('prefix')
    grid.updateBindings(withoutServer)
    expect(press('n')).toBe('newProject')

    expect(grid.match(start, false, docked, floating)).toBe('prefix')
    grid.updateBindings(withServer)
    expect(grid.match({ ...plain, key: 'p' }, true, docked, floating)).toBeNull()
    grid.updateBindings(withoutServer)

    expect(grid.match(start, false, docked, floating)).toBe('prefix')
    grid.updateBindings(withServer)
    expect(press('s')).toBeNull()
    expect(grid.match(start, false, docked, floating)).toBe('prefix')
    expect(press('s')).toBe('openServer')
    expect(grid.match(start, false, docked, floating)).toBe('prefix')
    grid.updateBindings(withoutServer)
    grid.updateBindings(withServer)
    expect(press('s')).toBeNull()
  }
})

test('only a docked terminal can return focus to a visible composer', () => {
  const key = { ...find, key: 'l' }
  const grid = terminalGridMatcher(terminalGridBindings())
  expect(grid.match(key, false, false)).toBeNull()
  expect(grid.match(key, false, true)).toBe('focusComposer')
  expect(grid.match({ ...key, repeat: true }, false, true)).toBe('prefix')
  expect(grid.match({ ...key, metaKey: false, ctrlKey: true }, false, true)).toBeNull()
  const bytes = profile(
    { command_id: 'workspace.focus_composer', context: '', operation: 'unbind' },
    {
      command_id: 'workspace.focus_composer',
      context: 'Terminal',
      operation: 'add',
      sequence: [
        ['cmd', 'y'],
        ['alt', 'p'],
      ],
    },
  )
  const bindings = terminalGridBindings(bytes)
  const custom = terminalGridMatcher(bindings)
  expect(custom.match(key, false, true)).toBeNull()
  expect(custom.match({ ...key, key: 'y' }, false, true)).toBe('prefix')
  custom.updateBindings([...bindings])
  expect(custom.match({ ...plain, key: 'π', code: 'KeyP', altKey: true }, false, true)).toBe(
    'focusComposer',
  )
})

test('terminal task navigation follows workspace bindings and leaves shell controls alone', () => {
  const grid = terminalGridMatcher(terminalGridBindings())
  for (const docked of [false, true]) {
    const match = (key: string, modifiers = {}) =>
      grid.match({ ...find, key, ...modifiers }, false, docked)
    expect(match('[')).toBe('back')
    expect(match(']')).toBe('next')
    expect(match('d')).toBe('latest-unseen')
    expect(match('D', { shiftKey: true })).toBe('park')
    expect(match('Dead', { altKey: true, code: 'KeyU' })).toBe('unread')
    expect(match('A', { shiftKey: true })).toBe('archive')
    expect(match('A', { shiftKey: true, repeat: true })).toBe('prefix')
    expect(match('1')).toBe('sidebar.1')
    expect(match('9')).toBe('sidebar.9')
    expect(match('0')).toBe('reset')
    expect(match('0', { metaKey: false })).toBeNull()
    expect(match('ArrowUp', { altKey: true })).toBeNull()
    expect(match('π', { altKey: true, code: 'KeyP' })).toBeNull()
    expect(match('d', { metaKey: false, ctrlKey: true })).toBeNull()
  }
})

test('terminal task chords honor remaps, scope changes and conflicting commands', () => {
  const bytes = profile(
    { command_id: 'workspace.latest_unseen', operation: 'unbind' },
    {
      command_id: 'workspace.mark_unread_next',
      operation: 'replace',
      sequence: [['cmd', 'y'], ['n']],
    },
    { command_id: 'workspace.archive_task', operation: 'replace', sequence: [['cmd', 'o']] },
  )
  const grid = terminalGridMatcher(terminalGridBindings(bytes))
  expect(grid.match({ ...find, key: 'd' }, false)).toBeNull()
  expect(grid.match({ ...find, key: 'o' }, false)).toBe('prefix')
  expect(grid.match({ ...find, key: 'y' }, false)).toBe('prefix')
  expect(grid.match({ ...plain, key: 'n' }, false, true)).toBeNull()
  expect(grid.match({ ...find, key: 'y' }, false, true)).toBe('prefix')
  expect(grid.match({ ...plain, key: 'n' }, false, true)).toBe('park')
})

test('fast terminal switching owns input only up to Control release, cancellation or blur', () => {
  const grid = terminalGridMatcher(terminalGridBindings())
  const tab = { ...plain, ctrlKey: true, key: 'Tab' }
  const release = { key: 'Control', ctrlKey: false }
  expect(grid.release(release)).toBe(false)
  expect(grid.match({ ...plain, key: 'ArrowDown' }, false)).toBeNull()
  expect(grid.match(tab, false)).toBe('switch-forward')
  expect(grid.match({ ...tab, repeat: true }, false)).toBe('switch-forward')
  expect(grid.release({ key: 'Shift', ctrlKey: true })).toBe(false)
  expect(grid.match({ ...tab, shiftKey: true }, false)).toBe('switch-backward')
  expect(grid.match({ ...tab, key: 'Home' }, false)).toBe('switch-first')
  expect(grid.match({ ...find, key: 'd' }, false)).toBe('prefix')
  expect(grid.release(release)).toBe(true)
  expect(grid.release(release)).toBe(false)
  expect(grid.match(tab, true, true)).toBe('switch-forward')
  expect(grid.match({ ...tab, key: 'Escape' }, true, true)).toBe('switch-cancel')
  expect(grid.release(release)).toBe(false)
  expect(grid.match(tab, true, true)).toBe('switch-forward')
  grid.reset()
  expect(grid.release(release)).toBe(false)
  expect(grid.match(plain, false)).toBeNull()
})

test('serialized terminal switcher honors custom opening and modal chords', () => {
  const bytes = profile(
    {
      command_id: 'switcher.task_forward',
      operation: 'replace',
      context: 'Workspace',
      sequence: [['ctrl', 'y']],
    },
    {
      command_id: 'switcher.task_confirm',
      operation: 'replace',
      context: 'TaskSwitcher',
      sequence: [
        ['ctrl', 'k'],
        ['ctrl', 'j'],
      ],
    },
  )
  const grid = terminalGridMatcher(JSON.parse(JSON.stringify(terminalGridBindings(bytes))))
  const control = (key: string) => grid.match({ ...plain, key, ctrlKey: true }, false)
  expect(control('Tab')).toBeNull()
  expect(control('k')).toBeNull()
  expect(control('y')).toBe('switch-forward')
  expect(control('k')).toBe('prefix')
  expect(control('j')).toBe('switch-confirm')
  expect(grid.switching()).toBe(false)
})

test('a bare remap cannot lock terminal typing while there are no switchable tasks', () => {
  const bytes = profile({
    command_id: 'switcher.task_forward',
    operation: 'replace',
    context: 'Workspace',
    sequence: [['f8']],
  })
  const grid = terminalGridMatcher(terminalGridBindings(bytes))
  expect(grid.match({ ...plain, key: 'F8' }, false)).toBe('switch-forward')
  expect(grid.match({ ...plain, key: 'x' }, false)).toBeNull()
})

test('usage targets docked tasks, preserves shell Ctrl-U and supports saved terminal chords', () => {
  const grid = terminalGridMatcher(terminalGridBindings())
  const key = { ...find, key: 'u' }
  expect(grid.match(key, false)).toBeNull()
  expect(grid.match(key, false, true)).toBe('usage')
  expect(grid.match({ ...key, repeat: true }, false, true)).toBe('prefix')
  expect(grid.match({ ...plain, ctrlKey: true, key: 'u' }, false, true)).toBeNull()
  const bytes = profile(
    { command_id: 'app.usage_panel', operation: 'unbind' },
    {
      command_id: 'app.usage_panel',
      operation: 'add',
      context: 'Terminal',
      sequence: [['cmd', 'y'], ['u']],
    },
  )
  const custom = terminalGridMatcher(terminalGridBindings(bytes))
  expect(custom.match(key, false, true)).toBeNull()
  expect(custom.match({ ...find, key: 'y' }, false, true)).toBe('prefix')
  expect(custom.match({ ...plain, key: 'u' }, false, true)).toBe('usage')
})

test('model picker only opens from a docked task and uses the saved forward binding', () => {
  const grid = terminalGridMatcher(terminalGridBindings())
  const slash = { ...find, key: '/', code: 'Slash' }
  expect(grid.match(slash, false)).toBeNull()
  expect(grid.match(slash, false, true)).toBe('modelPicker')
  expect(grid.match({ ...slash, repeat: true }, false, true)).toBe('prefix')
  expect(grid.match({ ...slash, shiftKey: true }, false, true)).toBeNull()
  expect(grid.match({ ...plain, key: '/' }, false, true)).toBeNull()
  const bytes = profile({
    command_id: 'workspace.toggle_model_picker',
    operation: 'replace',
    sequence: [['alt', 'p']],
  })
  const custom = terminalGridMatcher(terminalGridBindings(bytes))
  expect(custom.match(slash, false, true)).toBeNull()
  expect(custom.match({ ...plain, key: 'π', code: 'KeyP', altKey: true }, false, true)).toBe(
    'modelPicker',
  )
})

test('only a docked access cycle commits on Command release, once', () => {
  const grid = terminalGridMatcher(terminalGridBindings())
  const period = { ...find, key: '.', code: 'Period' }
  const release = { key: 'Meta', metaKey: false }
  expect(grid.match(period, false)).toBeNull()
  expect(grid.match({ ...plain, key: '.' }, false, true)).toBeNull()
  expect(grid.match(period, false, true)).toBe('access-cycle')
  expect(grid.match({ ...period, repeat: true }, false, true)).toBe('prefix')
  expect(grid.match(period, false, true)).toBe('access-cycle')
  expect(grid.match({ ...find, key: 'ArrowUp' }, false, true)).toBe('access-up')
  expect(grid.releaseAccess({ key: 'Shift', metaKey: true })).toBe(false)
  expect(grid.releaseAccess(release)).toBe(true)
  expect(grid.releaseAccess(release)).toBe(false)
  expect(grid.match(period, false, true)).toBe('access-cycle')
  expect(grid.match(escape, false, true)).toBe('access-cancel')
  expect(grid.releaseAccess(release)).toBe(false)
  expect(grid.match({ ...period, key: '>', shiftKey: true }, false, true)).toBe('environment-open')
  expect(grid.releaseAccess(release)).toBe(false)
  expect(grid.match(period, false, true)).toBe('access-cycle')
  grid.reset()
  expect(grid.releaseAccess(release)).toBe(false)
})

test('terminal access remaps with no Command hold open without arming a change', () => {
  const bytes = profile({
    command_id: 'workspace.toggle_runtime_mode_picker',
    operation: 'replace',
    sequence: [['ctrl', 'y'], ['a']],
  })
  const grid = terminalGridMatcher(terminalGridBindings(bytes))
  expect(grid.match({ ...find, key: '.' }, false, true)).toBeNull()
  expect(grid.match({ ...plain, key: 'y', ctrlKey: true }, false, true)).toBe('prefix')
  expect(grid.match({ ...plain, key: 'a' }, false, true)).toBe('access-open')
  expect(grid.switching()).toBe(false)
})

test('floating terminal close and dismiss use dock bindings without claiming side or standalone keys', () => {
  const close = { ...find, key: 'w' }
  const grid = terminalGridMatcher(terminalGridBindings())
  for (const searching of [true, false]) {
    expect(grid.match(close, searching, true)).toBe('close-docked')
    expect(grid.match(escape, searching, true)).toBe('dismiss-docked')
    for (const event of [close, escape]) {
      const outside = event === close ? 'close' : null
      expect(grid.match(event, searching, false)).toBe(outside)
      expect(grid.match(event, searching, true, false)).toBe(outside)
      expect(grid.match({ ...event, repeat: true }, searching, true)).toBe('prefix')
      expect(grid.match({ ...event, isComposing: true }, searching, true)).toBeNull()
    }
  }
})

test('custom dock actions share prefixes, reset across surfaces and honor unbinding', () => {
  const close = {
    command_id: 'terminal.close_docked',
    context: 'DockedTerminal',
    operation: 'replace',
    sequence: [['cmd', 'y'], ['w']],
  }
  const dismiss = {
    command_id: 'terminal.dismiss_docked',
    context: 'DockedTerminal && !TerminalCommandBar && !Menu',
    operation: 'replace',
    sequence: [['cmd', 'y'], ['h']],
  }
  const grid = terminalGridMatcher(
    terminalGridBindings(
      profile(close, dismiss, { command_id: 'app.close_window', operation: 'unbind' }),
    ),
  )
  const first = { ...find, key: 'y' }
  const last = { ...plain, key: 'w' }
  expect(grid.match({ ...find, key: 'w' }, false, true)).toBeNull()
  expect(grid.match(escape, false, true)).toBeNull()
  expect(grid.match(first, false, true, false)).toBeNull()
  expect(grid.match(first, false, true)).toBe('prefix')
  expect(grid.match(last, false, true, false)).toBeNull()
  expect(grid.match(last, false, true)).toBeNull()
  expect(grid.match(first, false, true)).toBe('prefix')
  expect(grid.match(last, false, true)).toBe('close-docked')
  expect(grid.match(first, false, true)).toBe('prefix')
  expect(grid.match({ ...plain, key: 'h' }, false, true)).toBe('dismiss-docked')
  const unbound = terminalGridMatcher(
    terminalGridBindings(profile({ ...dismiss, operation: 'unbind' })),
  )
  expect(unbound.match(escape, false, true)).toBeNull()
  const ambiguous = terminalGridMatcher(
    terminalGridBindings(profile({ ...close, sequence: [['escape']] })),
  )
  expect(ambiguous.match(escape, false, true)).toBe('prefix')
})

test('a delayed close cannot change scope between a floating pane and a tab group', () => {
  expect(terminalCloseTarget('close-docked', true)).toBe('pane')
  expect(terminalCloseTarget('close-docked', false)).toBeNull()
  expect(terminalCloseTarget('close', true)).toBeNull()
  expect(terminalCloseTarget('close', false)).toBe('group')
})

test('global Close targets one floating pane even when dock Close is unbound', () => {
  const bytes = profile(
    { command_id: 'terminal.close_docked', operation: 'unbind' },
    { command_id: 'app.close_window', operation: 'replace', sequence: [['cmd', 'y'], ['w']] },
  )
  const grid = terminalGridMatcher(terminalGridBindings(bytes))
  for (const [docked, floating] of [
    [false, false],
    [true, false],
    [true, true],
  ] as const) {
    expect(grid.match({ ...find, key: 'w' }, false, docked, floating)).toBeNull()
    expect(grid.match({ ...find, key: 'y' }, false, docked, floating)).toBe('prefix')
    expect(grid.match({ ...plain, key: 'w' }, false, docked, floating)).toBe(
      floating ? 'close-docked' : 'close',
    )
  }
})

test('Inbox toggle follows the saved global shortcut in docked and standalone WebKit grids', () => {
  const toggle = { ...find, key: 'I', shiftKey: true }
  for (const docked of [true, false]) {
    const grid = terminalGridMatcher(JSON.parse(JSON.stringify(terminalGridBindings())))
    expect(grid.match(toggle, false, docked)).toBe('inbox')
    expect(grid.match({ ...toggle, isComposing: true }, false, docked)).toBeNull()
    const custom = terminalGridMatcher(terminalGridBindings(profile({
      command_id: 'app.inbox_page', operation: 'replace', sequence: [['ctrl', 'i']],
    })))
    expect(custom.match(toggle, false, docked)).toBeNull()
    expect(custom.match({ ...plain, key: 'i', ctrlKey: true }, false, docked)).toBe('inbox')
  }
})

test('disabled Inbox leaves a remapped Control-I available to the PTY', () => {
  const bindings = terminalGridBindings(profile({
    command_id: 'app.inbox_page', operation: 'replace', sequence: [['ctrl', 'i']],
  }))
  const tab = { ...plain, key: 'i', ctrlKey: true }
  expect(terminalGridMatcher(availableBindings(bindings, { inbox: false, projects: false, issue: false })).match(tab, false)).toBeNull()
  expect(terminalGridMatcher(availableBindings(bindings, { inbox: true, projects: false, issue: false })).match(tab, false)).toBe('inbox')
})

test('Projects and the last created issue are independently available to each terminal', () => {
  const projects = { ...find, key: 'P', shiftKey: true }
  const issue = { ...find, key: 'ˆ', code: 'KeyI', altKey: true }
  for (const docked of [true, false]) {
    for (const enabled of [true, false]) {
      const grid = terminalGridMatcher(availableBindings(terminalGridBindings(), {
        projects: enabled, issue: !enabled, inbox: true,
      }))
      expect(grid.match(projects, false, docked)).toBe(enabled ? 'toggleProjects' : null)
      expect(grid.match(issue, false, docked)).toBe(enabled ? null : 'viewIssue')
    }
  }
})

test('docked pickers capture quick cycles, arrows and the first release of either held modifier', () => {
  const grid = terminalGridMatcher(terminalGridBindings())
  const option = { key: 'Alt', altKey: false, metaKey: true }
  const command = { key: 'Meta', altKey: true, metaKey: false }
  for (const kind of ['branch', 'workspace']) {
    const key = { ...find, key: '˜', code: 'KeyN', altKey: true, shiftKey: kind === 'branch' }
    expect(grid.match(key, false)).toBeNull()
    for (const release of [option, command]) {
      expect(grid.match(key, false, true)).toBe(kind + '-cycle')
      expect(grid.switching()).toBeTrue()
      expect(grid.match({ ...key, repeat: true }, false, true)).toBe('prefix')
      expect(grid.match(key, false, true)).toBe(kind + '-cycle')
      expect(grid.match({ ...plain, key: 'ArrowUp' }, false, true)).toBe(kind + '-up')
      expect(grid.match({ ...plain, repeat: true }, false, true)).toBe('prefix')
      expect(grid.releasePicker({ ...option, key: 'Shift' })).toBeNull()
      expect(grid.releasePicker(release)).toBe(kind + '-release')
      expect(grid.releasePicker(release)).toBeNull()
      expect(grid.switching()).toBeFalse()
    }
    grid.match(key, false, true)
    expect(grid.match(escape, false, true)).toBe(kind + '-cancel')
    expect(grid.releasePicker(option)).toBeNull()
    grid.match(key, false, true)
    grid.reset()
    expect(grid.releasePicker(command)).toBeNull()
  }
})

test('a terminal picker remap without the hold opens without consuming future input', () => {
  const grid = terminalGridMatcher(terminalGridBindings(profile({
    command_id: 'workspace.toggle_branch_picker', operation: 'replace', sequence: [['ctrl', 'b']],
  })))
  const trigger = { ...plain, key: 'b', ctrlKey: true }
  expect(grid.match(trigger, false)).toBeNull()
  expect(grid.match(trigger, false, true, false)).toBe('branch-open')
  expect(grid.switching()).toBeFalse()
  expect(grid.match(plain, false, true)).toBeNull()
})

test('View now releases the localhost shortcut as soon as the restore toast closes', () => {
  const key = { ...find, key: 'ø', code: 'KeyO', altKey: true }
  for (const restored of [false, true]) {
    const grid = terminalGridMatcher(availableBindings(terminalGridBindings(), {
      projects: false, issue: false, inbox: false, restored,
    }))
    for (const docked of [true, false]) {
      expect(grid.match(key, false, docked)).toBe(restored ? 'viewRestored' : null)
      expect(grid.match({ ...key, shiftKey: true }, false, docked)).toBeNull()
    }
  }
})

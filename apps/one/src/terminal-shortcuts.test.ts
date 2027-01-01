import { closeBindings, closeMatcher } from './close-shortcuts'
import { expect, test } from 'bun:test'
import { terminalHtmlWithFont } from './terminal-font'
import {
  availableBindings,
  workspaceShortcutHint,
  terminalShortcutMatcher,
  terminalShortcuts,
  workspaceGitBindings,
} from './terminal-shortcuts'

function profile(...overrides: unknown[]) {
  return terminalShortcuts(
    new TextEncoder().encode(JSON.stringify({ schema_version: 1, overrides }))
      .buffer as ArrayBuffer,
  )
}

function shell(bindings: ReturnType<typeof terminalShortcuts>) {
  const matcher = terminalShortcutMatcher(bindings)
  return {
    reset: matcher.reset,
    match: (event: ReturnType<typeof cmd>) => matcher.match(event, true),
  }
}

function cmd(key: string) {
  return {
    key,
    code: 'Key' + key.toUpperCase(),
    metaKey: true,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    repeat: false,
    isComposing: false,
    defaultPrevented: false,
  }
}
const split = { ...cmd('∂'), code: 'KeyD', altKey: true }

test('terminal defaults leave shell keys alone and recognize Option-D on macOS', () => {
  const { match } = shell(terminalShortcuts())
  expect(match(cmd('t'))).toBe('new')
  expect(match({ ...cmd('t'), shiftKey: true })).toBe('cycle')
  expect(match(cmd('j'))).toBe('focus')
  expect(match(split)).toBe('split')
  expect(match({ ...split, shiftKey: true })).toBeNull()
  expect(match({ ...cmd('t'), metaKey: false })).toBeNull()
  expect(match({ ...cmd('d'), metaKey: false, ctrlKey: true })).toBeNull()
  expect(match({ ...cmd('t'), repeat: true })).toBe('prefix')
  expect(match({ ...split, isComposing: true })).toBeNull()
})

test('terminal overrides survive WebKit serialization and stay scoped to normal tasks', () => {
  const bindings = profile(
    { command_id: 'terminal.new', operation: 'replace', sequence: [['cmd', 'u']] },
    { command_id: 'terminal.new', operation: 'add', context: 'BossChat', sequence: [['cmd', 'b']] },
    { command_id: 'terminal.split', operation: 'unbind' },
    {
      command_id: 'terminal.split_down',
      operation: 'add',
      sequence: [['cmd', 'alt', 'shift', 'd']],
    },
    { command_id: 'workspace.focus_terminal', operation: 'unbind', context: '!BossChat' },
    { command_id: 'terminal.new', operation: 'add', sequence: [['cmd', '</script>$&']] },
  )
  const html = terminalHtmlWithFont(
    '<script type="module">start()</script>',
    { family: null, size: 13 },
    undefined,
    bindings,
  )
  expect(html).not.toContain('</script>$&')
  const serialized = html.split('window.terminalShortcuts=')[1]!.split(';start()')[0]!
  expect(JSON.parse(serialized)).toEqual(bindings)
  const { match } = shell(JSON.parse(serialized))
  expect(match(cmd('t'))).toBeNull()
  expect(match(cmd('b'))).toBe('sidebar')
  expect(match(cmd('j'))).toBeNull()
  expect(match(cmd('u'))).toBe('new')
  expect(match(split)).toBeNull()
  expect(match({ ...split, shiftKey: true })).toBe('split-down')
})

test('terminal chords cancel on blur or composition and conflicts never dispatch', () => {
  const { match, reset } = shell(
    profile(
      {
        command_id: 'terminal.split_down',
        operation: 'add',
        sequence: [
          ['ctrl', 'x'],
          ['cmd', 'd'],
        ],
      },
      { command_id: 'terminal.split', operation: 'add', sequence: [['cmd', 't']] },
    ),
  )
  const prefix = { ...cmd('x'), metaKey: false, ctrlKey: true }
  expect(match(cmd('t'))).toBe('prefix')
  expect(match(prefix)).toBe('prefix')
  reset()
  expect(match(cmd('d'))).toBeNull()
  match(prefix)
  expect(match({ ...cmd('d'), isComposing: true })).toBeNull()
  expect(match(cmd('d'))).toBeNull()
  match(prefix)
  expect(match(cmd('d'))).toBe('split-down')
})

test('maximize stays in terminal scope and cannot finish a chord after focus leaves', () => {
  const enter = { ...cmd('Enter'), shiftKey: true }
  const defaults = terminalShortcutMatcher(terminalShortcuts())
  expect(defaults.match(enter, false)).toBeNull()
  expect(defaults.match(enter, true)).toBe('maximize')
  expect(defaults.match({ ...enter, repeat: true }, true)).toBe('prefix')
  const custom = terminalShortcutMatcher(
    profile({
      command_id: 'terminal.maximize_restore',
      operation: 'replace',
      context: 'StandaloneTerminal || (RightPanel > Terminal)',
      sequence: [
        ['cmd', 'u'],
        ['cmd', 'm'],
      ],
    }),
  )
  expect(custom.match(enter, true)).toBeNull()
  expect(custom.match(cmd('u'), false)).toBeNull()
  expect(custom.match(cmd('u'), true)).toBe('prefix')
  expect(custom.match(cmd('m'), false)).toBeNull()
  expect(custom.match(cmd('m'), true)).toBeNull()
  expect(custom.match(cmd('u'), true)).toBe('prefix')
  expect(custom.match(cmd('m'), true)).toBe('maximize')
})

test('only the desktop workspace can dispatch push base, including saved replacements', () => {
  const enter = { ...cmd('Enter'), shiftKey: true }
  const defaults = terminalShortcutMatcher(terminalShortcuts(), workspaceGitBindings())
  expect(defaults.match(enter, true)).toBe('maximize')
  expect(defaults.match(enter, false)).toBe('push-base')
  expect(defaults.match({ ...enter, repeat: true }, false)).toBe('prefix')
  expect(defaults.match({ ...enter, isComposing: true }, false)).toBeNull()
  const saved = new TextEncoder().encode(
    JSON.stringify({
      overrides: [
        { command_id: 'workspace.push_base', operation: 'replace', sequence: [['cmd', 'u']] },
      ],
    }),
  ).buffer as ArrayBuffer
  const custom = terminalShortcutMatcher(terminalShortcuts(saved), workspaceGitBindings(saved))
  expect(custom.match(enter, false)).toBeNull()
  expect(custom.match(cmd('u'), true)).toBeNull()
  expect(custom.match(cmd('u'), false)).toBe('push-base')
})

function closeKeys(...overrides: unknown[]) {
  const bytes = new TextEncoder().encode(JSON.stringify({ schema_version: 1, overrides }))
  return closeMatcher(closeBindings('terminal', bytes.buffer as ArrayBuffer))
}

const enter = { ...cmd('Enter'), metaKey: false }
const escape = { ...cmd('Escape'), metaKey: false }

test('terminal close respects the focused Cancel button and consumes repeated or composing activation', () => {
  const keys = closeKeys()
  expect(keys.match(enter, false, false)).toBe('confirm')
  expect(keys.match(enter, false, true)).toBeNull()
  expect(keys.match({ ...enter, key: ' ' }, false, true)).toBeNull()
  expect(keys.match(escape, false, true)).toBe('dismiss')
  expect(keys.match({ ...enter, repeat: true }, false, false)).toBe('prefix')
  expect(keys.match(enter, true, false)).toBe('prefix')
  expect(keys.match({ ...enter, defaultPrevented: true }, false, false)).toBe('prefix')
})

test('terminal close honors remapping and resets partial confirmations between panes', () => {
  const overrides = [
    {
      command_id: 'dialog.terminal_close.confirm',
      context: 'TerminalCloseDialog',
      operation: 'replace',
      sequence: [
        ['cmd', 'k'],
        ['cmd', 'x'],
      ],
    },
    { command_id: 'dialog.terminal_close.dismiss', operation: 'replace', sequence: [['cmd', 'd']] },
  ]
  const first = closeKeys(...overrides)
  const next = closeKeys(...overrides)
  expect(first.match(enter, false, false)).toBe('prefix')
  expect(first.match(escape, false, false)).toBe('prefix')
  expect(first.match(cmd('d'), false, false)).toBe('dismiss')
  expect(first.match(cmd('k'), false, false)).toBe('prefix')
  expect(next.match(cmd('x'), false, false)).toBeNull()
  expect(first.match(cmd('x'), false, false)).toBe('confirm')
  first.match(cmd('k'), false, false)
  first.reset()
  expect(first.match(cmd('x'), false, false)).toBeNull()
})

test('unbound and conflicting Enter bindings cannot activate the destructive close button', () => {
  for (const override of [
    { command_id: 'dialog.terminal_close.confirm', operation: 'unbind' },
    { command_id: 'dialog.terminal_close.dismiss', operation: 'add', sequence: [['enter']] },
  ]) {
    expect(closeKeys(override).match(enter, false, false)).toBe('prefix')
  }
})

test('workspace and WebKit panel toggles recognize physical Option letters and ignore repeats', () => {
  const bindings = terminalShortcuts()
  expect(workspaceShortcutHint(bindings, 'right')).toBe('⌘⌥B')
  expect(workspaceShortcutHint(bindings, 'git')).toBe('⌘⌥G')
  expect(workspaceShortcutHint(bindings, 'sidebar')).toBe('⌘B')
  const { match } = terminalShortcutMatcher(bindings)
  for (const terminal of [false, true]) {
    const right = { ...cmd('∫'), code: 'KeyB', altKey: true }
    expect(match(right, terminal)).toBe('right')
    expect(match({ ...right, shiftKey: true }, terminal)).toBeNull()
    expect(match({ ...right, code: 'KeyG', key: '©' }, terminal)).toBe('git')
    expect(match(cmd('b'), terminal)).toBe('sidebar')
    expect(match({ ...right, repeat: true }, terminal)).toBe('prefix')
    expect(match({ ...right, isComposing: true }, terminal)).toBeNull()
  }
})

test('Git panel hints follow replacement chords and disappear for unbound controls', () => {
  const command_id = 'app.toggle_git_panel'
  const custom = profile({ command_id, operation: 'replace', sequence: [['cmd', 'u'], ['cmd', 'g']] })
  expect(workspaceShortcutHint(custom, 'git')).toBe('⌘U ⌘G')
  expect(workspaceShortcutHint(profile({ command_id, operation: 'unbind' }), 'git')).toBeUndefined()
})

test('workspace and WebKit use the same saved panel keys, hints and conflict rules', () => {
  const bindings = profile(
    { command_id: 'app.toggle_sidebar', operation: 'unbind', context: '' },
    {
      command_id: 'app.toggle_right_panel',
      operation: 'replace',
      sequence: [
        ['cmd', 'u'],
        ['cmd', 'p'],
      ],
    },
    { command_id: 'app.toggle_git_panel', operation: 'add', sequence: [['cmd', 'd']] },
    { command_id: 'app.toggle_git_panel', operation: 'add', sequence: [['cmd', 't']] },
  )
  expect(workspaceShortcutHint(bindings, 'sidebar')).toBeUndefined()
  expect(workspaceShortcutHint(bindings, 'right')).toBe('⌘U ⌘P')
  for (const terminal of [false, true]) {
    const matcher = terminalShortcutMatcher(JSON.parse(JSON.stringify(bindings)))
    expect(matcher.match(cmd('b'), terminal)).toBeNull()
    expect(matcher.match({ ...cmd('b'), altKey: true }, terminal)).toBeNull()
    expect(matcher.match(cmd('d'), terminal)).toBe('git')
    expect(matcher.match(cmd('t'), terminal)).toBe('prefix')
    expect(matcher.match(cmd('u'), terminal)).toBe('prefix')
    expect(matcher.match(cmd('p'), terminal)).toBe('right')
    matcher.match(cmd('u'), terminal)
    matcher.reset()
    expect(matcher.match(cmd('p'), terminal)).toBe('finder')
  }
})

test('palette and finder bindings follow overrides inside their own overlay and never leak panel keys', () => {
  const matcher = terminalShortcutMatcher(
    profile(
      { command_id: 'app.command_palette', operation: 'replace', sequence: [['cmd', 'o']] },
      {
        command_id: 'app.file_finder',
        operation: 'replace',
        sequence: [
          ['cmd', 'u'],
          ['cmd', 'f'],
        ],
      },
    ),
  )
  for (const terminal of [false, true]) {
    expect(matcher.match(cmd('k'), terminal)).toBeNull()
    expect(matcher.match(cmd('p'), terminal)).toBeNull()
    expect(matcher.match(cmd('o'), terminal)).toBe('palette')
    expect(matcher.match(cmd('o'), terminal, 'palette')).toBe('palette')
    expect(matcher.match(cmd('o'), terminal, 'finder')).toBeNull()
    for (const overlay of [undefined, 'palette', 'finder'] as const) {
      expect(matcher.match(cmd('u'), terminal, overlay)).toBe('prefix')
      expect(matcher.match(cmd('f'), terminal, overlay)).toBe('finder')
      if (overlay) expect(matcher.match(cmd('b'), terminal, overlay)).toBeNull()
    }
    expect(matcher.match(cmd('u'), terminal)).toBe('prefix')
    expect(matcher.match(cmd('f'), terminal, 'palette')).toBeNull()
  }
})

test('save and project scripts use the desktop profile across workspace and terminal scopes', () => {
  const defaults = terminalShortcutMatcher(terminalShortcuts())
  const custom = terminalShortcutMatcher(
    profile(
      {
        command_id: 'app.save_file',
        operation: 'replace',
        context: '',
        sequence: [
          ['cmd', 'e'],
          ['cmd', 's'],
        ],
      },
      { command_id: 'app.run_script', operation: 'unbind' },
    ),
  )
  expect(workspaceShortcutHint(defaults.bindings, 'save')).toBe('⌘S')
  expect(workspaceShortcutHint(defaults.bindings, 'run-script')).toBe('⌘R')
  expect(workspaceShortcutHint(custom.bindings, 'save')).toBe('⌘E ⌘S')
  expect(workspaceShortcutHint(custom.bindings, 'run-script')).toBeUndefined()
  for (const terminal of [true, false]) {
    expect(defaults.match(cmd('r'), terminal)).toBe('run-script')
    expect(defaults.match(cmd('s'), terminal)).toBe('save')
    expect(defaults.match({ ...cmd('s'), shiftKey: true }, terminal)).toBeNull()
    expect(defaults.match({ ...cmd('s'), repeat: true }, terminal)).toBe('prefix')
    expect(defaults.match(cmd('s'), terminal, 'palette')).toBeNull()
    expect(defaults.match(cmd('r'), terminal, 'finder')).toBeNull()
    expect(custom.match(cmd('r'), terminal)).toBeNull()
    expect(custom.match(cmd('s'), terminal)).toBeNull()
    expect(custom.match(cmd('e'), terminal)).toBe('prefix')
    expect(custom.match(cmd('s'), terminal)).toBe('save')
  }
})

test('copy working directory follows the workspace profile in the composer and docked PTY', () => {
  const chord = { ...cmd('C'), shiftKey: true }
  const defaults = terminalShortcutMatcher(profile())
  const custom = terminalShortcutMatcher(profile({
    command_id: 'workspace.copy_workdir',
    operation: 'replace',
    context: 'Workspace',
    sequence: [['ctrl', 'g']],
  }))
  for (const terminal of [false, true]) {
    expect(defaults.match(chord, terminal)).toBe('copy-directory')
    expect(defaults.match(chord, terminal, 'palette')).toBeNull()
    expect(defaults.match(cmd('c'), terminal)).toBeNull()
    expect(defaults.match({ ...chord, isComposing: true }, terminal)).toBeNull()
    expect(custom.match(chord, terminal)).toBeNull()
    expect(custom.match({ ...cmd('g'), metaKey: false, ctrlKey: true }, terminal)).toBe('copy-directory')
  }
})

test('Open Settings uses the same configured binding in the workspace and terminal', () => {
  const defaults = terminalShortcutMatcher(profile())
  const disabled = terminalShortcutMatcher(profile({ command_id: 'app.open_settings', operation: 'unbind' }))
  expect(workspaceShortcutHint(defaults.bindings, 'settings')).toBe('⌘,')
  expect(workspaceShortcutHint(disabled.bindings, 'settings')).toBeUndefined()
  for (const terminal of [true, false]) {
    expect(defaults.match(cmd(','), terminal)).toBe('settings')
    expect(defaults.match(cmd(','), terminal, 'palette')).toBeNull()
    expect(disabled.match(cmd(','), terminal)).toBeNull()
  }
})

test('FPS counter honors the workspace binding with task or terminal focus', () => {
  const defaults = terminalShortcutMatcher(profile())
  const custom = terminalShortcutMatcher(profile({
    command_id: 'app.fps_counter', operation: 'replace', sequence: [['cmd', 'y']],
  }))
  const chord = { ...cmd('f'), altKey: true, shiftKey: true }
  for (const terminal of [false, true]) {
    expect(defaults.match(chord, terminal)).toBe('fps')
    expect(custom.match(chord, terminal)).not.toBe('fps')
    expect(custom.match(cmd('y'), terminal)).toBe('fps')
  }
})

test('Land Changes is opt-in and cannot dispatch from a terminal or overlay', () => {
  const defaults = workspaceGitBindings()
  expect(defaults.some(({ action }) => action === 'land-changes')).toBe(false)
  const saved = new TextEncoder().encode(
    JSON.stringify({
      overrides: [
        {
          command_id: 'git.land_changes',
          operation: 'add',
          context: 'Workspace',
          sequence: [
            ['cmd', 'u'],
            ['cmd', 'l'],
          ],
        },
      ],
    }),
  ).buffer as ArrayBuffer
  const bindings = terminalShortcuts(saved)
  const keys = terminalShortcutMatcher(bindings, workspaceGitBindings(saved))
  const scope = { projects: false, inbox: false, issue: false }
  expect(keys.match(cmd('u'), true)).toBeNull()
  expect(keys.match(cmd('u'), false, 'palette')).toBeNull()
  expect(keys.match(cmd('u'), false, 'finder')).toBeNull()
  expect(keys.match(cmd('u'), false)).toBe('prefix')
  keys.reset()
  keys.updateBindings(availableBindings(bindings, scope))
  expect(keys.match(cmd('l'), false)).toBeNull()
  expect(keys.match(cmd('u'), false)).toBe('prefix')
  keys.updateBindings(availableBindings(bindings, { ...scope, server: true }))
  expect(keys.match(cmd('l'), false)).toBe('land-changes')
  expect(keys.match({ ...cmd('l'), repeat: true }, false)).toBeNull()
})

test('conflicting Land Changes and Push Base shortcuts cannot choose a mutation', () => {
  const saved = new TextEncoder().encode(
    JSON.stringify({
      overrides: [
        { command_id: 'git.land_changes', operation: 'add', sequence: [['cmd', 'shift', 'enter']] },
      ],
    }),
  ).buffer as ArrayBuffer
  const keys = terminalShortcutMatcher(terminalShortcuts(saved), workspaceGitBindings(saved))
  expect(keys.match({ ...cmd('Enter'), shiftKey: true }, false)).toBe('prefix')
})

test('Inbox hint and workspace dispatch honor the same binding and unbind', () => {
  const toggle = { ...cmd('i'), shiftKey: true }
  const defaults = terminalShortcuts()
  expect(terminalShortcutMatcher(defaults).match(toggle, false)).toBe('inbox')
  expect(workspaceShortcutHint(defaults, 'inbox')).toContain('I')
  const disabled = profile({ command_id: 'app.inbox_page', operation: 'unbind' })
  expect(terminalShortcutMatcher(disabled).match(toggle, false)).toBeNull()
  expect(workspaceShortcutHint(disabled, 'inbox')).toBeUndefined()
})

test('Projects and last issue global bindings support replacements, hints and unbinding', () => {
  const projects = { ...cmd('p'), shiftKey: true }
  const issue = { ...cmd('i'), altKey: true }
  const defaults = terminalShortcutMatcher(terminalShortcuts())
  expect(defaults.match(projects, false)).toBe('toggleProjects')
  expect(defaults.match(issue, false)).toBe('viewIssue')
  const keys = profile(
    { command_id: 'app.projects_page', operation: 'replace', sequence: [['cmd', 'u'], ['cmd', 'p']] },
    { command_id: 'workspace.focus_terminal', operation: 'unbind' },
    { command_id: 'app.open_created_issue', operation: 'replace', sequence: [['cmd', 'j']] },
  )
  const custom = terminalShortcutMatcher(keys)
  expect(custom.match(projects, false)).toBeNull()
  expect(custom.match(issue, false)).toBeNull()
  expect(custom.match(cmd('u'), false)).toBe('prefix')
  expect(custom.match(cmd('p'), false)).toBe('toggleProjects')
  expect(custom.match(cmd('j'), false)).toBe('viewIssue')
  const conflict = terminalShortcutMatcher(profile({
    command_id: 'app.open_created_issue', operation: 'replace', sequence: [['cmd', 'j']],
  }))
  expect(conflict.match(cmd('j'), false)).toBe('prefix')
  expect(workspaceShortcutHint(keys, 'toggleProjects')).toContain('P')
  const disabled = terminalShortcutMatcher(profile({ command_id: 'app.projects_page', operation: 'unbind' }))
  expect(disabled.match(projects, false)).toBeNull()
})

test('View now follows the configured shortcut and hint for restored tasks', () => {
  const key = { ...cmd('ø'), code: 'KeyO', altKey: true }
  const command_id = 'app.view_unarchived_task'
  const visible = (keys: ReturnType<typeof terminalShortcuts>) =>
    availableBindings(keys, { inbox: false, issue: false, projects: false, restored: true })
  const defaults = visible(terminalShortcuts())
  expect(terminalShortcutMatcher(defaults).match(key, false)).toBe('viewRestored')
  expect(workspaceShortcutHint(defaults, 'viewRestored')).toBe('⌘⌥O')
  const custom = profile({ command_id, operation: 'replace', sequence: [['cmd', 'u'], ['cmd', 'o']] })
  const matcher = terminalShortcutMatcher(visible(custom))
  expect(matcher.match(key, false)).toBeNull()
  expect(matcher.match(cmd('u'), false)).toBe('prefix')
  expect(matcher.match(cmd('o'), false)).toBe('viewRestored')
  const disabled = profile({ command_id, operation: 'unbind' })
  expect(terminalShortcutMatcher(visible(disabled)).match(key, false)).toBeNull()
  expect(workspaceShortcutHint(disabled, 'viewRestored')).toBeUndefined()
})

test('localhost bindings follow the notice, including physical Option-O and the tab hint', () => {
  const key = { ...cmd('ø'), code: 'KeyO', altKey: true }
  const tab = { ...key, key: 'Ø', shiftKey: true }
  const bindings = terminalShortcuts()
  expect(workspaceShortcutHint(bindings, 'openServer')).toBe('⌘⌥O')
  expect(workspaceShortcutHint(bindings, 'openServerTab')).toBe('⌘⌥⇧O')
  for (const server of [false, true]) {
    for (const restored of [false, true]) {
      const matcher = terminalShortcutMatcher(availableBindings(bindings, {
        projects: false, inbox: false, issue: false, server, restored,
      }))
      expect(matcher.match(key, false)).toBe(restored ? 'viewRestored' : server ? 'openServer' : null)
      expect(matcher.match(tab, false)).toBe(server ? 'openServerTab' : null)
      expect(matcher.match({ ...key, isComposing: true }, false)).toBeNull()
      expect(matcher.match({ ...tab, repeat: true }, false)).toBe(server ? 'prefix' : null)
    }
  }
})

test('workspace and terminal chords survive unrelated availability updates within one scope', () => {
  const keys = profile({
    command_id: 'app.toggle_sidebar',
    operation: 'replace',
    sequence: [['cmd', 'y'], ['b']],
  })
  const scope = { projects: false, inbox: false, issue: false }
  const normal = availableBindings(keys, scope)
  const notice = availableBindings(keys, { ...scope, restored: true })
  const end = { ...cmd('b'), metaKey: false }
  for (const terminal of [true, false]) {
    const matcher = terminalShortcutMatcher(normal)
    expect(matcher.match(cmd('y'), terminal)).toBe('prefix')
    matcher.updateBindings(notice)
    expect(workspaceShortcutHint(matcher.bindings, 'viewRestored')).toBe('⌘⌥O')
    expect(matcher.match(end, terminal)).toBe('sidebar')
    expect(matcher.match(cmd('y'), terminal)).toBe('prefix')
    matcher.updateBindings(normal)
    expect(workspaceShortcutHint(matcher.bindings, 'viewRestored')).toBeUndefined()
    expect(matcher.match(end, !terminal)).toBeNull()
    expect(matcher.match(cmd('y'), terminal)).toBe('prefix')
    matcher.reset()
    matcher.updateBindings(notice)
    expect(matcher.match(end, terminal)).toBeNull()
  }
})

test('a restore notice cannot transfer an unfinished localhost shortcut to another command', () => {
  const sequence = [['cmd', 'y'], ['o']]
  const keys = profile(
    { command_id: 'app.view_unarchived_task', operation: 'replace', sequence },
    { command_id: 'app.open_localhost', operation: 'replace', sequence },
  )
  const scope = { projects: false, inbox: false, issue: false, server: true }
  const available = (restored: boolean) => availableBindings(keys, { ...scope, restored })
  const end = { ...cmd('o'), metaKey: false }
  for (const restored of [true, false]) {
    const matcher = terminalShortcutMatcher(available(restored))
    expect(matcher.match(cmd('y'), false)).toBe('prefix')
    matcher.updateBindings(available(!restored))
    expect(matcher.match(end, false)).toBeNull()
    expect(matcher.match(cmd('y'), false)).toBe('prefix')
    expect(matcher.match(end, false)).toBe(restored ? 'openServer' : 'viewRestored')
  }
})

test('a restore notice shadows only identical localhost bindings, including custom sequences', () => {
  const sequence = [['cmd', 'u'], ['cmd', 'o']]
  const keys = profile(
    { command_id: 'app.view_unarchived_task', operation: 'replace', sequence },
    { command_id: 'app.open_localhost', operation: 'add', sequence },
    { command_id: 'app.open_localhost_tab', operation: 'unbind' },
  )
  const open = { ...cmd('o'), altKey: true }
  for (const restored of [false, true]) {
    const matcher = terminalShortcutMatcher(availableBindings(keys, {
      projects: false, inbox: false, issue: false, server: true, restored,
    }))
    expect(matcher.match(open, false)).toBe('openServer')
    expect(matcher.match({ ...open, shiftKey: true }, false)).toBeNull()
    expect(matcher.match(cmd('u'), false)).toBe('prefix')
    expect(matcher.match(cmd('o'), false)).toBe(restored ? 'viewRestored' : 'openServer')
  }
  expect(workspaceShortcutHint(keys, 'openServerTab')).toBeUndefined()
  expect(workspaceShortcutHint(keys, 'openServer')).toBe('⌘U ⌘O')
})

test('the Automations page chord follows the experiment and user keybindings', () => {
  const chord = { ...cmd('u'), shiftKey: true, altKey: true }
  for (const automations of [true, false]) {
    const keys = availableBindings(terminalShortcuts(), { automations, projects: false, inbox: false, issue: false })
    expect(terminalShortcutMatcher(keys).match(chord, false)).toBe(automations ? 'toggleAutomations' : null)
  }
  const disabled = profile({ command_id: 'app.automations_page', operation: 'unbind' })
  expect(workspaceShortcutHint(disabled, 'toggleAutomations')).toBeUndefined()
  expect(terminalShortcutMatcher(disabled).match(chord, false)).toBeNull()
})

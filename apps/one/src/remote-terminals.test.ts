import { expect, test } from 'bun:test'
import { subscribe } from 'onyxia/valtio'
import { remoteDock } from './remote-terminals'
import { paneGroup, paneIds } from './terminal-panes'

test('remote terminals survive revisits without following a task to another checkout or transport', () => {
  const host = {}
  const dock = remoteDock(host, 'task', '/repo')
  dock.open()
  const pane = dock.state.panes[0]!
  pane.started = true
  dock.commandReviews.set(pane.id, { text: 'reviewed command' })
  dock.state.visible = false
  const restored = remoteDock(host, 'task', '/repo')
  expect(restored.commandReviews.get(pane.id)?.text).toBe('reviewed command')
  expect(remoteDock({}, 'task', '/repo').commandReviews.size).toBe(0)
  expect(remoteDock(host, 'other', '/repo').commandReviews.size).toBe(0)
  expect(remoteDock(host, 'task', '/linked').commandReviews.size).toBe(0)
  expect(restored.state.panes[0]).toMatchObject({ id: pane.id, started: true })
  expect(remoteDock({}, 'task', '/repo').state.panes).toHaveLength(0)
  expect(remoteDock(host, 'other', '/repo').state.panes).toHaveLength(0)
  expect(remoteDock(host, 'task', '/linked').state.panes).toHaveLength(0)
  restored.close(pane.id)
  expect(dock.commandReviews.size).toBe(0)
})

test('splits inherit the shell directory and failed closure keeps the original pane recoverable', () => {
  const dock = remoteDock({}, 'task', '/repo')
  dock.open()
  const first = dock.state.panes[0]!
  first.shell.workingDirectory = '/repo/sub'
  dock.open(first.id, true)
  const second = dock.state.panes[1]!
  expect(second.cwd).toBe('/repo/sub')
  expect(paneIds(dock.state.groups[0]!)).toEqual([first.id, second.id])
  second.closing = true
  dock.disposed(second.id, false)
  expect(second.closing).toBe(false)
  expect(second.error).toContain('did not confirm')
  expect(dock.state.selected).toBe(second.id)
  second.closing = true
  dock.disposed(second.id, true)
  expect(dock.state.selected).toBe(first.id)
  expect(dock.state.groups).toHaveLength(0)
  dock.open()
  expect(dock.state.panes[1]?.cwd).toBe('/repo')
  dock.cycle()
  expect(dock.state.selected).toBe(first.id)
})

test('missing remote shells get fresh IDs in the original split only while the task owns the checkout', () => {
  const dock = remoteDock({}, 'task', '/repo')
  dock.open()
  const first = dock.state.selected
  dock.open(first)
  const old = dock.state.selected
  dock.state.zoom = old
  const pane = dock.state.panes[1]!
  pane.started = true
  const owner = {
    id: 'task',
    workspace: { kind: 'worktree', path: '/repo' },
  } as import('@waku/client').AgentSession
  expect(dock.restore(old, '/repo/sub', { ...owner, incognito: true }, [])).toBe(false)
  expect(dock.restore(old, '/repo/sub', { ...owner, id: 'other' }, [])).toBe(false)
  pane.closing = true
  expect(dock.restore(old, '/repo/sub', owner, [])).toBe(false)
  pane.closing = false
  dock.commandReviews.set(old, { text: 'old command' })
  expect(dock.restore(old, '/repo/sub', owner, [])).toBe(true)
  expect(dock.commandReviews.size).toBe(0)
  const next = dock.state.selected
  expect(next).not.toBe(old)
  expect(dock.state.zoom).toBe(next)
  expect(paneIds(dock.state.groups[0]!)).toEqual([first, next])
  expect(dock.state.panes[1]).toMatchObject({ cwd: '/repo/sub', started: false, scrollbackId: old })
  expect(dock.restore(old, '/repo/sub', owner, [])).toBe(false)
})

test('New Terminal opens a tab from a focused remote pane and splits a maximized pane', () => {
  const dock = remoteDock({}, 'task', '/repo')
  dock.newTerminal('')
  const first = dock.state.selected
  dock.state.panes[0]!.shell.workingDirectory = '/repo/src'
  dock.newTerminal(first)
  const second = dock.state.selected
  expect(dock.state.panes[1]?.cwd).toBe('/repo/src')
  expect(dock.state.groups).toEqual([])
  expect(second).not.toBe(first)
  dock.state.panes[1]!.shell.workingDirectory = '/repo/src/nested'
  dock.state.zoom = second
  dock.newTerminal('')
  expect(dock.state.zoom).toBe('')
  expect(dock.state.panes[2]?.cwd).toBe('/repo/src/nested')
  expect(paneIds(dock.state.groups[0]!)).toEqual([second, dock.state.selected])
  expect(dock.cycle()).toBe(false)
  expect(dock.state.selected).toBe(first)
})

test('hidden, stale and closing remote panes cannot seed a new terminal tab', () => {
  const dock = remoteDock({}, 'task', '/repo')
  dock.open()
  const old = dock.state.selected
  dock.state.panes[0]!.shell.workingDirectory = '/elsewhere'
  dock.state.visible = false
  dock.newTerminal(old)
  expect(dock.state.panes[1]?.cwd).toBe('/repo')
  dock.newTerminal(old)
  dock.state.panes[1]!.closing = true
  dock.newTerminal(dock.state.selected)
  expect(dock.state.panes).toHaveLength(2)
  expect(dock.state.groups).toEqual([])
})

test('cycling visits terminal groups and folds a lone group', () => {
  const dock = remoteDock({}, 'task', '/repo')
  dock.open()
  const first = dock.state.selected
  dock.open(first)
  const split = dock.state.selected
  expect(dock.cycle()).toBe(true)
  dock.open()
  const separate = dock.state.selected
  expect(dock.cycle()).toBe(false)
  expect(dock.state.selected).toBe(first)
  dock.select(split)
  dock.cycle()
  expect(dock.state.selected).toBe(separate)
  dock.state.panes.find((pane) => pane.id === separate)!.closing = true
  dock.select(split)
  expect(dock.cycle()).toBe(true)
  dock.state.visible = false
  expect(dock.cycle()).toBe(false)
  expect(dock.state.selected).toBe(split)
  expect(dock.state.visible).toBe(true)
})

test('closing a split selects an available pane and hides when all panes are closing', () => {
  const dock = remoteDock({}, 'task', '/repo')
  dock.open()
  const first = dock.state.selected
  dock.open(first)
  const second = dock.state.selected
  dock.open(second)
  const third = dock.state.selected
  dock.state.panes.find((pane) => pane.id === first)!.closing = true
  dock.state.panes.find((pane) => pane.id === third)!.closing = true
  dock.disposed(third, true)
  expect(dock.state.selected).toBe(second)
  dock.state.panes.find((pane) => pane.id === second)!.closing = true
  dock.disposed(second, true)
  expect(dock.state.selected).toBe('')
  expect(dock.state.visible).toBe(false)
})

test('a saved remote dock restores shell identities, directories and split layout', () => {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value)
    },
  } as Storage
  const original = remoteDock({}, 'task', '/repo')
  original.open()
  const first = original.state.selected
  original.state.panes[0]!.started = true
  original.state.panes[0]!.shell.workingDirectory = '/repo/sub'
  original.open(first)
  const second = original.state.selected
  original.state.panes[1]!.started = true
  original.commandReviews.set(second, { text: 'private command text' })
  original.saveLayout(storage, 'host-a')
  expect([...values.values()].join('')).not.toContain('private command text')
  const restored = remoteDock({}, 'task', '/repo')
  restored.restoreLayout(storage, 'host-a')
  expect(restored.state.panes.map((pane) => pane.id)).toEqual([first, second])
  expect(restored.state.panes[0]?.cwd).toBe('/repo/sub')
  expect(restored.state.panes[0]?.scrollbackId).toBe(first)
  expect(restored.state.panes.every((pane) => pane.started)).toBe(true)
  expect(paneIds(restored.state.groups[0]!)).toEqual([first, second])
  expect(restored.state.visible).toBe(false)
  expect(() => restored.restoreLayout(storage, 'host-a')).toThrow()
  const moved = remoteDock({}, 'task', '/other')
  expect(() => moved.restoreLayout(storage, 'host-a')).toThrow()
  expect(moved.state.panes).toEqual([])
})

test('remote restore preserves live panes and saved ownership until a damaged layout is repaired', () => {
  const pane = { id: crypto.randomUUID(), owner: 'task', cwd: '/repo', directory: '/repo/sub' }
  let saved = ''
  const storage = {
    getItem: (_key: string) => saved || null,
    setItem: (_key: string, value: string) => { saved = value },
  } as Storage
  const dock = remoteDock({}, 'task', '/repo')
  dock.open()
  const live = dock.state.selected
  function activate() {
    dock.restoreLayout(storage, 'scope', () => false, true)
    dock.saveLayout(storage, 'scope')
  }
  for (const damaged of [
    { ...pane, id: '' },
    { ...pane, directory: '/other' },
    { ...pane, id: crypto.randomUUID(), directory: 'relative' },
    { ...pane, id: crypto.randomUUID(), owner: 'different' },
  ]) {
    const original = JSON.stringify({ terminals: [pane, damaged] })
    saved = original
    expect(activate).toThrow()
    expect(saved).toBe(original)
    expect(dock.state.panes.map(item => item.id)).toEqual([live])
  }
  saved = JSON.stringify({ terminals: [pane] })
  activate()
  expect(dock.state.panes.map(item => item.id)).toEqual([live, pane.id])
  expect(dock.state.selected).toBe(live)
})

test('restoration excludes terminals with a durable close intent', () => {
  const data = new Map<string, string>()
  const storage = {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => {
      data.set(key, value)
    },
  } as Storage
  const original = remoteDock({}, 'task', '/repo')
  original.open()
  const first = original.state.selected
  original.state.panes[0]!.started = true
  original.open(first)
  const closing = original.state.selected
  original.state.panes[1]!.started = true
  original.saveLayout(storage, 'scope')
  const restored = remoteDock({}, 'task', '/repo')
  restored.restoreLayout(storage, 'scope', (id) => id === closing)
  expect(restored.state.panes.map((pane) => pane.id)).toEqual([first])
  expect(restored.state.groups).toEqual([])
})

test('late remote layout recovery keeps a live pane and restores saved splits', () => {
  const data = new Map<string, string>()
  const storage = {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => { data.set(key, value) },
  } as Storage
  const previous = remoteDock({}, 'task', '/repo')
  previous.open()
  const first = previous.state.selected
  previous.state.panes[0]!.started = true
  previous.open(first)
  const second = previous.state.selected
  previous.state.panes[1]!.started = true
  previous.saveLayout(storage, 'scope')

  const current = remoteDock({}, 'task', '/repo')
  current.open()
  const live = current.state.selected
  current.restoreLayout(storage, 'scope', () => false, true)
  expect(current.state.panes.map((pane) => pane.id)).toEqual([live, first, second])
  expect(current.state.selected).toBe(live)
  expect(current.state.visible).toBe(true)
  expect(paneIds(current.state.groups[0]!)).toEqual([first, second])
})

test('remote task pane limits fence only splits, not new tabs or maximized panes', () => {
  const dock = remoteDock({}, 'task', '/repo')
  dock.open()
  const first = dock.state.selected
  dock.open(first)
  dock.open(first, true)
  const third = dock.state.selected
  dock.open(third)
  expect(dock.state.panes).toHaveLength(3)
  expect(dock.state.selected).toBe(third)

  dock.newTerminal(third)
  expect(dock.state.panes).toHaveLength(4)
  expect(paneIds(paneGroup(dock.state.groups, dock.state.selected))).toHaveLength(1)

  dock.select(third)
  dock.state.zoom = third
  dock.newTerminal(third)
  expect(paneIds(paneGroup(dock.state.groups, first))).toHaveLength(4)
  expect(dock.state.zoom).toBe('')
})

test('a remote code block runs in a new task-root pane and its script is never persisted', () => {
  const host = {}
  const dock = remoteDock(host, 'task', '/repo')
  dock.open()
  dock.state.panes[0]!.shell.workingDirectory = '/repo/sub'
  const command = {
    id: crypto.randomUUID(), icon: 'terminal', name: 'bash',
    script: 'printf command-fixture', shell: '/bin/bash', close_on_success: false,
  } as const
  dock.runCommand(command)
  const pane = dock.state.panes[1]!
  expect(pane).toMatchObject({ cwd: '/repo', command, started: false, shell: { running: true, initial: 'launching' } })
  expect(dock.state.selected).toBe(pane.id)
  pane.started = true
  expect(remoteDock(host, 'task', '/repo').state.panes[1]?.started).toBe(true)
  const owner = {
    id: 'task', workspace: { kind: 'worktree', path: '/repo' },
  } as import('@waku/client').AgentSession
  expect(dock.restore(pane.id, '/repo', owner, [])).toBe(false)

  let saved = ''
  const storage = {
    getItem: (_key: string) => saved || null,
    setItem: (_key: string, value: string) => { saved = value },
  } as Storage
  dock.saveLayout(storage, 'scope')
  expect(saved).not.toContain(command.script)
  const restored = remoteDock({}, 'task', '/repo')
  restored.restoreLayout(storage, 'scope')
  expect(restored.state.panes[0]).toMatchObject({ id: pane.id, started: true, commandTerminal: true })
  expect(restored.state.panes[0]?.command).toBeUndefined()
  expect(restored.state.panes[0]?.shell.initial).toBe('restoring')
  expect(restored.restore(pane.id, '/repo', owner, [])).toBe(false)
})

test('restored remote commands keep their name and icon without saving live output or script fallback', () => {
  const dock = remoteDock({}, 'task', '/repo')
  const command = {
    id: crypto.randomUUID(), icon: 'git_hub' as const, name: '  Check  ',
    shell: '/private/shell', script: 'echo private-script', close_on_success: true,
  }
  const named = dock.runSavedCommand(command)!
  const unnamed = dock.runSavedCommand({ ...command, id: crypto.randomUUID(), name: null })!
  named.started = unnamed.started = true
  dock.commandPreview(named.id)!.text = 'private-output'
  const claim = dock.commandClaim(named.id)!
  expect(claim).toBeDefined()
  expect(dock.commandClaim(unnamed.id)).not.toBe(claim)
  claim.prefix = new TextEncoder().encode('private-sentinel')
  unnamed.title = 'dynamic-title'
  let raw = ''
  const storage = {
    getItem: () => raw || null,
    setItem: (_key: string, value: string) => { raw = value },
  } as Storage
  dock.saveLayout(storage, 'transport')
  for (const text of ['private-sentinel', 'private-output', 'private-script', '/private/shell', 'dynamic-title', command.id])
    expect(raw).not.toContain(text)
  for (let i = 0; i < 2; i++) {
    const next = remoteDock({}, 'task', '/repo')
    next.restoreLayout(storage, 'transport')
    expect(next.state.panes.map(item => item.title)).toEqual(['Check', 'Terminal'])
    for (const pane of next.state.panes) {
      expect(pane).toMatchObject({ commandIcon: 'git_hub', commandTerminal: true, started: true })
      expect(pane.command).toBeUndefined()
      expect(next.finishCommand(pane.id, 0)).toBeUndefined()
    }
    next.saveLayout(storage, 'transport')
  }
})

test('splitting a secondary pane uses its geometry and the anchor shell directory', () => {
  const dock = remoteDock({}, 'task', '/repo')
  dock.open()
  const first = dock.state.panes[0]!
  dock.open(first.id)
  const second = dock.state.panes[1]!
  first.shell.workingDirectory = '/repo/anchor'
  second.shell.workingDirectory = '/repo/other'
  dock.open(second.id, true)
  const third = dock.state.panes[2]!
  expect(third.cwd).toBe('/repo/anchor')
  expect(dock.state.groups[0]).toEqual({
    first: first.id,
    down: false,
    second: { first: second.id, second: third.id, down: true },
  })
  expect(dock.state.selected).toBe(third.id)
})

test('background saved commands preserve focus, settle once, and reveal failures only in their own dock', () => {
  const host = {}
  const dock = remoteDock(host, 'task', '/worktree')
  const sibling = remoteDock(host, 'task', '/other')
  const command = {
    id: 'cmd',
    icon: 'zap' as const,
    name: 'Build',
    script: 'echo test',
    close_on_success: true,
  }
  dock.open()
  const selected = dock.state.selected
  const success = dock.runSavedCommand(command)!
  let layoutWrites = 0
  const unsubscribe = subscribe(
    dock.state,
    () => {
      layoutWrites++
    },
    true,
  )
  dock.commandPreview(success.id)!.text = 'running'
  unsubscribe()
  expect(layoutWrites).toBe(0)
  expect(success.cwd).toBe('/worktree')
  expect(dock.state.selected).toBe(selected)
  expect(dock.finishCommand(success.id, 0)).toMatchObject({ close: true, reveal: false })
  expect(dock.finishCommand(success.id, 1)).toBeUndefined()
  expect(dock.state.selected).toBe(selected)
  dock.close(success.id)
  expect(dock.commandPreview(success.id)).toBeUndefined()
  expect(dock.commandClaim(success.id)).toBeUndefined()
  dock.state.visible = false
  const failure = dock.runSavedCommand(command)!
  expect(dock.state.visible).toBe(false)
  expect(sibling.finishCommand(failure.id, 1)).toBeUndefined()
  expect(dock.finishCommand(failure.id, 1)).toMatchObject({ close: false, reveal: true })
  expect(dock.state.selected).toBe(failure.id)
  expect(dock.state.visible).toBe(true)
  const interrupted = dock.runSavedCommand(command)!
  expect(dock.finishCommand(interrupted.id, null)).toMatchObject({ close: false, reveal: true })
  const closed = dock.runSavedCommand(command)!
  closed.closing = true
  expect(dock.finishCommand(closed.id, 1)).toBeUndefined()
  expect(dock.state.selected).toBe(interrupted.id)
})

test('expanded remote groups leave the strip, cycle with other tabs and return at three panes', () => {
  const dock = remoteDock({}, 'task', '/repo')
  dock.open()
  const other = dock.state.selected
  dock.open()
  const anchor = dock.state.selected
  dock.open(anchor)
  dock.open(anchor)
  const third = dock.state.selected
  dock.state.zoom = third
  dock.open(third)
  const fourth = dock.state.selected
  expect(dock.panelTabs().map(tab => tab.id)).toEqual([other])
  dock.cycle()
  expect(dock.state.selected).toBe(other)
  dock.cycle()
  expect(dock.state.selected).toBe(anchor)
  dock.open(fourth)
  expect(dock.state.panes).toHaveLength(6)
  dock.close(dock.state.selected)
  dock.close(fourth)
  expect(dock.panelTabs().map(tab => tab.id)).toEqual([other, anchor])
  expect(dock.panelTabs()[1]?.members).toHaveLength(3)
})

test('remote tab restoration retains split focus and skips an oversized saved tab', () => {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value)
    },
  } as Storage
  const dock = remoteDock({}, 'task', '/repo')
  dock.open()
  const anchor = dock.state.selected
  dock.open(anchor)
  const child = dock.state.selected
  dock.state.visible = false
  dock.restoreTab(anchor)
  expect(dock.state.visible).toBe(true)
  expect(dock.state.selected).toBe(child)
  dock.state.zoom = child
  dock.restoreTab(anchor)
  expect(dock.state.zoom).toBe(child)
  dock.open(child)
  dock.state.zoom = child
  dock.open(child)
  const fourth = dock.state.selected
  for (const pane of dock.state.panes) pane.started = true
  dock.saveLayout(storage, 'host')
  const restored = remoteDock({}, 'task', '/repo')
  restored.restoreLayout(storage, 'host')
  restored.restoreTab(anchor)
  expect(restored.state.visible).toBe(false)
  expect(restored.panelTabs()).toEqual([])
  restored.cycle()
  expect(restored.state.visible).toBe(true)
  expect(restored.state.selected).toBe(fourth)
  expect(paneIds(paneGroup(restored.state.groups, fourth))).toHaveLength(4)
})

test('returning to a remote tab focuses a live split and never a closing child', () => {
  const dock = remoteDock({}, 'task', '/repo')
  dock.open()
  const anchor = dock.state.selected
  dock.open(anchor)
  const child = dock.state.selected
  const focus = dock.state.focus
  dock.restoreTab(anchor)
  expect(dock.state.focus).toBe(focus + 1)
  expect(dock.state.selected).toBe(child)
  dock.state.panes[1]!.closing = true
  dock.restoreTab(anchor)
  expect(dock.state.selected).toBe(anchor)
  dock.restoreTab(child)
  expect(dock.state.selected).toBe(anchor)
})

test('a foreground Run wins over late panel restoration exactly once and stays local to its dock', () => {
  const host = {}
  const dock = remoteDock(host, 'task', '/worktree')
  const other = remoteDock(host, 'task', '/other')
  const command = {
    id: 'run',
    icon: 'terminal' as const,
    name: 'bash',
    script: 'echo test',
    close_on_success: false,
  }
  dock.open()
  const previous = dock.state.selected
  const run = dock.runCommand(command)!
  expect(other.reconcilePanel()).toBe(false)
  expect(dock.reconcilePanel(previous)).toBe(true)
  expect(dock.state.selected).toBe(run.id)
  expect(dock.reconcilePanel()).toBe(false)
  expect(dock.reconcilePanel(previous)).toBe(false)
  expect(dock.state.selected).toBe(previous)
  dock.runSavedCommand(command)
  expect(dock.reconcilePanel()).toBe(false)
  expect(dock.state.selected).toBe(previous)

  const superseded = dock.runCommand(command)!
  dock.select(previous)
  dock.select(superseded.id)
  expect(dock.reconcilePanel()).toBe(false)
  const closing = dock.runCommand(command)!
  closing.closing = true
  expect(dock.reconcilePanel(previous)).toBe(false)
  expect(dock.state.selected).toBe(previous)
})

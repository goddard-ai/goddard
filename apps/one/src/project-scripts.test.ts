import {
  orderScriptProjects,
  orderScripts,
  readScriptHistory,
  rememberScript,
} from './project-script-history'
import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import {
  discoverProjectScripts,
  projectScriptLocations,
  projectScriptCommand,
  scriptLocations,
  type ProjectScript,
} from './project-scripts'

test('discovers declared scripts without running them or opening their lockfiles', async () => {
  const contents: Record<string, string> = {
    'package.json': JSON.stringify({ scripts: { "test's": 'bun test', dev: 'server' } }),
    GNUmakefile: 'build test: source\nVAR := value\n%.o: %.c\n\tignored: command\n',
    Makefile: 'ignored: prerequisite',
    justfile: 'set shell := ["sh"]\n@serve port="80":\nrecipe := "ignored"\n',
  }
  const reads: string[] = []
  const client = {
    connected: true,
    async request({ operation }: { operation: { type: string; relative_path: string } }) {
      if (operation.type === 'browseDirectory')
        return {
          type: 'workspace',
          result: {
            type: 'directory',
            entries: [...Object.keys(contents), 'bun.lock'].map((name) => ({ name })),
          },
        }
      reads.push(operation.relative_path)
      return {
        type: 'workspace',
        result: { type: 'textFile', content: contents[operation.relative_path] },
      }
    },
  } as unknown as WakuClient
  expect((await discoverProjectScripts(client, '/repo')).map(({ command }) => command)).toEqual([
    'bun run dev',
    "bun run 'test'\\''s'",
    'make build',
    'make test',
    'just serve',
  ])
  expect(reads.sort()).toEqual(['GNUmakefile', 'justfile', 'package.json'])
})

test('script locations include the selected task checkout and omit other managed worktrees', async () => {
  const client = {
    async request({ operation }: { operation: { type: string; path: string } }) {
      if (operation.type === 'browseDirectory') {
        expect(operation.path).toBe('/linked/free/app')
        return { type: 'workspace', result: { type: 'directory' } }
      }
      return {
        type: 'workspace',
        result: {
          type: 'repoWorktrees',
          entries: [
            { path: '/dev/repo', isMain: true },
            { path: '/dev/worktrees/repo/managed' },
            { path: '/linked/selected' },
            { path: '/linked/other' },
            { path: '/linked/free', branch: 'free' },
          ],
        },
      }
    },
  } as unknown as WakuClient
  const selected = {
    id: 'task',
    project_id: 'p',
    workspace: { kind: 'worktree', path: '/linked/selected/app', name: 'selected' },
  } as AgentSession
  const other = { workspace: { kind: 'worktree', path: '/linked/other/app' } } as AgentSession
  expect(
    await projectScriptLocations(client, { id: 'p', path: '/dev/repo/app' }, selected, [
      selected,
      other,
    ]),
  ).toEqual([
    { name: 'selected', path: '/linked/selected/app', owner: 'task' },
    { name: 'Local checkout', path: '/dev/repo/app' },
    { name: 'free', path: '/linked/free/app' },
  ])
})

test('custom commands keep their shell input and stay open on success', () => {
  const script = '  printf "%s" "$PWD"  '
  expect(projectScriptCommand(script)).toEqual({
    id: expect.any(String),
    icon: 'terminal',
    script,
    close_on_success: false,
  })
  expect(() => projectScriptCommand('  \t')).toThrow()
})

test('declared scripts inherit GPUI recency by exact command and save only scoped keys', () => {
  const data = new Map<string, string>()
  const storage = {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => {
      data.set(key, value)
    },
  }
  const legacy = {
    app_state_version: 1,
    recent_project_scripts: [
      { project_id: 'p', key: 'package.json\0dev\0bun run dev', detail: 'private' },
      { project_id: 'p', key: 'custom\0dev\0private' },
    ],
  }
  const scripts: ProjectScript[] = [
    { source: 'just', name: 'start', command: 'just start', detail: '' },
    { source: 'package.json', name: 'dev', command: 'bun run dev', detail: 'private' },
  ]
  const history = readScriptHistory(storage, 'local', legacy)
  expect(history).toHaveLength(1)
  expect(orderScripts(scripts, history, 'p')[0]).toBe(scripts[1]!)
  expect(orderScripts(scripts, history, 'q')).toEqual(scripts)
  expect(
    orderScripts([scripts[0]!, { ...scripts[1]!, command: 'npm run dev' }], history, 'p')[0],
  ).toBe(scripts[0]!)
  let next = rememberScript(storage, 'local', history, 'p', scripts[0]!)
  next = rememberScript(storage, 'local', next, 'p', scripts[0]!)
  expect(next).toHaveLength(2)
  expect(readScriptHistory(storage, 'local', legacy)).toEqual(next)
  expect(readScriptHistory(storage, 'another')).toEqual([])
  expect([...data.values()].join('')).not.toContain('private')
  for (let i = 0; i < 130; i++)
    next = rememberScript(storage, 'local', next, String(i), scripts[1]!)
  expect(next).toHaveLength(128)
  expect(next[0]?.project_id).toBe('129')
})

test('project order favors the selection and recent tasks before newly added local projects', () => {
  const projects = ['old', 'new', 'recent', 'current', 'remote'].map((id, createdAt) => ({
    id,
    name: id,
    path: '/' + id,
    recent: 0,
    createdAt,
    owner: id === 'remote' ? { kind: 'remote' as const, hostId: 'h' } : { kind: 'local' as const },
  }))
  const sessions = [
    { id: 'a', project_id: 'recent' },
    { id: 'b', project_id: 'recent' },
  ] as AgentSession[]
  expect(
    orderScriptProjects(projects, 'current', sessions, ['a', 'missing', 'b']).map((p) => p.id),
  ).toEqual(['current', 'recent', 'new', 'old'])
})

test('nested checkouts retain daemon spellings and stop being offered when a task claims an alias', () => {
  const entries = [
    '/private/var/dev/repo',
    '/private/var/dev/worktrees/repo/managed',
    '/private/tmp/free',
  ].map((path, i) => ({ path, isMain: i === 0, head: 'abc' }))
  const project = { id: 'p', path: '/var/dev/repo/app' }
  const task = { workspace: { kind: 'worktree', path: '/tmp/free/app' } } as AgentSession
  expect(scriptLocations(entries, project, undefined, []).map((row) => row.path)).toEqual([
    project.path,
    '/private/tmp/free/app',
  ])
  expect(scriptLocations(entries, project, undefined, [task]).map((row) => row.path)).toEqual([
    project.path,
  ])
})

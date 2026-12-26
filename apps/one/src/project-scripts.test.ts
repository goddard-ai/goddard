import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { discoverProjectScripts, projectScriptLocations } from './project-scripts'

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
      if (operation.type === 'browseDirectory') return {
        type: 'workspace',
        result: { type: 'directory', entries: [...Object.keys(contents), 'bun.lock'].map((name) => ({ name })) },
      }
      reads.push(operation.relative_path)
      return { type: 'workspace', result: { type: 'textFile', content: contents[operation.relative_path] } }
    },
  } as unknown as WakuClient
  expect((await discoverProjectScripts(client, '/repo')).map(({ command }) => command))
    .toEqual(['bun run dev', "bun run 'test'\\''s'", 'make build', 'make test', 'just serve'])
  expect(reads.sort()).toEqual(['GNUmakefile', 'justfile', 'package.json'])
})

test('script locations include the selected task checkout and omit other managed worktrees', async () => {
  const client = {
    async request() {
      return {
        type: 'workspace',
        result: { type: 'repoWorktrees', entries: [
          { path: '/dev/repo', isMain: true },
          { path: '/dev/worktrees/repo/managed' },
          { path: '/linked/selected' },
          { path: '/linked/other' },
          { path: '/linked/free', branch: 'free' },
        ] },
      }
    },
  } as unknown as WakuClient
  const selected = { id: 'task', project_id: 'p', workspace: { kind: 'worktree', path: '/linked/selected/app', name: 'selected' } } as AgentSession
  const other = { workspace: { kind: 'worktree', path: '/linked/other/app' } } as AgentSession
  expect(await projectScriptLocations(client, { id: 'p', path: '/dev/repo/app' }, selected, [selected, other]))
    .toEqual([
      { name: 'selected', path: '/linked/selected/app', owner: 'task' },
      { name: 'Local checkout', path: '/dev/repo/app' },
      { name: 'free', path: '/linked/free/app' },
    ])
})

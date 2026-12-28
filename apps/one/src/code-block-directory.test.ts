import { expect, test } from 'bun:test'
import type { ReportTrigger } from '@waku/client'
import {
  codeTurnTasks,
  codePathTokens,
  codeRunDirectory,
  prioritizeCodeProjects,
} from './code-block-directory'

const roots = [
  { id: 'a', path: '/dev/app' },
  { id: 'b', path: '/dev/app/sub' },
  { id: 'c', path: '/dev/web' },
]
const tasks = [
  { id: 'first', project_id: 'a', workspace: { kind: 'worktree', path: '/wt', name: 'wt' } },
  { id: 'other', project_id: 'a', workspace: { kind: 'local' } },
  { id: 'web', project_id: 'c', workspace: { kind: 'local' } },
  {
    id: 'taken',
    project_id: 'b',
    workspace: { kind: 'worktree', path: '/old', name: 'old', adoptedBy: 'new' },
  },
  { id: 'pending', project_id: 'b', workspace: { kind: 'newWorktree' } },
] as const

test('clicked sender leads, followed by triggers and senders from only this turn', () => {
  const source = { turn_id: 't', sent_by_task: 'first' }
  expect(
    codeTurnTasks(source, [
      { turn_id: 'else', sent_by_task: 'ignore' },
      { turn_id: 't', report_trigger: { employee: 'web' } as ReportTrigger, sent_by_task: 'other' },
      source,
    ]),
  ).toEqual(['first', 'web', 'other'])
  expect(codeTurnTasks({ turn_id: null }, [{ turn_id: null, sent_by_task: 'ignore' }])).toEqual([])
})

test('same-project senders prefer the first live checkout over any paths in code', () => {
  expect(
    codeRunDirectory(
      roots,
      tasks,
      ['first', 'other'],
      '',
      '/dev/web/x',
      null,
      null,
      (p, dir) => dir && p === '/wt',
    ),
  ).toEqual({ directory: '/wt' })
  expect(
    codeRunDirectory(roots, tasks, ['first', 'other'], '', '', null, null, (p) => p !== '/wt'),
  ).toEqual({ directory: '/dev/app' })
})

test('several task projects need an explicit selection with candidates first', () => {
  const result = codeRunDirectory(
    roots,
    tasks,
    ['web', 'first', 'other'],
    '/dev/app/sub',
    '',
    null,
    '/boss',
    () => true,
  )
  expect(result).toEqual({ candidates: ['c', 'a'] })
  if ('candidates' in result)
    expect(prioritizeCodeProjects(roots, result.candidates).map((row) => row.id)).toEqual([
      'c',
      'a',
      'b',
    ])
})

test('skip missing, transferred and pending worktrees and match the deepest complete root', () => {
  expect(
    codeRunDirectory(
      roots,
      tasks,
      ['missing', 'taken', 'pending'],
      '/dev/apple',
      '~/app/sub/main:2:4',
      '/dev',
      null,
      () => true,
    ),
  ).toEqual({ directory: '/dev/app/sub' })
})

test('prose and block have independent budgets and paths lose line and column suffixes', () => {
  expect(codePathTokens('run "scripts/x.ts:12:2", then [./other/file:3];')).toEqual([
    'run',
    'scripts/x.ts',
    'then',
    './other/file',
  ])
  expect(
    codeRunDirectory(
      roots,
      [],
      [],
      'word '.repeat(32) + '/dev/web',
      './src/a.ts:4',
      null,
      null,
      (p) => p === '/dev/app/src/a.ts',
    ),
  ).toEqual({ directory: '/dev/app' })
})

test('relative files can select multiple projects after a prose reference', () => {
  expect(
    codeRunDirectory(roots, [], [], '/dev/web', './src/main', null, null, (p) =>
      p.endsWith('/src/main'),
    ),
  ).toEqual({ candidates: ['c', 'a', 'b'] })
})

test('ignore flags, URLs and traversal and use the private workspace or picker', () => {
  for (const fallback of [null, '/boss']) {
    expect(
      codeRunDirectory(
        roots,
        [],
        [],
        '--config=a/b https://dev/app ../file a/../b ~/app',
        'run',
        null,
        fallback,
        () => {
          throw Error('unexpected path')
        },
      ),
    ).toEqual(fallback ? { directory: fallback } : { candidates: [] })
  }
})

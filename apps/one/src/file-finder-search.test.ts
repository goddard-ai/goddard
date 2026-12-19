import { expect, test } from 'bun:test'
import type { Project } from '@waku/client'
import {
  fileFinderMatchRanges,
  fileFinderTarget,
  fileFinderPreviewTarget,
  rankFileFinderResults,
  rankFinderProjects,
} from './file-finder-search'

test('planned task selections open their base, never the live checkout', () => {
  expect(fileFinderPreviewTarget('/repo/sub', '/repo', 'a.ts', 'feature', 'feature')).toEqual({
    path: 'sub/a.ts',
    source: 'base',
    ref: 'feature',
  })
  expect(fileFinderPreviewTarget('/repo', '/repo', 'a.ts', null, 'origin/main')).toEqual({
    path: 'a.ts',
    source: 'base',
    ref: 'origin/main',
  })
  expect(fileFinderPreviewTarget('/repo', '/repo', 'a.ts', null, undefined)).toBeNull()
  expect(fileFinderPreviewTarget('/other', '/repo', 'a.ts', 'feature', 'feature')).toBeNull()
  expect(fileFinderPreviewTarget('/repo', '/repo', 'a.ts', undefined, undefined)).toEqual({
    path: 'a.ts',
    source: 'worktree',
  })
  expect(fileFinderPreviewTarget('/repo', '/repo', 'a.ts', 'main', 'main', true)).toEqual({
    path: 'a.ts',
    source: 'base',
    ref: 'main',
    linked: true,
  })
})

test('keeps project scope while mapping paths to the Git editor', () => {
  expect(fileFinderTarget('/repo/subdir', '/repo', 'src/a.ts')).toEqual({
    path: 'subdir/src/a.ts',
    source: 'worktree',
  })
  expect(fileFinderTarget('C:\\repo\\subdir', 'C:\\repo', 'a.ts')).toEqual({
    path: 'subdir/a.ts',
    source: 'worktree',
  })
  expect(fileFinderTarget('/project', null, 'a.ts')).toEqual({
    path: 'a.ts',
    source: 'worktree',
    root: '/project',
  })
  expect(fileFinderTarget('/repo-other', '/repo', 'a.ts').root).toBe('/repo-other')
  expect(fileFinderTarget('/repo\\sibling', '/repo', 'a.ts').root).toBe('/repo\\sibling')
  expect(fileFinderTarget('/repo/dir\\suffix', '/repo', 'a.ts').path).toBe('dir\\suffix/a.ts')
  expect(fileFinderTarget('/repo/dir\\', '/repo', 'a.ts').path).toBe('dir\\/a.ts')
})

test('finds files by fuzzy path while excluding directories', async () => {
  const entries = [
    { path: 'src/', is_dir: true },
    { path: 'src/main.ts', is_dir: false },
    { path: 'docs/main.md', is_dir: false },
    { path: 'src/migration.ts', is_dir: false },
  ]
  const found = await rankFileFinderResults(entries, 'smain', () => true)
  expect(found?.map((entry) => entry.path)).toContain('src/main.ts')
  expect(found?.every((entry) => !entry.is_dir)).toBe(true)
  expect(await rankFileFinderResults(entries, 'no such file', () => true)).toEqual([])
})

test('bounds results and stops an obsolete search', async () => {
  const entries = Array.from({ length: 3000 }, (_, i) => ({
    path: `src/file-${i}.ts`,
    is_dir: false,
  }))
  expect((await rankFileFinderResults(entries, 'file', () => true))?.length).toBe(60)
  let calls = 0
  expect(await rankFileFinderResults(entries, 'file', () => ++calls < 2)).toBeNull()
})

test('highlights the same contiguous or fuzzy path characters used by ranking', () => {
  const path = 'src/main.ts'
  const fragments = (query: string) =>
    fileFinderMatchRanges(path, query).map(([start, end]) => path.slice(start, end))
  expect(fragments('MAIN')).toEqual(['main'])
  expect(fragments('smain')).toEqual(['s', 'main'])
  expect(fragments('missing')).toEqual([])
  expect(fragments('')).toEqual([])
  const unicode = 'src/😀-file.ts'
  const ranges = fileFinderMatchRanges(unicode, '😀f')
  expect(ranges.map(([start, end]) => unicode.slice(start, end))).toEqual(['😀', 'f'])
})

test('project search uses name and path and preserves recent order when empty', () => {
  const projects = [
    { id: 'a', name: 'Goddard', path: '/work/desktop' },
    { id: 'b', name: 'One', path: '/work/framework' },
  ] as Project[]
  expect(rankFinderProjects(projects, '').map((project) => project.id)).toEqual(['a', 'b'])
  expect(rankFinderProjects(projects, 'framework').map((project) => project.id)).toEqual(['b'])
  expect(rankFinderProjects(projects, 'gdrd').map((project) => project.id)).toEqual(['a'])
  expect(rankFinderProjects(projects, 'unknown')).toEqual([])
})

test('project search keeps identical local and remote project IDs separately', () => {
  const projects = [
    { id: 'shared', name: 'App', path: '/repo', owner: { kind: 'local' } },
    { id: 'shared', name: 'App', path: '/repo', owner: { kind: 'remote', hostId: 'host' } },
  ]
  expect(rankFinderProjects(projects, 'app')).toEqual(projects)
})

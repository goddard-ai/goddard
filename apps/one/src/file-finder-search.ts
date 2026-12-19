import type { FileEntry, Project } from '@waku/client'
import { fuzzyScore } from '@waku/client/fuzzy-search'
import type { GitFileTarget } from './git-file-content'

export function isWindowsWorkspacePath(path: string): boolean {
  return /^[a-z]:[\\/]/i.test(path) || path.startsWith('\\\\')
}

/** Rank a preordered recent-project list without changing its original order on ties. */
export function rankFinderProjects<T extends Pick<Project, 'name' | 'path'>>(
  projects: readonly T[],
  query: string,
): T[] {
  const ranked = projects.flatMap((project, index) => {
    const name = fuzzyScore(query, project.name)
    const path = fuzzyScore(query, project.path)
    if (name == null && path == null) return []
    return [{ project, index, score: Math.max(name ?? -Infinity, path ?? -Infinity) }]
  })
  if (query.trim()) ranked.sort((a, b) => b.score - a.score || a.index - b.index)
  return ranked.slice(0, query.trim() ? 50 : 10).map(({ project }) => project)
}

/** Keep the finder inside the selected workspace while sharing Git editor drafts. */
export function fileFinderTarget(
  cwd: string,
  repository: string | null,
  path: string,
): GitFileTarget {
  const windowsPath = isWindowsWorkspacePath(cwd)
  const trailing = windowsPath ? /[\\/]+$/ : /\/+$/
  const workspace = cwd.replace(trailing, '') || '/'
  const repo = repository?.replace(trailing, '') || (repository ? '/' : null)
  if (repo === workspace) return { path, source: 'worktree' }
  if (repo === '/' && workspace.startsWith('/'))
    return { path: `${workspace.slice(1)}/${path}`, source: 'worktree' }
  if (
    repo &&
    (workspace.startsWith(`${repo}/`) || (windowsPath && workspace.startsWith(`${repo}\\`)))
  ) {
    const prefix = workspace.slice(repo.length + 1)
    return {
      path: `${windowsPath ? prefix.replace(/\\/g, '/') : prefix}/${path}`,
      source: 'worktree',
    }
  }
  return { path, source: 'worktree', root: cwd }
}

/** A planned worktree has no writable checkout yet; open the listed base. */
export function fileFinderPreviewTarget(
  cwd: string,
  repository: string | null,
  path: string,
  baseRef: string | null | undefined,
  plannedRef: string | undefined,
  linked = false,
): GitFileTarget | null {
  const target = fileFinderTarget(cwd, repository, path)
  if (baseRef === undefined) return target
  if (!plannedRef || target.root) return null
  return { ...target, source: 'base', ref: plannedRef, ...(linked ? { linked: true } : {}) }
}

/** Return UTF-16 ranges matching the same contiguous-first search used for ranking. */
export function fileFinderMatchRanges(path: string, query: string): Array<[number, number]> {
  const needle = query.trim().toLocaleLowerCase()
  if (!needle) return []
  let lowered = ''
  const offsets: Array<[number, number]> = []
  for (let start = 0; start < path.length;) {
    const character = String.fromCodePoint(path.codePointAt(start)!)
    const end = start + character.length
    const lower = character.toLocaleLowerCase()
    lowered += lower
    for (let index = 0; index < lower.length; index++) offsets.push([start, end])
    start = end
  }
  // Some locales apply context-sensitive case folding. Avoid highlighting
  // the wrong characters when per-character offsets cannot represent it.
  if (lowered !== path.toLocaleLowerCase()) return []
  const positions: number[] = []
  const contiguous = lowered.indexOf(needle)
  if (contiguous >= 0) {
    for (let index = 0; index < needle.length; index++) positions.push(contiguous + index)
  } else {
    let index = 0
    for (let position = 0; position < lowered.length && index < needle.length; position++) {
      if (lowered[position] === needle[index]) {
        positions.push(position)
        index++
      }
    }
    if (index !== needle.length) return []
  }
  const ranges: Array<[number, number]> = []
  for (const position of positions) {
    const next = offsets[position]!
    const last = ranges.at(-1)
    if (last && next[0] <= last[1]) last[1] = Math.max(last[1], next[1])
    else ranges.push([...next])
  }
  return ranges
}

/** Rank in bounded batches so a large project does not block input. */
export async function rankFileFinderResults(
  entries: readonly FileEntry[],
  query: string,
  active: () => boolean,
): Promise<FileEntry[] | null> {
  let best: { entry: FileEntry; score: number }[] = []
  for (let start = 0; start < entries.length; start += 512) {
    if (!active()) return null
    for (const entry of entries.slice(start, start + 512)) {
      if (entry.is_dir) continue
      const score = fuzzyScore(query, entry.path)
      if (score != null) best.push({ entry, score })
    }
    best.sort((a, b) => b.score - a.score || a.entry.path.localeCompare(b.entry.path))
    best = best.slice(0, 60)
    await new Promise<void>((resolve) => setTimeout(resolve, 0))
  }
  return active() ? best.map(({ entry }) => entry) : null
}

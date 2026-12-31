import type { GitFileTarget } from './git-file-content'
import type { FileEditorScope } from './git-file-editors'
import { standaloneScope } from './standalone-terminal-hosts'
import type { TerminalHost } from './terminal-layout'
import { isWindowsWorkspacePath } from './file-finder-search'
import { paneGroup, paneIds, type PaneTree } from './terminal-panes'

// Finder paths inside a repository are already repository-relative. Share
// those editors with Git even when the shell is in a subdirectory. Explicit
// roots (including non-repository files) stay tied to the directory listed.
export function terminalFileScope(
  pane: string,
  host: TerminalHost | undefined,
  local: string,
  cwd: string,
  privateTask: boolean,
  selection?: { target: GitFileTarget; repository: string | null },
): FileEditorScope {
  return {
    daemon: host ? standaloneScope(host) : local,
    cwd: selection?.target.root ? cwd : selection?.repository ?? cwd,
    taskId: 'terminal:' + pane,
    privateTask,
  }
}

type Shell = {
  id: string
  owner?: string
  cwd: string
  launchDirectory?: string
  shell: { workingDirectory: string }
}

/** Only a full-width terminal owns the files panel. A dock remains part of its task. */
export function terminalFileRoot(
  selected: string | null,
  groups: PaneTree[],
  terminals: readonly Shell[],
  zoom: string | null,
  focus: string | null,
) {
  if (!selected) return null
  const panes = paneIds(paneGroup(groups, selected))
  const id = zoom && panes.includes(zoom) ? zoom : focus && panes.includes(focus) ? focus : selected
  const terminal = terminals.find((row) => row.id === id)
  if (!terminal) return null
  const path = terminal.shell.workingDirectory || terminal.launchDirectory || terminal.cwd
  if (!path || path.includes('\0') || (!path.startsWith('/') && !isWindowsWorkspacePath(path)))
    return null
  return {
    pane: id,
    path,
    owner: terminal.owner,
    scope: JSON.stringify(['terminal', selected, id, path, terminal.owner ?? null]),
  }
}

// A standalone PTY can cover a task on a different machine. Only use
// projects from the pane's original host, preferring the closest ancestor.
export function terminalTaskProject<T extends { path: string; remote?: { hostId: string } }>(
  projects: readonly T[],
  cwd: string,
  hostId: string | undefined,
) {
  const normalize = (value: string) =>
    isWindowsWorkspacePath(value) ? value.replaceAll('\\', '/') : value
  const path = normalize(cwd)
  if (path.split('/').some((part) => part === '..' || part === '.')) return
  let selected: T | undefined
  let depth = -1
  for (const project of projects) {
    if (!project.path || project.remote?.hostId !== hostId) continue
    const root = normalize(project.path).replace(/\/+$/, '')
    if (path !== root && !path.startsWith(root + '/')) continue
    if (root.length < depth) continue
    selected = root.length === depth ? undefined : project
    depth = root.length
  }
  return selected
}

import type { DiffLine } from './diff-presentation'
import type { CommitRequest } from './git-commit-overview-state'
import { gitRevealPath } from './git-reveal'

const editors = new Set(['vscode', 'cursor', 'zed', 'devin', 'xcode', 'android-studio'])
export function preferredFileApp<T extends { id: string }>(apps: T[], saved: string | null) {
  const preferred = apps.find((app) => app.id === saved)
  if (preferred && editors.has(preferred.id)) return preferred
  return apps.find((app) => editors.has(app.id)) ?? preferred
}

export function editorLineURL(id: string, path: string, line?: number) {
  if (!line || !['vscode', 'cursor', 'zed', 'devin'].includes(id)) return null
  const scheme = id === 'devin' ? 'windsurf' : id
  const encoded = path
    .split('/')
    .map((part) => encodeURIComponent(part).replaceAll('%3A', ':'))
    .join('/')
  return scheme + '://file' + encoded + ':' + line
}

export function editorLine(line: DiffLine) {
  return line.kind === 'hunk' || line.kind === 'gap' ? null : (line.newLine ?? line.oldLine)
}

export async function commitEditorPath(
  request: Pick<CommitRequest, 'local' | 'client' | 'cwd'>,
  path: string,
  current: () => boolean,
) {
  if (!request.local || !current()) return null
  const absolute = await gitRevealPath(request.client, request.cwd, path)
  return current() ? absolute : null
}

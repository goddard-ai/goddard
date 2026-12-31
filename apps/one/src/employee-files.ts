import type { AgentSession, WakuClient } from '@waku/client'
import type { GitFileTarget } from './git-file-content'
import type { FileEditorScope } from './git-file-editors'
import {
  activityFileTarget,
  transcriptFilePath,
  transcriptReferencePath,
} from './file-finder-links'
import { openEmployeeTab } from './employee-panel'
import { closePanelTab, panelDocument, type PanelTab, type PanelTabs } from './panel-tabs'
import { transcriptFileLink } from './transcript-file-link'
import { workspaceEditorTarget } from './workspace-tree-data'

type Employee = Pick<AgentSession, 'id' | 'project_id' | 'incognito' | 'archived_at' | 'workspace'>
export function employeeFileOwner(task: Employee, projectPath: string | undefined, daemon: string) {
  const workspace = task.workspace
  if (
    task.archived_at != null ||
    workspace?.kind === 'newWorktree' ||
    (workspace?.kind === 'worktree' && workspace.adoptedBy)
  )
    return
  const cwd = workspace?.kind === 'worktree' ? workspace.path : projectPath
  if (!cwd) return
  const editor = { daemon, taskId: task.id, privateTask: !!task.incognito, cwd }
  return { editor, key: JSON.stringify([editor, task.project_id, workspace?.kind ?? 'local']) }
}
export type EmployeeFileOwner = NonNullable<ReturnType<typeof employeeFileOwner>>

// A turn may supply a daemon-resolved absolute reference. Older transcripts
// can contain ordinary relative Markdown links with a line or heading suffix.
export function employeeFileLink(
  owner: EmployeeFileOwner | undefined,
  url: string,
  local: boolean,
  resolved = false,
) {
  const raw = url.trim()
  const path = transcriptReferencePath(raw)
  const blocked = { kind: 'blocked' } as const
  if (!owner) return path || /^file:/i.test(raw) ? blocked : transcriptFileLink(null, raw, false)
  const { cwd } = owner.editor
  if (!path || transcriptFilePath(raw)) return transcriptFileLink(cwd, raw, local, resolved)
  const absolute = activityFileTarget(cwd, path)
  if (!absolute || raw.startsWith('\\\\')) return blocked
  const suffix = /#[^#]+$|(?::[1-9]\d*){1,2}$/.exec(raw)?.[0] ?? ''
  return transcriptFileLink(cwd, absolute + suffix, false)
}

export async function employeeDocument(
  client: WakuClient,
  owner: EmployeeFileOwner,
  link: Extract<ReturnType<typeof transcriptFileLink>, { kind: 'file' }>,
  current: () => boolean,
) {
  if (!current()) return
  const editor = link.standalone ? { ...owner.editor, cwd: link.target.root } : owner.editor
  const target = link.standalone
    ? link.target
    : await workspaceEditorTarget(client, editor.cwd, link.target)
  if (current()) return { editor, target }
}

export function openEmployeeDocument(
  state: PanelTabs,
  scope: string,
  checkout: string,
  editor: FileEditorScope,
  target: GitFileTarget,
): PanelTabs {
  const document = panelDocument(scope, checkout, target)
  const tab: PanelTab = {
    ...document,
    kind: 'employeeFile',
    checkout,
    editor,
    file: { owner: checkout, target },
  }
  return openEmployeeTab(state, tab)
}

export function retainEmployeeDocuments(
  state: PanelTabs,
  scope: string,
  owner: (id: string) => EmployeeFileOwner | undefined,
) {
  return state.tabs.reduce(
    (next, tab) =>
      tab.scope === scope &&
      tab.kind === 'employeeFile' &&
      owner(tab.editor.taskId)?.key !== tab.checkout
        ? closePanelTab(next, tab)
        : next,
    state,
  )
}

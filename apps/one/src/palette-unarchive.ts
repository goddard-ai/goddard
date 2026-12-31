import type { ProjectName } from './project-display-names'
import type { AgentSession, Project } from '@waku/client'
import type { ArchiveSource } from './archived-settings'
import { desktopText, type DesktopLocale } from './desktop-language'
import type { createRemoteDaemons } from './remote-daemons'
import { paletteTaskTitle, paletteTaskMatch } from './palette-task-search'
import type { RemotePaletteTask } from './remote-palette'
import { sidebarTaskVisible } from './sidebar-tasks'

// Unarchive spans all projects, even when the sidebar is focused on one.
export function unarchiveResults(
  query: string,
  tasks: readonly AgentSession[],
  projects: readonly Project[],
  remoteTasks: ReadonlyMap<string, RemotePaletteTask>,
  projectName?: ProjectName,
) {
  const byId = new Map(projects.map((project) => [project.id, project]))
  const results = []
  for (const task of tasks) {
    if (
      task.archived_at == null ||
      task.boss_managed ||
      task.friend_peer_id ||
      !sidebarTaskVisible({ ...task, archived_at: null })
    )
      continue
    const remote = remoteTasks.get(task.id)
    const project = byId.get(task.project_id)
    const { label, detail, rank } = paletteTaskMatch(query, task, project, remote, projectName)
    if (rank != null)
      results.push({ id: task.id, task, label, detail, rank, recency: task.archived_at, remote })
  }
  return results.sort((a, b) => b.rank - a.rank || b.recency - a.recency).slice(0, 20)
}

export type PaletteArchive = { task: AgentSession; remote?: RemotePaletteTask }

export function undoArchiveDetail(receipts: readonly AgentSession[], locale: DesktopLocale) {
  if (receipts.length === 1) return paletteTaskTitle(receipts[0]!)
  return desktopText(locale, 'command_palette.undo_archive_count', { count: receipts.length })
}

// Palette IDs are scoped for ranking. Resolve the original archive receipt
// before restoring it, without visiting the task or changing the active host.
export async function resolvePaletteArchive(
  { task, remote }: PaletteArchive,
  sources: () => ArchiveSource[],
  remotes?: Pick<ReturnType<typeof createRemoteDaemons>, 'connect' | 'identityFor'>,
) {
  const target = remote?.target
  const host = target?.hostId
  const changed = 'The archived task changed. Search again.'
  if (target) {
    if (!target.archive || !remotes || remotes.identityFor(target.hostId) !== target.identity ||
        target.archive.at !== task.archived_at || target.archive.revision !== (task.metadata_revision ?? 0))
      throw new Error(changed)
    if (!remote?.client?.connected) await remotes.connect(target.hostId, true)
    if (remotes.identityFor(target.hostId) !== target.identity) throw new Error(changed)
  }
  const source = sources().find(row => row.hostId === host)
  if (!source?.current()) throw new Error('The archive connection changed.')
  const original = source.tasks.find(row => row.id === (target?.sessionId ?? task.id))
  if (!original || original.project_id !== (target?.projectId ?? task.project_id) ||
      original.archived_at == null || original.archived_at !== task.archived_at ||
      (original.metadata_revision ?? 0) !== (task.metadata_revision ?? 0))
    throw new Error(changed)
  return { source, task: original }
}

import type { AgentSession } from '@waku/client'
import { remoteCheckoutCurrent, remoteGitTarget } from './remote-git'

type Catalog = {
  sessions: readonly Pick<
    AgentSession,
    'id' | 'archived_at' | 'project_id' | 'workspace' | 'incognito'
  >[]
  projects: readonly { id: string; path: string }[]
}

// Rush covers another task. Never resolve Git ownership from the selected pane.
export function rushCheckout(
  task: Pick<AgentSession, 'id' | 'project_id'>,
  owner: { hostId: string } | { daemon: string },
  catalog: () => Catalog | null | undefined,
) {
  function read() {
    const snapshot = catalog()
    const row = snapshot?.sessions.find((item) => item.id === task.id)
    if (!snapshot || !row || row.archived_at != null || row.project_id !== task.project_id)
      return null
    const target = remoteGitTarget('hostId' in owner ? owner.hostId : '', row, snapshot.projects)
    return target && 'daemon' in owner ? { ...target, daemon: owner.daemon } : target
  }
  const target = read()
  return target && { target, current: () => remoteCheckoutCurrent(target, read()) }
}

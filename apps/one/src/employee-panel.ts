import type { AgentSession } from '@waku/client'
import type { BossPanels } from './boss-panel-state'
import type { ChatRow } from './managed-chats'
import { resumeAtLiveTail, type TranscriptPosition } from './transcript-position'
import { closePanelTab, type PanelTab, type PanelTabs } from './panel-tabs'

type Session = Pick<
  AgentSession,
  | 'id'
  | 'project_id'
  | 'boss_managed'
  | 'planning'
  | 'side_chat_of'
  | 'friend_peer_id'
  | 'archived_at'
  | 'title'
>
export type EmployeeTab = Extract<PanelTab, { kind: 'employee' }>
export type ChatPanelTab = Extract<PanelTab, { kind: 'employee' | 'sideChat' }>
export function employeePanelTarget(
  enabled: boolean,
  panels: BossPanels | null,
  rows: readonly ChatRow[],
  sessions: readonly Session[],
  taskId: string,
  name?: string,
  messageId?: string,
) {
  if (!enabled || !panels || taskId === panels.counselId) return
  const boss = rows.find((row) => row.role === 'boss')
  if (!boss?.sessionId || boss.sessionId === taskId || boss.identity?.id !== panels.identity) return
  const task = sessions.find((session) => session.id === taskId)
  if (
    !task ||
    (!task.boss_managed && !name) ||
    task.planning ||
    task.side_chat_of ||
    task.friend_peer_id ||
    (task.project_id === panels.identity && task.archived_at != null)
  )
    return
  const owner = sessions.find((session) => session.id === boss.sessionId)
  if (
    !owner?.boss_managed ||
    owner.archived_at != null ||
    owner.project_id !== panels.identity ||
    owner.planning
  )
    return
  const scope = panels.scope
  const tab: EmployeeTab = {
    kind: 'employee',
    scope,
    id: 'employee:' + scope + ':' + taskId,
    taskId,
    label: name || task.title,
    messageId,
    visit: crypto.randomUUID(),
  }
  return { bossId: owner.id, projectId: owner.project_id, tab }
}

// A second visit can carry a new transcript match. Keep the tab in place.
export function openEmployeeTab(
  state: PanelTabs,
  tab: Extract<PanelTab, { kind: 'employee' | 'employeeFile' | 'sideChat' }>,
): PanelTabs {
  const index = state.tabs.findIndex((item) => item.scope === tab.scope && item.id === tab.id)
  const tabs = state.tabs.slice()
  if (index < 0) tabs.push(tab)
  else tabs[index] = tab
  return { tabs, selected: { ...state.selected, [tab.scope]: tab.id } }
}

// A tab belongs to one Boss connection. Closing or replacing it releases its reading position.
const positions = new WeakMap<ChatPanelTab, TranscriptPosition>()

export function saveEmployeePosition(tab: ChatPanelTab, position: TranscriptPosition) {
  positions.set(tab, position)
}

export function employeeLanding(tab: ChatPanelTab, status?: AgentSession['status']) {
  const position = positions.get(tab)
  if (!position) return { match: tab.messageId }
  return { position: resumeAtLiveTail(position, status) ? undefined : position }
}

export function retainEmployeeTabs(
  state: PanelTabs,
  scope: string,
  sessions: readonly Pick<AgentSession, 'id'>[],
) {
  const employees = state.tabs.filter((tab) => tab.scope === scope && tab.kind === 'employee')
  if (!employees.length) return state
  const available = new Set(sessions.map((session) => session.id))
  return employees.reduce(
    (next, tab) =>
      tab.kind === 'employee' && !available.has(tab.taskId) ? closePanelTab(next, tab) : next,
    state,
  )
}

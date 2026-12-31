import { bossRequest, type AgentSession, type BossEmployee, type WakuClient } from '@waku/client'

export type RosterArchive = { type: 'plan' } | { type: 'cancelled'; employeeId: string }

export function dismissalKey(owner: string) {
  return 'goddard.one.dismissed-employees.v1.' + owner
}

export function readDismissals(storage: Pick<Storage, 'getItem'>, key: string) {
  const raw = storage.getItem(key)
  if (!raw) return []
  const ids: unknown = JSON.parse(raw)
  if (!Array.isArray(ids) || !ids.every((id) => typeof id === 'string'))
    throw new Error('Invalid employee sidebar preferences.')
  return ids as string[]
}

export function dismissEmployee(
  storage: Pick<Storage, 'getItem' | 'setItem'>,
  key: string,
  id: string,
) {
  const ids = new Set(readDismissals(storage, key))
  ids.add(id)
  storage.setItem(key, JSON.stringify([...ids]))
}

async function currentRoster(client: WakuClient, current: () => boolean) {
  if (!client.connected || !current()) throw new Error('The Boss connection changed.')
  const reply = await bossRequest(client, { type: 'view' })
  if (!current() || !client.connected || reply.type !== 'state')
    throw new Error('Could not confirm the current Boss roster.')
  return reply.state
}

export async function cancelQueuedEmployee(
  client: WakuClient,
  employee: BossEmployee,
  current: () => boolean,
) {
  const state = await currentRoster(client, current)
  const { sessionId } = employee
  const latest = state.employees.find((row) => row.sessionId === sessionId)
  if (
    employee.state !== 'queued' ||
    latest?.state !== 'queued' ||
    latest.identity.id !== employee.identity.id
  )
    throw new Error('This employee is no longer queued.')
  if (!client.connected || !current()) throw new Error('The Boss connection changed.')
  const result = await bossRequest(client, { type: 'control', sessionId, action: { type: 'stop' } })
  if (!current() || !client.connected || result.type !== 'saved')
    throw new Error('Could not confirm the queued cancellation.')
}

export async function checkRosterArchive(
  client: WakuClient,
  task: AgentSession,
  scope: RosterArchive,
  current: () => boolean,
) {
  if (!task.boss_managed || task.side_chat_of || task.friend_peer_id || task.archived_at != null)
    throw new Error('This task cannot be archived from the Boss sidebar.')
  const roster = await currentRoster(client, current)
  if (scope.type === 'plan') {
    if (
      !task.planning ||
      task.planning.finalizedAt != null ||
      roster.planning.some((plan) => plan.sessionId === task.id && plan.finalizedAt != null)
    )
      throw new Error('The planning session changed.')
    return
  }
  const employee = roster.employees.find((row) => row.sessionId === task.id)
  if (task.planning || !employee?.expired || employee.identity.id !== scope.employeeId)
    throw new Error('The employee changed after cancellation.')
}

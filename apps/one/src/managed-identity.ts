import {
  bossRequest,
  type BossIdentity,
  type BossOperation,
  type BossState,
  type WakuClient,
} from '@waku/client'
import type { ChatRole } from './managed-chats'

export type ManagedMember = {
  role: ChatRole | 'employee'
  sessionId: string
  identity: BossIdentity
  jobTitle?: string
}

export function managedMembers(state: BossState, counselEnabled: boolean) {
  const members: Record<string, ManagedMember> = {}
  for (const { sessionId, identity, jobTitle } of state.employees ?? []) {
    members[sessionId] = { role: 'employee', sessionId, identity, jobTitle }
  }
  const counsel = state.counsel
  if (counselEnabled && counsel?.sessionId && counsel.identity) {
    members[counsel.sessionId] = {
      role: 'counsel',
      sessionId: counsel.sessionId,
      identity: counsel.identity,
    }
  }
  if (state.sessionId)
    members[state.sessionId] = {
      role: 'boss',
      sessionId: state.sessionId,
      identity: state.identity,
    }
  return members
}

export type IdentityChange = { type: 'rename'; name: string } | { type: 'regenerateAvatar' }

function identityOperation(
  { role, sessionId, identity }: ManagedMember,
  change: IdentityChange,
): BossOperation | undefined {
  if (change.type === 'rename') {
    const name = change.name.trim()
    if (!name || name === identity.name) return
    if (role === 'employee') return { type: 'renameEmployee', sessionId, name }
    if (role === 'counsel') return { type: 'counsel', action: { type: 'rename', name } }
    return { type: 'rename', name }
  }
  if (role === 'counsel') return { type: 'counsel', action: { type: 'regenerateAvatar' } }
  return { type: 'regenerateAvatar', sessionId: role === 'boss' ? null : sessionId }
}

// Leadership operations target the daemon's current identity implicitly.
// Verify the displayed member before writing and never retry a face change.
export async function changeManagedIdentity(
  client: WakuClient,
  member: ManagedMember,
  change: IdentityChange,
  current: () => boolean,
) {
  const operation = identityOperation(member, change)
  if (!operation || !current() || !client.connected) return
  const settings = await client.request({ type: 'getSettings' })
  if (!current() || !client.connected) return
  if (
    settings.type !== 'settings' ||
    !settings.settings.boss_experiment_enabled ||
    (member.role === 'counsel' && !settings.settings.counsel_experiment_enabled)
  )
    return
  const view = await bossRequest(client, { type: 'view' })
  if (!current() || !client.connected) return
  const latest =
    view.type === 'state'
      ? managedMembers(view.state, settings.settings.counsel_experiment_enabled)[member.sessionId]
      : undefined
  if (
    !latest ||
    latest.role !== member.role ||
    latest.identity.id !== member.identity.id ||
    (change.type === 'rename'
      ? latest.identity.name !== member.identity.name
      : latest.identity.avatarSeed !== member.identity.avatarSeed)
  )
    throw new Error('The managed identity changed. Review it and try again.')
  const reply = await bossRequest(client, operation)
  if (!current() || !client.connected) return
  if (reply.type !== (member.role === 'counsel' ? 'counsel' : 'state'))
    throw new Error('Could not update the managed identity.')
}

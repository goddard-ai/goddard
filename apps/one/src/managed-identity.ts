import {
  bossRequest,
  type BossIdentity,
  type BossOperation,
  type BossState,
  type WakuClient,
} from '@waku/client'
import { assignmentLookup, type Assignment } from './employee-assignment'
import type { ChatRole } from './managed-chats'

export type ManagedMember = {
  role: ChatRole | 'employee'
  sessionId: string
  identity: BossIdentity
  jobTitle?: string
  assignment?: Assignment
  blockedAttempt?: string
  rotation?: NonNullable<BossState['rotation']>
}

export type EmployeeRecipient = {
  sessionId: string
  identity: BossIdentity
  reason?: string | null
  successorId?: string | null
  retired: boolean
}

// Retired employee conversations retain their destination chip without
// rejoining the active roster or exposing its edit controls.
export function employeeRecipients(state: BossState) {
  const recipients: Record<string, EmployeeRecipient> = {}
  function add(employee: BossState['employees'][number], retired: boolean) {
    const { sessionId, identity } = employee
    const control = state.employeePromptControls?.[sessionId]
    recipients[sessionId] = {
      sessionId,
      identity,
      retired,
      reason: control?.reason,
      successorId: control?.successorId,
    }
  }
  for (const employee of state.retiredEmployees ?? []) add(employee, true)
  for (const employee of state.employees ?? []) add(employee, false)
  return recipients
}

export function managedMembers(state: BossState, counselEnabled: boolean) {
  const members: Record<string, ManagedMember> = {}
  const assignmentFor = assignmentLookup(state)
  for (const employee of state.employees ?? []) {
    const { sessionId, identity, jobTitle, planBinding, planReadiness } = employee
    members[sessionId] = {
      role: 'employee',
      sessionId,
      identity,
      jobTitle,
      assignment: assignmentFor(employee),
      blockedAttempt:
        planBinding && planReadiness?.phase === 'blocked'
          ? JSON.stringify([
              planBinding.ownerId,
              planBinding.planId,
              planBinding.revisionId,
              planBinding.contentDigest,
              planReadiness.attempt,
              planReadiness.runtimeGeneration,
            ])
          : undefined,
    }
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
      rotation:
        state.rotation?.phase === 'delayed' || state.rotation?.phase === 'paused'
          ? state.rotation
          : undefined,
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

async function checkedMember(client: WakuClient, member: ManagedMember, current: () => boolean) {
  if (!current() || !client.connected) return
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
  if (!latest || latest.role !== member.role || latest.identity.id !== member.identity.id)
    throw new Error('The managed identity changed. Review it and try again.')
  return latest
}

export async function retryBossRotation(
  client: WakuClient,
  member: ManagedMember,
  current: () => boolean,
) {
  const expected = member.rotation
  if (member.role !== 'boss' || expected?.phase !== 'paused') return
  const latest = await checkedMember(client, member, current)
  if (!latest || !current() || !client.connected) return
  const status = latest.rotation
  // The wire command is scoped only by daemon. Never retry a different handoff.
  if (
    status?.phase !== 'paused' ||
    status.generation !== expected.generation ||
    status.rotationId !== expected.rotationId ||
    status.since !== expected.since
  )
    return
  const result = await bossRequest(client, { type: 'retryRotation' })
  if (!current() || !client.connected) return
  return result.type === 'state' ? 'refreshed' : 'unexpected'
}

export async function retryPlanDelivery(
  client: WakuClient,
  member: ManagedMember,
  current: () => boolean,
) {
  if (member.role !== 'employee' || !member.blockedAttempt) return
  const latest = await checkedMember(client, member, current)
  if (!latest || !current() || !client.connected) return
  if (latest.blockedAttempt !== member.blockedAttempt)
    throw new Error('The blocked plan delivery changed. Review the current assignment.')
  const reply = await bossRequest(client, { type: 'retryPlanReview', sessionId: member.sessionId })
  if (!current() || !client.connected) return
  if (reply.type !== 'saved') throw new Error('Could not queue plan delivery.')
  return true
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
  const latest = await checkedMember(client, member, current)
  if (!latest || !current() || !client.connected) return
  if (
    change.type === 'rename'
      ? latest.identity.name !== member.identity.name
      : latest.identity.avatarSeed !== member.identity.avatarSeed
  )
    throw new Error('The managed identity changed. Review it and try again.')
  const reply = await bossRequest(client, operation)
  if (!current() || !client.connected) return
  if (reply.type !== (member.role === 'counsel' ? 'counsel' : 'state'))
    throw new Error('Could not update the managed identity.')
}

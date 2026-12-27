import { pendingGitOperation } from './git-operation'
import type { AgentSession, WakuClient } from '@waku/client'
import { proxy } from 'onyxia/valtio'

type Owner = {
  daemon: string
  taskId: string
  cwd: string
  historyGeneration: number
  incognito: boolean
}

export type LandingFollowUp = Owner & {
  id: number
  base: string
  phase: 'push' | 'pushing' | 'queued' | 'archive'
}

// Ephemeral, like the desktop suggestion slot. Never recreate a push or archive
// request from a historical landing receipt.
const slots = new WeakMap<WakuClient, typeof empty>()
const empty = proxy<{ offer: LandingFollowUp | null }>({ offer: null })
let sequence = 0
export function landingFollowUp(client: WakuClient | null) {
  if (!client) return empty
  let slot = slots.get(client)
  if (!slot) {
    slot = proxy<{ offer: LandingFollowUp | null }>({ offer: null })
    slots.set(client, slot)
  }
  return slot
}

export function offerLandedPush(client: WakuClient, owner: Owner, base: string) {
  const { daemon, taskId, cwd, historyGeneration, incognito } = owner
  landingFollowUp(client).offer = {
    daemon,
    taskId,
    cwd,
    historyGeneration,
    incognito,
    base,
    id: ++sequence,
    phase: 'push',
  }
}

export function matchesFollowUp(task: AgentSession, offer: LandingFollowUp) {
  return (
    task.id === offer.taskId &&
    task.workspace?.kind === 'worktree' &&
    !task.workspace.adoptedBy &&
    task.workspace.path === offer.cwd &&
    task.archived_at == null &&
    (task.history_generation ?? 0) === offer.historyGeneration &&
    !!task.incognito === offer.incognito
  )
}

export function clearLandingFollowUp(client: WakuClient, taskId: string) {
  const slot = landingFollowUp(client)
  if (slot.offer?.taskId === taskId) slot.offer = null
}

export function beginFollowUpPush(client: WakuClient, cwd: string, base: string) {
  const slot = landingFollowUp(client)
  const offer = slot.offer
  if (offer?.phase !== 'push' || offer.cwd !== cwd || offer.base !== base) return
  offer.phase = 'pushing'
  return (success: boolean) => {
    if (slot.offer !== offer) return
    const queued = offer.phase === 'queued'
    offer.phase = success ? 'archive' : 'push'
    if (queued && success) {
      const archive = queuedArchives.get(offer)
      // Let the owning Git operation finish before invoking the archive flow.
      if (archive)
        void Promise.resolve(pendingGitOperation(JSON.stringify([offer.daemon, cwd]))).then(() => {
          if (slot.offer === offer && offer.phase === 'archive' && archive()) slot.offer = null
        })
    }
    queuedArchives.delete(offer)
  }
}

const queuedArchives = new WeakMap<LandingFollowUp, () => boolean>()

export function acceptArchive(
  client: WakuClient,
  expected: LandingFollowUp,
  archive: () => boolean,
) {
  const slot = landingFollowUp(client)
  const offer = slot.offer
  if (!offer || offer.id !== expected.id || offer.phase !== expected.phase) return
  if (offer.phase === 'pushing') {
    queuedArchives.set(offer, archive)
    offer.phase = 'queued'
  } else if (offer.phase === 'archive' && archive()) slot.offer = null
}

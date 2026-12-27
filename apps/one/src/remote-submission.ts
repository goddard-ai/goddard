import type { ComposerDraft, WakuClient } from '@waku/client'
import { validDraftPayload } from './legacy-saved-drafts'
import { populated, recoverSavedDraft, savedDraftKey } from './saved-drafts'
import type { createComposerDraftStore } from './composer-draft-store'
import { composerDraftTarget } from './composer-drafts'

type Store = ReturnType<typeof createComposerDraftStore>
type IDs = { taskId: string; turnId: string; messageId: string }
export type PendingSubmission = IDs & {
  continuation?: true
  draft: ComposerDraft
  created_at: number
  path: string
  worktreePath?: string
}
// The composer can remount while a send still owns this project.
const active = new Map<string, PendingSubmission>()
const watchers = new Map<string, Set<() => void>>()
const privateStores = new WeakMap<Store, Storage>()
function privateStorage(store: Store): Storage {
  let storage = privateStores.get(store)
  if (!storage) {
    const values = new Map<string, string>()
    storage = {
      get length() {
        return values.size
      },
      clear: () => values.clear(),
      key: (index) => [...values.keys()][index] ?? null,
      getItem: (key) => values.get(key) ?? null,
      setItem: (key, value) => {
        values.set(key, value)
      },
      removeItem: (key) => {
        values.delete(key)
      },
    }
    privateStores.set(store, storage)
  }
  return storage
}
const uuid = (value: unknown) =>
  typeof value === 'string' && /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/i.test(value)
function samePayload(a: Store['drafts'][string]['draft'], b: ComposerDraft) {
  return (
    (a.text ?? '') === (b.text ?? '') &&
    JSON.stringify(a.attachments ?? []) === JSON.stringify(b.attachments ?? []) &&
    JSON.stringify(a.annotations ?? []) === JSON.stringify(b.annotations ?? [])
  )
}

export function remoteSubmission(
  storage: Storage,
  owner: string,
  project: string,
  path: string,
  store: Store,
  sessionId?: string,
  privateTaskId?: string,
) {
  if (privateTaskId && sessionId) throw new Error('Invalid private submission target.')
  if (privateTaskId) storage = privateStorage(store)
  const key = privateTaskId
    ? 'goddard.remotePrivateFirstTurn.v1.' + JSON.stringify([owner, project, privateTaskId])
    : sessionId
      ? 'goddard.remoteSubmission.v1.' + JSON.stringify([owner, project, sessionId])
      : 'goddard.remoteFirstTurn.v1.' + JSON.stringify([owner, project])
  const target = privateTaskId
    ? composerDraftTarget({ id: privateTaskId, incognito: true }, project)
    : sessionId
      ? { id: sessionId }
      : { id: 'new:' + project, draftProjectId: project }
  function notify() {
    for (const listener of watchers.get(key) ?? []) listener()
  }
  function observe(listener: () => void) {
    const set = watchers.get(key) ?? new Set()
    set.add(listener)
    watchers.set(key, set)
    return () => {
      set.delete(listener)
      if (!set.size) watchers.delete(key)
    }
  }
  function release(pending: PendingSubmission) {
    if (active.get(key) !== pending) return
    active.delete(key)
    notify()
  }
  function read(): PendingSubmission | null {
    const raw = storage.getItem(key)
    if (raw === null) return null
    let row
    try {
      row = JSON.parse(raw)
    } catch {}
    if (
      !row ||
      !uuid(row.taskId) ||
      (sessionId !== undefined && row.taskId !== sessionId) ||
      (privateTaskId !== undefined && row.taskId !== privateTaskId) ||
      !uuid(row.turnId) ||
      !uuid(row.messageId) ||
      !Number.isSafeInteger(row.created_at) ||
      !validDraftPayload(row.draft) ||
      (row.continuation === true
        ? sessionId === undefined || Object.keys(row.draft).length !== 0
        : row.continuation !== undefined || !populated(row.draft)) ||
      (row.worktreePath !== undefined &&
        (sessionId !== undefined ||
          typeof row.worktreePath !== 'string' ||
          !row.worktreePath.trim())) ||
      row.path !== path
    )
      throw new Error('Cannot verify the remote submission record.')
    return row
  }
  function begin(ids: IDs, version: number, continuation = false) {
    if (
      (sessionId !== undefined && ids.taskId !== sessionId) ||
      (privateTaskId !== undefined && ids.taskId !== privateTaskId)
    )
      throw new Error('The task changed.')
    if (read() || active.has(key)) throw new Error('Check the previous remote submission first.')
    const slot = store.drafts[target.id]
    if (
      (slot?.version ?? 0) !== version ||
      (slot && slot.incognito !== Boolean(privateTaskId)) ||
      (continuation
        ? sessionId === undefined || (slot && populated(slot.draft))
        : !slot || !populated(slot.draft))
    )
      throw new Error('The remote draft changed.')
    const raw = JSON.stringify({
      ...ids,
      path,
      ...(continuation ? { continuation: true, draft: {} } : { draft: slot!.draft }),
      created_at: Math.floor(Date.now() / 1000),
    })
    storage.setItem(key, raw)
    if (storage.getItem(key) !== raw)
      throw new Error('Could not verify the remote submission record.')
    const pending = read()!
    active.set(key, pending)
    notify()
    return pending
  }
  function verify(pending: PendingSubmission) {
    if (JSON.stringify(read()) !== JSON.stringify(pending))
      throw new Error('The remote submission changed.')
  }
  // Creation can succeed even when the connection changes before saveTaskState.
  function recordWorktree(pending: PendingSubmission, worktreePath: string) {
    if (
      sessionId !== undefined ||
      active.get(key) !== pending ||
      pending.worktreePath ||
      !worktreePath.trim()
    )
      throw new Error('Cannot record the remote worktree.')
    verify(pending)
    const raw = JSON.stringify({ ...pending, worktreePath })
    storage.setItem(key, raw)
    if (storage.getItem(key) !== raw) throw new Error('Could not verify the remote worktree.')
    pending.worktreePath = worktreePath
    notify()
  }
  async function checkDelivery(
    pending: PendingSubmission,
    client: WakuClient,
    current: () => boolean,
  ) {
    verify(pending)
    if (!current() || !client.connected) throw new Error('The remote connection changed.')
    const reply = await client.request({ type: 'hydrateSession', sessionId: pending.taskId })
    verify(pending)
    if (!current() || !client.connected) throw new Error('The remote connection changed.')
    const task = reply.type === 'session' ? reply.session : null
    if (
      !task ||
      task.id !== pending.taskId ||
      task.project_id !== project ||
      Boolean(task.incognito) !== Boolean(privateTaskId) ||
      !task.messages.some(
        (m) => m.id === pending.messageId && m.turn_id === pending.turnId && m.role === 'user',
      )
    )
      return 'unknown'
    const turn = task.turns.find((t) => t.id === pending.turnId)
    if (!turn) return 'unknown'
    // A task can move after delivery. Its current checkout cannot disprove a provider start.
    if (turn.provider_turn_started === true) return 'confirmed'
    if (!pending.worktreePath) return 'unknown'
    return task.workspace?.kind === 'worktree' && task.workspace.path === pending.worktreePath
      ? 'linked'
      : 'unlinked'
  }
  async function finish(pending: PendingSubmission, mode: 'confirmed' | 'park', version?: number) {
    verify(pending)
    if (active.has(key) && (version === undefined || active.get(key) !== pending))
      throw new Error('The submission is still in progress.')
    if (!['ready', 'disabled'].includes(store.status))
      throw new Error('Wait for draft synchronization.')
    if (!pending.continuation && mode === 'park' && !privateTaskId)
      recoverSavedDraft(storage, savedDraftKey(owner, project, target.id), {
        id: pending.messageId,
        draft: pending.draft,
        created_at: pending.created_at,
      })
    const slot = store.drafts[target.id]
    if (
      !pending.continuation && slot &&
      !(privateTaskId && mode === 'park') &&
      (version === undefined || slot.version === version) &&
      samePayload(slot.draft, pending.draft)
    ) {
      store.clearAnnotations(target, slot.version)
      store.clearSubmitted(target, store.drafts[target.id]!.version)
    }
    if (store.status === 'ready' && !privateTaskId) {
      await store.save(target)
      if (store.status !== 'ready' || store.drafts[target.id]?.dirty)
        throw new Error('The remote draft could not be synchronized.')
    }
    verify(pending)
    storage.removeItem(key)
    if (storage.getItem(key) !== null) throw new Error('Could not finish remote draft recovery.')
    if (!active.has(key)) notify()
  }
  return {
    read,
    begin,
    recordWorktree,
    checkDelivery,
    finish,
    release,
    observe,
    sending: () => active.has(key),
  }
}

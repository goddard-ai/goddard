import type {
  AgentSession,
  ComposerDraft,
  ComposerDraftAttachment,
  ComposerDraftAnnotation,
  QueuedMessage,
  WakuClient,
} from '@waku/client'
import { proxy, readonly } from 'onyxia/valtio'
import { isEmptyComposerDraft, loadTaskDrafts, saveTaskDraft } from './composer-drafts'
import { evaluatePaste } from './paste-classification'
import type { InlinePaste } from './composer-inline-pastes'
import type { QueueSaveEntry, QueueSaveJournal } from './queue-save-journal'

type Task = Pick<AgentSession, 'id' | 'incognito'> & { draftProjectId?: string }
type RetargetAnnotations = (draft: ComposerDraft) => ComposerDraft
type Slot = {
  draft: ComposerDraft
  pastes?: readonly InlinePaste[]
  dirty: boolean
  saving: boolean
  error: string | null
  version: number
  saveEpoch: number
  localOnly: boolean
  incognito: boolean
}
type DraftState = {
  status: 'idle' | 'loading' | 'ready' | 'disabled' | 'offline' | 'error'
  error: string | null
  queueRecoveryError: string | null
  drafts: Record<string, Slot>
  sending: Record<string, 'prompt' | 'rewind'>
  uncertain: Record<
    string,
    {
      messageId: string
      draftVersion: number | null
      queuedMessage?: QueuedMessage
      steerTurnId?: string | null
      journaled?: boolean
      routedTo?: string
      firstTurn?: QueueSaveEntry['firstTurn']
    }
  >
  setClient(client: WakuClient | null): void
  load(): Promise<void>
  classifyPaste(daemon: WakuClient, task: Task, revision: string, current: () => boolean): Promise<boolean>
  edit(task: Task, text: string, pastes?: readonly InlinePaste[]): void
  setAttachments(task: Task, attachments: ComposerDraftAttachment[]): void
  setAnnotations(task: Task, annotations: ComposerDraftAnnotation[]): void
  clearAnnotations(task: Task, version: number): boolean
  rotateBossDraft(from: string, to: string, retarget?: RetargetAnnotations): boolean
  recoverEmployee(client: WakuClient, task: Task, draft: ComposerDraft): boolean
  clearCommand(task: Task, version: number): void
  clearSubmitted(task: Task, version: number): void
  save(task: Task): Promise<void>
  flushDirty(): Promise<void>
  beginSend(taskId: string, kind?: 'prompt' | 'rewind'): boolean
  endSend(taskId: string): void
  markUncertain(
    taskId: string,
    messageId: string,
    draftVersion: number,
    queuedMessage?: QueuedMessage,
    steerTurnId?: string | null,
  ): void
  checkFirstPrompt(projectId: string): void
  recordFirstPrompt(projectId: string, ids: { taskId: string; turnId: string; messageId: string }): void
  recordDirectPrompt(taskId: string, messageId: string, routedTo?: string): void
  notePendingQueueSave(taskId: string, draftVersion: number): void
  finishQueueSave(task: Task, messageId: string): Promise<void>
  retryQueueRecovery(): void
  resolveUncertain(task: Task, messageId: string, outcome?: 'confirmed' | 'missing'): Promise<void>
}

/** Owns drafts for one daemon connection; the caller owns the save cadence. */
export function createComposerDraftStore(
  initialClient: WakuClient | null = null,
  queueSaveJournal?: QueueSaveJournal,
) {
  let client: WakuClient | null = null
  let unsubscribeSettings: (() => void) | undefined
  let loadGeneration = 0
  let clientGeneration = 0
  let hasLoaded = false
  let nextVersion = 0
  const saving = new Map<string, Promise<void>>()
  const unreadQueueSaves = new Map<string, { draftVersion: number | null; messageId?: string }>()
  const recoveryError = 'Could not read message recovery state. Retrying when storage is available.'
  const restored: DraftState['uncertain'] = {}
  let queueRecoveryError: string | null = null
  if (queueSaveJournal) {
    try {
      for (const [taskId, entry] of queueSaveJournal.read())
        restored[taskId] = { ...entry, draftVersion: null, journaled: true }
    } catch {
      queueRecoveryError = recoveryError
    }
  }
  const state$ = proxy<DraftState>({
    status: 'idle',
    error: null,
    queueRecoveryError,
    drafts: {},
    sending: {},
    uncertain: restored,
    setClient,
    load,
    edit,
    classifyPaste,
    setAttachments,
    setAnnotations,
    clearAnnotations,
    rotateBossDraft,
    // A local slash command consumes only the text. Files and annotations
    // still belong to the original composer, even when a child tab opens.
    clearCommand(task, version) {
      if (state$.drafts[task.id]?.version !== version) return
      edit(task, '')
      void save(task).catch(() => {})
    },
    clearSubmitted,
    recoverEmployee(owner, task, draft) {
      const slot = state$.drafts[task.id]
      if (!['ready', 'disabled', 'offline'].includes(state$.status) ||
          client !== owner || !slot || slot.incognito || task.incognito ||
          state$.sending[task.id] || state$.uncertain[task.id] || !isEmptyComposerDraft(slot.draft))
        return false
      edit(task, draft.text ?? '')
      slot.draft = draft
      void save(task).catch(() => {})
      return true
    },
    save,
    flushDirty,
    beginSend,
    endSend,
    markUncertain,
    checkFirstPrompt(projectId) {
      if (!queueSaveJournal) throw new Error('Message recovery storage is unavailable.')
      if (queueSaveJournal.read().has('new:' + projectId))
        throw new Error('Check the previous message before starting another task.')
    },
    recordFirstPrompt(projectId, { taskId, turnId, messageId }) {
      if (!queueSaveJournal) throw new Error('Message recovery storage is unavailable.')
      queueSaveJournal.begin('new:' + projectId, { messageId, firstTurn: { taskId, turnId } })
    },
    recordDirectPrompt(taskId, messageId, routedTo) {
      if (!queueSaveJournal) throw new Error('Message recovery storage is unavailable.')
      queueSaveJournal.begin(taskId, { messageId, ...(routedTo ? { routedTo } : {}) })
    },
    notePendingQueueSave,
    finishQueueSave,
    retryQueueRecovery,
    resolveUncertain,
  })

  function beginSend(taskId: string, kind: 'prompt' | 'rewind' = 'prompt'): boolean {
    if (state$.sending[taskId] || state$.uncertain[taskId] || state$.queueRecoveryError) return false
    state$.sending[taskId] = kind
    return true
  }

  function endSend(taskId: string) {
    delete state$.sending[taskId]
  }

  function markUncertain(
    taskId: string,
    messageId: string,
    draftVersion: number,
    queuedMessage?: QueuedMessage,
    steerTurnId?: string | null,
  ) {
    state$.uncertain[taskId] = {
      messageId,
      draftVersion,
      queuedMessage,
      steerTurnId,
      ...(queuedMessage || queueSaveJournal?.attempted(taskId) === messageId
        ? { journaled: true }
        : {}),
    }
  }

  function notePendingQueueSave(taskId: string, draftVersion: number) {
    if (!queueSaveJournal || state$.uncertain[taskId]) return
    try {
      const entry = queueSaveJournal.read().get(taskId)
      if (entry) {
        // A previous window may own this receipt. Its message cannot clear our draft.
        const ownAttempt = queueSaveJournal.attempted(taskId) === entry.messageId
        state$.uncertain[taskId] = { ...entry, draftVersion: ownAttempt ? draftVersion : null, journaled: true }
      }
    } catch {
      const messageId = queueSaveJournal.attempted(taskId)
      if (messageId) unreadQueueSaves.set(taskId, { draftVersion, messageId })
      state$.queueRecoveryError = recoveryError
    }
  }

  function retryQueueRecovery() {
    if (!queueSaveJournal || !state$.queueRecoveryError) return
    try {
      const entries = queueSaveJournal.read()
      for (const [taskId, pending] of unreadQueueSaves) {
        const entry = entries.get(taskId)
        if (!entry || (pending.messageId && pending.messageId !== entry.messageId))
          throw new Error('The message recovery state changed.')
      }
      for (const [taskId, entry] of entries) {
        const current = state$.uncertain[taskId]
        if (current && current.messageId !== entry.messageId)
          throw new Error('A different message needs recovery.')
      }
      for (const [taskId, entry] of entries) {
        const current = state$.uncertain[taskId]
        state$.uncertain[taskId] = {
          ...entry,
          ...current,
          draftVersion: current ? current.draftVersion : (unreadQueueSaves.get(taskId)?.draftVersion ?? null),
          journaled: true,
        }
      }
      unreadQueueSaves.clear()
      state$.queueRecoveryError = null
    } catch {
      // Keep every send fenced until the complete journal can be reconciled.
    }
  }

  async function finishQueueSave(task: Task, messageId: string) {
    if (!queueSaveJournal) return
    let entry: QueueSaveEntry | undefined
    try {
      entry = queueSaveJournal.read().get(task.id)
      if (!entry || entry.messageId !== messageId)
        throw new Error('The message recovery state changed. Check the task before continuing.')
      await save(task)
      if (
        state$.status !== 'disabled' &&
        (state$.status !== 'ready' || state$.drafts[task.id]?.dirty)
      ) throw new Error('The draft has not been saved yet.')
      queueSaveJournal.remove(task.id, entry.messageId)
    } catch (cause) {
      if (entry && !state$.uncertain[task.id])
        state$.uncertain[task.id] = { ...entry, draftVersion: null, journaled: true }
      if (!entry) {
        unreadQueueSaves.set(task.id, { draftVersion: null, messageId })
        state$.queueRecoveryError = recoveryError
      }
      throw cause
    }
  }

  async function resolveUncertain(
    task: Task,
    messageId: string,
    outcome: 'confirmed' | 'missing' = 'confirmed',
  ) {
    const pending = state$.uncertain[task.id]
    if (!pending || pending.messageId !== messageId) return
    if (outcome === 'confirmed' && pending.draftVersion !== null) clearSubmitted(task, pending.draftVersion)
    if (pending.journaled) await finishQueueSave(task, messageId)
    if (state$.uncertain[task.id]?.messageId === messageId) delete state$.uncertain[task.id]
  }

  function setClient(next: WakuClient | null) {
    if (client === next) return
    unsubscribeSettings?.()
    client = next
    const binding = ++clientGeneration
    loadGeneration++
    state$.status = !next && hasLoaded ? 'offline' : 'idle'
    state$.error = null
    unsubscribeSettings = next?.subscribeSettings?.((settings) => {
      if (binding !== clientGeneration) return
      if (!settings.composer_drafts_experiment_enabled) {
        // A pending snapshot from before the toggle must not resume writes.
        loadGeneration++
        hasLoaded = true
        state$.status = 'disabled'
        state$.error = null
      } else if (state$.status === 'disabled') {
        void load()
      }
    })
  }

  async function load() {
    const currentClient = client
    if (!currentClient) return
    const generation = ++loadGeneration
    const versions = new Map(
      Object.entries(state$.drafts).map(([id, slot]) => [id, [slot.version, slot.saveEpoch]]),
    )
    state$.status = 'loading'
    state$.error = null
    try {
      const result = await loadTaskDrafts(currentClient)
      if (generation !== loadGeneration) return
      hasLoaded = true
      if (!result.enabled) {
        state$.status = 'disabled'
        return
      }
      // A delayed load cannot replace an edit or a write made while it ran.
      const next: Record<string, Slot> = {}
      for (const [id, draft] of result.drafts) {
        // A Boss rotation may have retired this slot during the read.
        if (versions.has(id) && !state$.drafts[id]) continue
        const resident = state$.drafts[id]
        next[id] = {
          draft,
          pastes: resident?.draft.text === draft.text ? resident?.pastes : undefined,
          dirty: false,
          saving: false,
          error: null,
          version: ++nextVersion,
          saveEpoch: 0,
          localOnly: false,
          incognito: false,
        }
      }
      for (const [id, slot] of Object.entries(state$.drafts)) {
        // Clearing a draft created offline or with persistence disabled has
        // no daemon-side effect until we have actually tried to save it.
        if (slot.localOnly && !slot.incognito && isEmptyComposerDraft(slot.draft)) continue
        const previous = versions.get(id)
        if (
          slot.incognito ||
          slot.dirty ||
          slot.saving ||
          previous?.[0] !== slot.version ||
          previous?.[1] !== slot.saveEpoch
        )
          next[id] = slot
      }
      state$.drafts = next
      state$.status = 'ready'
      void flushDirty()
    } catch (cause) {
      if (generation !== loadGeneration) return
      state$.status = 'error'
      state$.error = cause instanceof Error ? cause.message : 'Could not load drafts.'
    }
  }

  // Join in-flight saves so the existing per-slot loop can drain newer edits.
  // Each failure stays on its own slot and must not short-circuit other writes.
  async function flushDirty() {
    if (state$.status !== 'ready') return
    const writes: Promise<void>[] = []
    for (const [id, slot] of Object.entries(state$.drafts)) {
      if (!slot.dirty || slot.incognito) continue
      writes.push(save({
        id,
        ...(id.startsWith('new:') ? { draftProjectId: id.slice(4) } : {}),
      }))
    }
    await Promise.allSettled(writes)
  }

  function edit(task: Task, text: string, pastes?: readonly InlinePaste[]) {
    if (state$.status !== 'ready' && state$.status !== 'disabled' && state$.status !== 'offline')
      throw new Error('Drafts are not ready.')
    let slot = state$.drafts[task.id]
    if (!slot) {
      slot = {
        draft: {},
        dirty: false,
        saving: false,
        error: null,
        version: ++nextVersion,
        saveEpoch: 0,
        localOnly: state$.status !== 'ready',
        incognito: Boolean(task.incognito),
      }
      state$.drafts[task.id] = slot
      slot = state$.drafts[task.id]!
    }
    if (slot.incognito !== Boolean(task.incognito))
      throw new Error('Task privacy changed; reload the draft.')
    // Undo may supply a readonly view of a previous slot.
    if (pastes || slot.draft.text !== text)
      slot.pastes = pastes?.length ? pastes.map((paste) => ({ ...paste })) : undefined
    slot.draft = { ...slot.draft, text }
    slot.version = ++nextVersion
    slot.dirty = true
    slot.error = null
  }

  // Labels are editor metadata. Never advance the draft version or queue
  // a save, and follow the revision if typing moves the chip during the RPC.
  async function classifyPaste(daemon: WakuClient, task: Task, revision: string, current: () => boolean) {
    if (daemon !== client) return false
    const binding = clientGeneration
    function livePaste() {
      const slot = state$.drafts[task.id]
      if (!current() || binding !== clientGeneration || !slot ||
          slot.incognito !== Boolean(task.incognito)) return
      const paste = slot.pastes?.find(item => item.revision === revision)
      if (!paste || paste.category != null) return
      return { paste, text: slot.draft.text?.slice(paste.start, paste.end) }
    }
    const source = livePaste()
    if (!source?.text) return false
    const category = await evaluatePaste(daemon, source.text, () => livePaste()?.text === source.text)
    const live = livePaste()
    if (!category || !live || live.text !== source.text) return false
    live.paste.category = category
    return true
  }

  // The daemon re-keys persisted drafts at rotation. Move our resident copy
  // without writing a clean snapshot over edits from another client.
  function rotateBossDraft(from: string, to: string, retarget?: RetargetAnnotations) {
    const source = state$.drafts[from]
    const target = state$.drafts[to]
    if (
      from === to ||
      state$.queueRecoveryError ||
      state$.sending[from] ||
      state$.sending[to] ||
      state$.uncertain[from] ||
      state$.uncertain[to]
    ) return false

    // The daemon may have moved the saved draft before this client sees
    // the roster swap. Retarget matching quotes in either resident slot.
    if (retarget && target && !target.incognito) {
      const draft = retarget(target.draft)
      if (draft !== target.draft) {
        if (target.draft.text !== draft.text) target.pastes = undefined
        target.draft = draft
        target.version = ++nextVersion
        target.dirty = true
        void save({ id: to }).catch(() => {})
      }
    }
    if (
      !source ||
      source.incognito ||
      isEmptyComposerDraft(source.draft) ||
      source.draft.text?.trim() === '/clear' ||
      (target &&
        (target.incognito || target.saving || target.dirty || !isEmptyComposerDraft(target.draft)))
    )
      return false
    const draft = retarget ? retarget(source.draft) : source.draft
    const moved = {
      ...source,
      draft,
      pastes: source.draft.text === draft.text ? source.pastes : undefined,
      dirty: source.dirty || draft !== source.draft,
      version: ++nextVersion,
      saving: false,
      error: null,
    }
    state$.drafts[to] = moved
    delete state$.drafts[from]
    if (moved.dirty) void save({ id: to }).catch(() => {})
    return true
  }

  function clearSubmitted(task: Task, version: number) {
    const slot = state$.drafts[task.id]
    if (!slot || slot.version !== version) return
    slot.pastes = undefined
    slot.draft = { ...slot.draft, text: '', attachments: [], annotations: [] }
    slot.version = ++nextVersion
    slot.dirty = true
    slot.error = null
    void save(task).catch(() => {})
  }

  function setAttachments(task: Task, attachments: ComposerDraftAttachment[]) {
    const text = state$.drafts[task.id]?.draft.text ?? ''
    edit(task, text)
    state$.drafts[task.id]!.draft = { ...state$.drafts[task.id]!.draft, attachments }
  }

  function setAnnotations(task: Task, annotations: ComposerDraftAnnotation[]) {
    const text = state$.drafts[task.id]?.draft.text ?? ''
    edit(task, text)
    state$.drafts[task.id]!.draft = { ...state$.drafts[task.id]!.draft, annotations }
  }

  function clearAnnotations(task: Task, version: number): boolean {
    const slot = state$.drafts[task.id]
    if (!slot || slot.version !== version || !slot.draft.annotations?.length) return false
    edit(task, slot.draft.text ?? '')
    state$.drafts[task.id]!.draft = { ...state$.drafts[task.id]!.draft, annotations: [] }
    return true
  }

  function save(task: Task): Promise<void> {
    const pending = saving.get(task.id)
    if (pending) return pending
    const saveClient = client
    const saveGeneration = clientGeneration
    const operation = (async () => {
      const currentClient = saveClient
      let slot = state$.drafts[task.id]
      if (
        !currentClient ||
        !slot ||
        !slot.dirty ||
        slot.incognito ||
        task.incognito ||
        state$.status !== 'ready'
      )
        return
      slot.saving = true
      try {
        while (
          (slot = state$.drafts[task.id]) &&
          slot.dirty &&
          state$.status === 'ready' &&
          client === currentClient &&
          clientGeneration === saveGeneration
        ) {
          const version = slot.version
          const draft = { ...slot.draft }
          // A lost acknowledgement can still mean the daemon stored this draft.
          slot.localOnly = false
          await saveTaskDraft(currentClient, task, draft)
          if (clientGeneration !== saveGeneration) return
          slot = state$.drafts[task.id]
          if (!slot) return
          if (slot.version === version) {
            slot.dirty = false
            // A reload may have observed the pre-save value, but a successful
            // write does not mean the user changed this draft.
            slot.saveEpoch++
          }
          slot.error = null
        }
      } catch (cause) {
        slot = state$.drafts[task.id]
        if (slot && clientGeneration === saveGeneration)
          slot.error = cause instanceof Error ? cause.message : 'Could not save draft.'
        throw cause
      } finally {
        slot = state$.drafts[task.id]
        if (slot) slot.saving = false
      }
    })()
    saving.set(task.id, operation)
    void operation
      .finally(() => {
        if (saving.get(task.id) !== operation) return
        saving.delete(task.id)
        if (
          clientGeneration !== saveGeneration &&
          state$.status === 'ready' &&
          state$.drafts[task.id]?.dirty
        ) {
          void save(task).catch(() => {})
        }
      })
      .catch(() => {})
    return operation
  }

  setClient(initialClient)
  return readonly(state$)
}

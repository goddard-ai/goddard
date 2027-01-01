import { EmployeeDestination } from './employee-destination'
import { sendEmployeePrompt, type EmployeeRoute } from './employee-route'
import { counselDraftEdit } from './counsel'
import { canReview, counselReviewPrompt } from './managed-chats'
import type { SavedTranscript } from './transcript-data'
import { continuationTarget, continuePrompt, continueState } from './continue-turn'
import { FloatingStatus } from './status-markers'
import { statusStore } from './status-store'
import { statusPrompt } from './turn-status'
import { actionJournal } from './action-journal'
import { InboxActions, useGithubInbox } from './github-inbox'
import { checkoutSignals, suggestedGitAction } from './git-suggestions'
import { pullRequestRevision } from './sidebar-pull-request'
import { pendingGitOperation, watchGitOperation } from './git-operation'
import { type DispatchAutomatic, canSuggestPR, claimPrediction, predictionQueue, recordPrompt } from './next-action'
import { type PromptId, promptText, shortLabel, submittedPrompt, suggestedPrompts } from './suggested-prompts'
import { actionEnabled, suggestions } from './suggestion-settings'
import type { TerminalAccess } from './terminal-shortcuts'
import { AccessCommandHost, type AccessCommand } from './workspace-keyboard-picker'
import { ComposerModelControls } from './model-options'
import { DesktopFavorites } from './model-favorites'
import type { ComposerDictation } from './composer-dictation'
import { DictationChip } from './dictation-chip'
import { DesktopLanguage, desktopText } from './desktop-language'
import { firstPromptStarted } from './new-task'
import { clearLandingFollowUp, landingFollowUp, matchesFollowUp } from './landing-follow-up'
import { GitSuggestionAction, LandingFollowUpAction, LandSuggestionChip, useLandSuggestion } from './land-suggestion-chip'
import type { LandCandidate } from './land-suggestion'
import { ComposerProject } from './composer-project'
import { sideChatCommandHidden } from './composer-commands'
import { claimSidePrompt, isSideOpening, parseSideCommand } from './side-chat'
import { EmployeeWorkspace, type EmployeeCheckout } from './employee-workspace'
import { ComposerWorkspace } from './composer-workspace'
import footer from './composer-workspace.style'
import type { WorkspacePickerTarget } from './workspace-picker'
import { BriefingControls } from './briefing-controls'
import { UsageMeter } from './usage-meter'
import type { LiveTranscript } from './live-transcript'
import { SavedDraftControl } from './saved-draft-control'
import { recoverSavedDraft, restoreRecentPrompt, savedDraftKey, type DraftDirectory } from './saved-drafts'
import { GoalChip } from './goal-chip'
import { GoalDialog } from './goal-dialog'
import { submitGoal, type GoalEditor } from './goal-command'
import { fastCommand, toggleFast } from './fast-mode'
import { renameTitle, requestAgentRename } from './rename-submission'
import styles from './composer.style'
import type { AgentSession, ComposerDraft, MessageAttachment, QueuedMessage, WakuClient } from '@waku/client'
import { useCommandPicker } from './composer-command-picker'
import { useFileMentionPicker, type FileMentionTarget } from './composer-file-picker'
import { composerWorkItemRevision } from './composer-work-items'
import { useWorkItemMentionPicker } from './composer-work-item-picker'
import { compactContext, consumeCompact, hasCompactPath, type CompactTarget } from './compact-context'
import { consumeLandSubmission } from './landing-submission'
import { TextArea, Tooltip } from 'one/ui'
import { useSnapshot } from 'onyxia/valtio'
import { useContext, useEffect, useLayoutEffect, useSyncExternalStore, useMemo, useRef, useState, type ComponentProps, type RefObject } from 'react'
import { approvalPrompt, approvalSent, emptyApprovalDraft } from './plan-approval'
import { PlanApprovalChip, PlanApprovalContext, SealedPlan } from './plan-approval-ui'
import { createButton } from 'onyxia/pandacss'
import type { createComposerDraftStore } from './composer-draft-store'
import { AttachmentPreview } from './attachment-preview'
import { WorkspaceRecoveryRequired } from './task-workspace-recovery'
import { PromptDeliveryUncertainError } from './send-prompt'
import { importAttachmentBytes, importPastedFiles, importPastedText } from './attachments'
import { createAttachmentVisit, importComposerAttachments } from './composer-attachment-import'
import {
  composerSelection,
  createComposerEditHistory,
  wrapComposerSelection,
  type ComposerEdit,
  type ComposerSelection,
} from './composer-edit-history'
import { composerListKey, composerSubmitAction, draftListEdit } from './composer-list'
import { editedPastes, replaceInlinePaste, splicePastes, type InlinePaste } from './composer-inline-pastes'
import { composerPasteEdit } from './composer-paste'
import { AttachmentContextMenu } from './attachment-context-menu.macos'
import type { ComposerPaste } from './panel-tabs'
import { PasteEditor } from './paste-editor'
import type { NativePaste, PasteEditorTarget } from './composer-session'
import { useComposerField } from './composer-field.macos'
import { composerClipboard, clipboardFilePaths, copyClipboardPastes, importClipboardFiles, readClipboardPastes } from './clipboard.macos'
import type { AnnotationSubmission } from './annotation-submission'
import { prepareComposerSubmission } from './composer-submission'
import { composerDraftTarget, emptyPushDraft } from './composer-drafts'
import { IncognitoChip } from './incognito-chip'
import { parseIncognitoCommand, transitionIncognitoDraft } from './incognito-transition'
import {
  IncognitoDisclosure,
  acknowledgeIncognitoDisclosure,
  incognitoDisclosureAcknowledged,
} from './incognito-disclosure'
import { QueuedPromptSaveUncertainError } from './follow-up-store'

type Store = ReturnType<typeof createComposerDraftStore>

const SuccessorButton = createButton(() => styles.successor)
const ContinueButton = createButton(styles.continueButton)
const SendButton = createButton(styles.sendButton)

export type ComposerPromptHandle = {
  taskId: string
  client: WakuClient | null
  empty(): boolean
  focusUnlessFocused(): boolean
  submitOutside(steer: boolean): boolean
  read(): string
  restore(draft: ComposerDraft): boolean
  prepend(text: string): boolean
  insert(text: string, current?: () => boolean): boolean
  terminalAccess(action: TerminalAccess, pane: string): void
  toggleUsage(restore?: () => void): void
  stopFromTerminal(): void
}

export function Composer(props: ComponentProps<typeof EditableComposer>) {
  const context = useContext(PlanApprovalContext)
  const { task, client } = props
  if (task.planning) {
    const approval = context && context.client === client && context.session === task.id &&
      context.path === task.planning.planFile ? context : null
    const finalized = task.planning.finalizedAt != null || !!approval?.finalized
    if (finalized || approval?.pending || approvalSent(task, context?.prompt ?? approvalPrompt(undefined))) {
      return <div className={styles.root}><SealedPlan finalized={finalized} /></div>
    }
    return <EditableComposer {...props} approval={approval} />
  }
  return <EditableComposer {...props} />
}

function EditableComposer({
  approval,
  sendBlocked = false,
  draftOwner,
  draftDirectory,
  task,
  store,
  compact,
  fileTarget,
  workspaceTarget,
  allowAccountReset = false,
  usageLive,
  savedTranscript,
  counsel = false,
  openCounsel,
  openSideChat,
  openingSidePrompt,
  employeeRoute,
  clearChat,
  chatIntro,
  landTurn,
  landCheckout,
  goalState,
  onLand,
  onRename,
  send,
  checkQueuedSave,
  stop,
  draftProjectId,
  pick,
  client,
  focusRequest,
  promptHandle,
  dictation,
  dictationRemote,
  composerKeys,
  onFirstPromptResolved,
  onSubmittedPrompt,
  onFocusHandled,
  enterSteers = false,
  steerOldest,
  escapeBlocked: overlayBlocked = false,
  terminalFocused = false,
  disableEscapeStop = false,
  panelCheckout,
  onSetIncognito,
  pasteSubmitWords = null,
  capturePasteAdvance,
  openPastedText,
  revealLocalAttachments = false,
}: {
  approval?: React.ContextType<typeof PlanApprovalContext>
  task: AgentSession
  sendBlocked?: boolean
  draftOwner: string
  draftDirectory: DraftDirectory
  store: Store
  compact: CompactTarget | null
  fileTarget?: FileMentionTarget | null
  workspaceTarget?: WorkspacePickerTarget
  allowAccountReset?: boolean
  usageLive?: LiveTranscript | null
  savedTranscript?: SavedTranscript | null
  counsel?: boolean
  chatIntro?: React.ReactNode
  employeeRoute?: EmployeeRoute
  clearChat?: import('./managed-chats').ClearChat
  openSideChat?: (task: AgentSession, prompt: string | null, current: () => boolean) => Promise<void>
  openingSidePrompt?: {version:number}
  openCounsel?: () => Promise<boolean | undefined>
  landTurn?: LandCandidate | null
  landCheckout?: string
  goalState?: AgentSession['thread_goal']
  onRename: (title: string) => Promise<void>
  onLand: (task: AgentSession, client: WakuClient) => void
  send: (
    task: AgentSession,
    text: string,
    attachments: MessageAttachment[],
    steer: boolean,
    annotations?: AnnotationSubmission,
    source?: 'suggestion' | 'continue',
  ) => Promise<string | void>
  checkQueuedSave: (
    taskId: string,
    message: QueuedMessage,
    steerTurnId?: string | null,
  ) => Promise<boolean>
  stop: (task: AgentSession) => Promise<void>
  pick: (current: () => boolean) => Promise<MessageAttachment[]>
  client: WakuClient | null
  draftProjectId?: string
  focusRequest?: number
  promptHandle?: RefObject<ComposerPromptHandle | null>
  dictation?: ComposerDictation
  dictationRemote?: { identity: object; current(): boolean }
  composerKeys?: ReturnType<typeof import('./composer-type-focus').composerRouting>
  onFirstPromptResolved?: (taskId: string) => void
  onSubmittedPrompt?: (draft: ComposerDraft) => void
  onFocusHandled?: (sequence: number) => void
  enterSteers?: boolean
  steerOldest?: (turnId: string | null) => Promise<void>
  escapeBlocked?: boolean
  terminalFocused?: boolean
  disableEscapeStop?: boolean
  panelCheckout?: EmployeeCheckout
  onSetIncognito?: (taskId: string, previous: boolean, next: boolean) => boolean
  pasteSubmitWords?: string | null
  capturePasteAdvance?: () => () => void
  openPastedText?: (attachment: ComposerPaste, restoreFocus: () => void) => void
  revealLocalAttachments?: boolean
}) {
  const state = useSnapshot(store)
  const sending = Boolean(state.sending[task.id])
  const rewinding = state.sending[task.id] === 'rewind'
  const [sendError, setSendError] = useState<string | null>(null)
  const githubReferences = useSnapshot(composerWorkItemRevision).enabled
  const choices = useSnapshot(suggestions.state)
  const suggestLand = actionEnabled(choices, 'land')
  const escapeBlocked = overlayBlocked || terminalFocused
  const accessCommand = useRef<AccessCommand | null>(null)
  const toggleUsage = useRef<((restore?: () => void) => void) | null>(null)
  const [stopping, setStopping] = useState(false)
  const [escapeArmed, setEscapeArmed] = useState(false)
  const escapeDeadline = useRef(0)
  const stopPending = useRef(false)
  const [picking, setPicking] = useState(false)
  const pickingRef = useRef(false)
  const [checkingDelivery, setCheckingDelivery] = useState(false)
  const [transitioning, setTransitioning] = useState(false)
  const transitioningRef = useRef(false)
  const [disclosure, setDisclosure] = useState<{
    version: number
    prompt: string | null
    taskId: string
    projectId: string
    client: WakuClient
    store: Store
  } | null>(null)
  const locale = useContext(DesktopLanguage)
  const favorites = useContext(DesktopFavorites)
  const modelControls = useContext(ComposerModelControls)
  const [temporarySend, setTemporarySend] = useState<{
    taskId: string
    privateTask: boolean
    version: number
    workspace: string
    client: WakuClient
    store: Store
  } | null>(null)
  const taskRef = useRef(task)
  taskRef.current = task
  const mounted = useRef(true)
  useEffect(() => {
    mounted.current = true
    return () => { mounted.current = false }
  }, [])
  const [missingMessageId, setMissingMessageId] = useState<string | null>(null)
  const currentClient = useRef(client)
  currentClient.current = client
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const input = useRef<HTMLElement | null>(null)
  useEffect(() => {
    if (focusRequest !== undefined) {
      input.current?.focus()
      onFocusHandled?.(focusRequest)
    }
  }, [focusRequest])
  const draftTarget = composerDraftTarget(task, draftProjectId)
  const attachmentVisit = useRef(createAttachmentVisit()).current
  const visitKey = JSON.stringify([
    draftOwner, task.id, task.project_id, draftTarget.id, !!task.incognito, task.workspace ?? null,
  ])
  attachmentVisit.update(visitKey, client, store)
  const editHistory = useMemo(createComposerEditHistory, [visitKey, client, store])
  const slot = state.drafts[draftTarget.id]
  const uncertain = state.uncertain[draftTarget.id]
  useEffect(() => setMissingMessageId(null), [client, task.id, uncertain?.messageId])
  useEffect(() => {
    if (!state.queueRecoveryError) return
    const retry = setInterval(() => store.retryQueueRecovery(), 5000)
    return () => clearInterval(retry)
  }, [store, state.queueRecoveryError])
  const storageKey = savedDraftKey(draftOwner, task.project_id, draftTarget.id)
  const rich = Boolean(slot?.draft.annotations?.length)
  const promptBlocked = employeeRoute?.direct && employeeRoute.reason != null
  const editable =
    !promptBlocked &&
    !transitioning &&
    (state.status === 'ready' || state.status === 'disabled' || state.status === 'offline')
  const showDictation = dictation && promptHandle && editable && !sending && !sendBlocked && !uncertain
  const remoteVisit = useRef(dictationRemote)
  useLayoutEffect(() => { remoteVisit.current = dictationRemote }, [dictationRemote])
  const remoteIdentity = dictationRemote?.identity
  useLayoutEffect(() => {
    if (!showDictation) return
    return dictation.bind(
      visitKey,
      text => promptHandle.current?.insert(text) ?? false,
      remoteIdentity && {
        identity: remoteIdentity,
        capture: () => remoteVisit.current?.current ?? (() => false),
      },
    )
  }, [dictation, showDictation, visitKey, promptHandle, remoteIdentity, client])
  useLayoutEffect(() => {
    if (!promptHandle) return
    const handle: ComposerPromptHandle = {
      taskId: task.id,
      client,
      terminalAccess: (action, pane) => accessCommand.current?.(action, pane),
      toggleUsage: (restore) => toggleUsage.current?.(restore),
      stopFromTerminal() {
        if (busy && !document.querySelector('[role="dialog"], [role="menu"], [role="listbox"]'))
          void stopAction.current()
      },
      focusUnlessFocused() {
        const field = input.current
        if (!field || field === document.activeElement || nativeField.focused()) return false
        field.focus()
        return true
      },
      submitOutside(steer) {
        const field = input.current as HTMLTextAreaElement | null
        const draft = store.drafts[draftTarget.id]?.draft
        if (approvalBlocked || !field || field.value !== (draft?.text ?? '') ||
            field.closest?.('[hidden], [aria-hidden="true"]') || rewinding ||
            transitioningRef.current || !mounted.current) return false
        if (!emptyPushDraft(draft)) void submit(steer)
        else if (continuation === 'ready' && (!steer || inChatPanel)) void resumeTurn()
        else return false
        return true
      },
      empty: () => {
        const field = input.current as HTMLTextAreaElement | null
        return editable && !!field && !field.value.trim() && emptyPushDraft(store.drafts[draftTarget.id]?.draft)
      },
      read: () => store.drafts[draftTarget.id]?.draft.text ?? '',
      restore(draft) {
        if (!editable || task.incognito) return false
        try {
          void restoreRecentPrompt(store, storageKey, draftTarget, draft).catch(() => {
            if (mounted.current) setSendError('Could not sync the restored prompt.')
          })
          input.current?.focus()
          return true
        } catch (cause) {
          setSendError(cause instanceof Error ? cause.message : 'Could not restore the prompt.')
          return false
        }
      },
      prepend(text) {
        const field = input.current as HTMLTextAreaElement | null
        if (!editable || !field) return false
        const value = store.drafts[draftTarget.id]?.draft.text ?? ''
        const edit = counselDraftEdit(value, text)
        if (edit) applyTextEdit(field, edit)
        field.focus()
        return true
      },
      insert(text, current) {
        const field = input.current as HTMLTextAreaElement | null
        if (!editable || !field) return false
        const value = store.drafts[draftTarget.id]?.draft.text ?? ''
        if (!mounted.current || transitioningRef.current || field.value !== value) return false
        const { start, end } = composerSelection(value, field)
        // Direct typing needs focus before the next keystroke. Palette
        // completions wait for their owner to close and recheck the visit.
        if (!current) field.focus()
        applyTextEdit(field, {
          value: value.slice(0, start) + text + value.slice(end),
          cursor: start + text.length,
        }, current)
        return true
      },
    }
    promptHandle.current = handle
    return () => {
      if (promptHandle.current === handle) promptHandle.current = null
    }
  })
  const busy = !rewinding && (
    task.status === 'connecting' ||
    task.status === 'working' ||
    task.status === 'waiting' ||
    task.status === 'background'
  )
  const [goalEditor, setGoalEditor] = useState<GoalEditor | null>(null)
  const chatRole = clearChat && task.boss_managed && editable && !uncertain && !sending &&
    !picking && client?.connected ? (counsel ? 'counsel' : 'boss') : undefined
  const picker = useCommandPicker(
    editable &&
      !uncertain &&
      !sending &&
      !picking &&
      client?.connected &&
      compact?.client === client &&
      compact.task.id === task.id
      ? compact
      : null,
    input,
    slot?.draft.text ?? '',
    (command, replacement) => {
      if (!slot || store.drafts[draftTarget.id]?.version !== slot.version || !client) return
      if (chatRole && (command.name === 'clear' || command.name === 'counsel')) {
        acceptCompletion(replacement, attachmentVisit.capture())
        return
      }
      if (!compact) return
      const land = replacement.text.trim() === '/land'
      const shrink = replacement.text.trim() === '/compact' && hasCompactPath([command])
      const goal =
        replacement.text.trim() === '/goal' &&
        (command.scope === 'Builtin' || command.scope === 'Waku')
      const fast =
        replacement.text.trim() === '/fast' && task.provider === 'codex' && fastCommand(command)
      if (!goal && !fast && !land && !shrink) {
        acceptCompletion(replacement, compact.current)
        return
      }
      // Undo may restore text, but must never replay an immediate command.
      store.edit(draftTarget, land || shrink ? '' : replacement.text)
      void store.save(draftTarget).catch(() => {})
      if (goal || fast) {
        const version = store.drafts[draftTarget.id]?.version
        if (!store.beginSend(task.id)) return
        setSendError(null)
        const current = () => store.drafts[draftTarget.id]?.version === version
        const operation = goal
          ? submitGoal(compact, replacement.text, current, setGoalEditor, command)
          : toggleFast(compact, current, command)
        void operation
          .then((handled) => {
            if (handled && store.drafts[draftTarget.id]?.version === version) {
              store.edit(draftTarget, '')
              void store.save(draftTarget).catch(() => {})
            }
          })
          .catch((cause) => {
            if (compact.current())
              setSendError(cause instanceof Error ? cause.message : 'Could not run the command.')
          })
          .finally(() => store.endSend(task.id))
      } else if (land) onLand(task, client)
      else if (shrink) {
        void compactContext(compact).catch((cause) => {
          if (compact.current())
            setSendError(cause instanceof Error ? cause.message : 'Could not compact context.')
        })
      }
    },
    chatRole,
    !!openCounsel,
    !!task.side_chat_of,
  )
  const fileContext = fileTarget === undefined ? compact : fileTarget
  const mentionContext =
    editable && !uncertain && !sending && !picking && client?.connected &&
    fileContext?.client === client && fileContext.task.id === task.id ? fileContext : null
  function acceptMention(replacement: { text: string; cursor: number }) {
    if (fileContext) acceptCompletion(replacement, fileContext.current)
  }
  function acceptCompletion(replacement: { text: string; cursor: number }, current: () => boolean) {
    const field = input.current as HTMLTextAreaElement | null
    if (!field || !slot || store.drafts[draftTarget.id]?.version !== slot.version || !current()) return
    applyTextEdit(field, { value: replacement.text, cursor: replacement.cursor }, current)
  }
  const filePicker = useFileMentionPicker(
    mentionContext, input, slot?.draft.text ?? '', acceptMention,
  )
  const workItemPicker = useWorkItemMentionPicker(
    githubReferences ? mentionContext : null, input, slot?.draft.text ?? '', acceptMention,
  )
  async function stopCurrent() {
    if (!client?.connected || stopPending.current || store.sending[task.id] === 'rewind') return
    stopPending.current = true
    setStopping(true)
    setEscapeArmed(false)
    escapeDeadline.current = 0
    setSendError(null)
    try {
      await stop(task)
    } catch (cause) {
      setSendError(cause instanceof Error ? cause.message : 'Could not stop the task.')
    } finally {
      stopPending.current = false
      setStopping(false)
    }
  }
  const inChatPanel = !!panelCheckout
  const stopAction = useRef(stopCurrent)
  stopAction.current = stopCurrent
  useEffect(() => {
    if (!busy || !client?.connected || escapeBlocked || disableEscapeStop) {
      escapeDeadline.current = 0
      setEscapeArmed(false)
      return
    }
    let timer: ReturnType<typeof setTimeout> | undefined
    const onEscape = (raw: Event) => {
      const event = raw as unknown as KeyboardEvent
      if (
        event.key !== 'Escape' ||
        !!(event.target as HTMLElement | null)?.closest?.('[data-chat-panel]') !== inChatPanel ||
        event.repeat ||
        event.defaultPrevented ||
        event.isComposing ||
        event.metaKey ||
        event.ctrlKey ||
        event.shiftKey ||
        document.querySelector('[role="dialog"], [role="menu"], [role="listbox"]')
      )
        return
      event.preventDefault()
      if (event.altKey || Date.now() < escapeDeadline.current) {
        void stopAction.current()
        return
      }
      escapeDeadline.current = Date.now() + 3000
      setEscapeArmed(true)
      if (timer !== undefined) clearTimeout(timer)
      timer = setTimeout(() => {
        escapeDeadline.current = 0
        setEscapeArmed(false)
      }, 3000)
    }
    document.addEventListener('keydown', onEscape)
    return () => {
      document.removeEventListener('keydown', onEscape)
      if (timer !== undefined) clearTimeout(timer)
    }
  }, [busy, client?.connected, escapeBlocked, disableEscapeStop, inChatPanel, task.id])
  useEffect(
    () => () => {
      if (timer.current !== undefined) clearTimeout(timer.current)
      void store.save(draftTarget).catch(() => {})
    },
    [store, task.id, draftTarget.id, !!task.incognito],
  )
  const message = state.queueRecoveryError ?? (state.status === 'offline'
    ? 'Offline. Draft changes are kept in this window until reconnecting.'
    : state.status === 'error'
      ? state.error
      : slot?.error
        ? `Could not save draft: ${slot.error}`
        : state.status === 'disabled'
          ? 'Draft synchronization is disabled.'
          : null)
  const disableTemporary = draftProjectId && onSetIncognito ? () => {
    if (!store.drafts[draftTarget.id]) store.edit(draftTarget, '')
    const current = store.drafts[draftTarget.id]
    if (current) void changeTemporary(current.version, current.draft.text ?? '', false)
  } : undefined

  async function changeTemporary(version: number, prompt: string | null, sendAfter: boolean) {
    if (!draftProjectId || !onSetIncognito || !client || transitioningRef.current) return
    const initial = task
    const workspace = JSON.stringify(initial.workspace ?? null)
    const current = () =>
      mounted.current && currentClient.current === client && client.connected &&
      taskRef.current.id === initial.id && taskRef.current.project_id === initial.project_id &&
      !!taskRef.current.incognito === !!initial.incognito &&
      JSON.stringify(taskRef.current.workspace ?? null) === workspace
    transitioningRef.current = true
    setTransitioning(true)
    setSendError(null)
    try {
      const result = await transitionIncognitoDraft(
        store, client, initial, draftProjectId, version, prompt, current,
        (next) => current() && onSetIncognito(initial.id, !!initial.incognito, !!next.incognito),
      )
      if (sendAfter)
        setTemporarySend({
          taskId: initial.id, privateTask: !!result.task.incognito, version: result.version,
          workspace, client, store,
        })
    } catch (cause) {
      if (mounted.current)
        setSendError(cause instanceof Error ? cause.message : 'Could not change temporary-chat mode.')
    } finally {
      transitioningRef.current = false
      if (mounted.current) setTransitioning(false)
    }
  }
  useEffect(() => {
    if (!temporarySend) return
    if (
      temporarySend.taskId !== task.id || temporarySend.client !== client ||
      temporarySend.store !== store ||
      temporarySend.workspace !== JSON.stringify(task.workspace ?? null)
    ) {
      setTemporarySend(null)
      setSendError('The task changed. Review the draft before sending.')
      return
    }
    if (!!task.incognito !== temporarySend.privateTask) return
    if (transitioning || sendBlocked) return
    if (!client?.connected) {
      setTemporarySend(null)
      setSendError('The daemon disconnected. The draft was kept.')
      return
    }
    if (slot?.version !== temporarySend.version) {
      setTemporarySend(null)
      setSendError('The draft changed. Review it before sending.')
      return
    }
    setTemporarySend(null)
    void submit()
  }, [
    temporarySend, transitioning, sendBlocked, task.id, task.incognito,
    task.workspace, client, store, slot?.version,
  ])
  useEffect(() => {
    if (openingSidePrompt && claimSidePrompt(openingSidePrompt, slot?.version)) void submit()
  }, [openingSidePrompt])
  async function submit(steer = false, canned?: PromptId) {
    const slot = store.drafts[draftTarget.id]
    if (
      promptBlocked ||
      transitioningRef.current ||
      sendBlocked ||
      !slot ||
      (!slot.draft.text?.trim() && !slot.draft.attachments?.length && !slot.draft.annotations?.length) ||
      !['ready', 'disabled', 'offline'].includes(state.status) ||
      !client?.connected ||
      !!state.queueRecoveryError ||
      uncertain ||
      sending ||
      checkingDelivery ||
      pickingRef.current
    )
      return
    const version = slot.version
    const text = slot.draft.text ?? ''
    const leadingPaste = slot.pastes?.[0]
    const allowCommands = !canned && !isSideOpening(openingSidePrompt, version) &&
      (!leadingPaste || !!text.slice(0, leadingPaste.start).trim())
    const side = allowCommands && parseSideCommand(text)
    if (side) {
      if (task.side_chat_of || draftProjectId || !openSideChat) {
        setSendError(desktopText(locale, task.side_chat_of ? 'side_chat.no_nesting' : 'side_chat.no_task'))
        return
      }
      if (!store.beginSend(task.id)) return
      const visiting = attachmentVisit.capture()
      try {
        setSendError(null)
        await openSideChat(task, side.prompt, () => visiting() && store.drafts[draftTarget.id]?.version === version)
        store.clearCommand(draftTarget, version)
        return true
      } catch (cause) {
        if (visiting()) setSendError(cause instanceof Error ? cause.message : 'Could not open the side chat.')
      } finally {
        store.endSend(task.id)
      }
      return
    }
    if (allowCommands && clearChat && chatRole && text.trim() === '/clear') {
      if (slot.draft.attachments?.length || slot.draft.annotations?.length) {
        setSendError('Remove attachments and annotations before clearing the chat.')
        return
      }
      if (!store.beginSend(task.id)) return
      const visiting = attachmentVisit.capture()
      try {
        setSendError(null)
        if (await clearChat(chatRole, {
          sessionId: task.id,
          current: () => visiting() && store.drafts[draftTarget.id]?.version === version,
        })) store.clearSubmitted(draftTarget, version)
      } finally {
        store.endSend(task.id)
      }
      return
    }
    if (allowCommands && openCounsel && text.trim() === '/counsel' &&
        !slot.draft.attachments?.length && !slot.draft.annotations?.length) {
      if (await openCounsel()) store.clearSubmitted(draftTarget, version)
      return
    }
    if (allowCommands && task.side_chat_of && sideChatCommandHidden(/^\/([^\s]+)/u.exec(text.trim())?.[1] ?? '')) {
      setSendError(desktopText(locale, 'side_chat.command_unavailable'))
      return
    }
    const temporary = allowCommands ? parseIncognitoCommand(text) : null
    if (temporary) {
      if (!draftProjectId || !onSetIncognito) {
        setSendError(desktopText(locale, draftProjectId ? 'commands.incognito_no_draft' : 'commands.incognito_too_late'))
        return
      }
      if (!task.incognito && !incognitoDisclosureAcknowledged())
        setDisclosure({
          version, prompt: temporary.prompt, taskId: task.id,
          projectId: draftProjectId, client, store,
        })
      else await changeTemporary(version, temporary.prompt, temporary.prompt !== null)
      return
    }
    if (
      allowCommands && consumeLandSubmission(text, store, draftTarget, version, () => {
        setSendError(null)
        onLand(task, client)
      })
    )
      return
    const attachments = [...(slot.draft.attachments ?? [])] as MessageAttachment[]
    if (!store.beginSend(task.id)) return
    setSendError(null)
    try {
      const goal = /^\/goal(?:\s|$)/u.test(text.trim())
      if (allowCommands && (goal || (text.trim() === '/fast' && task.provider === 'codex'))) {
        if (!compact || compact.task.id !== task.id || compact.client !== client)
          throw new Error('Task settings are unavailable.')
        const current = () => store.drafts[draftTarget.id]?.version === version
        const handled = goal
          ? await submitGoal(compact, text, current, setGoalEditor)
          : await toggleFast(compact, current)
        if (handled) {
          store.clearCommand(draftTarget, version)
          return
        }
      }
      const title = allowCommands ? renameTitle(text) : null
      if (title) {
        await onRename(title)
        store.clearCommand(draftTarget, version)
        return
      }
      if (
        allowCommands && text.trim() === '/compact' &&
        await consumeCompact(
          text,
          compact?.task.id === task.id && compact.client === client ? compact : null,
          () => store.drafts[draftTarget.id]?.version === version,
          () => store.clearCommand(draftTarget, version),
        )
      )
        return
      const submission = prepareComposerSubmission(
        text,
        slot.draft.annotations?.map(annotation => ({ ...annotation, spans: [...annotation.spans] })),
        slot.pastes,
      )
      let annotations = submission.annotations
      if (allowCommands && !inChatPanel && !employeeRoute)
        annotations = requestAgentRename(task, text, attachments, annotations)
      const submittedDraft = { text, attachments: [...(slot.draft.attachments ?? [])], annotations: annotations?.draft.annotations }
      const submissionId = employeeRoute
        ? await sendEmployeePrompt(
            client, employeeRoute, task, submission.text, attachments, steer, annotations,
            store.recordDirectPrompt, (id) => {
              let warning = desktopText(locale, 'transcript.employee_prompt_unconfirmed')
              try {
                if (!store.recoverEmployee(client, draftTarget, submittedDraft))
                  recoverSavedDraft(localStorage, storageKey, {
                    id, draft: submittedDraft, created_at: Math.floor(Date.now() / 1000),
                  })
              } catch {
                warning += ' Could not restore the draft.'
              }
              if (mounted.current && currentClient.current === client && taskRef.current.id === task.id) setSendError(warning)
            },
          )
        : await send(task, submission.text, attachments, steer, annotations, canned ? 'suggestion' : undefined)
      if (!isSideOpening(openingSidePrompt, version) && mounted.current &&
          currentClient.current === client && taskRef.current.id === task.id)
        composerKeys?.submit(inChatPanel ? { taskId: task.id, client } : undefined)
      if (!task.incognito) recordPrompt(client, task.id, canned ?? submittedPrompt(locale, text))
      clearLandingFollowUp(client, task.id)
      store.clearSubmitted(draftTarget, version)
      if (submissionId) await store.finishQueueSave(draftTarget, submissionId)
      if (draftProjectId && !task.incognito && !task.auto_route) favorites.record?.(client, task)
      if (!task.incognito && !isSideOpening(openingSidePrompt, version))
        onSubmittedPrompt?.({ text, attachments })
      return true
    } catch (cause) {
      if (!employeeRoute && cause instanceof PromptDeliveryUncertainError && !draftProjectId)
        store.markUncertain(task.id, cause.messageId, version)
      if (!employeeRoute && cause instanceof QueuedPromptSaveUncertainError && !draftProjectId)
        store.markUncertain(
          task.id,
          cause.queuedMessage.id,
          version,
          cause.queuedMessage,
          cause.steerTurnId,
        )
      if (!task.incognito && (!draftProjectId || onFirstPromptResolved))
        store.notePendingQueueSave(draftTarget.id, version)
      if (!(cause instanceof WorkspaceRecoveryRequired && cause.announced))
        setSendError(cause instanceof Error ? cause.message : 'Could not send the message.')
    } finally {
      store.endSend(task.id)
    }
  }
  function editText(text: string, saveNow = false, pastes?: readonly InlinePaste[]) {
    store.edit(draftTarget, text, pastes)
    if (timer.current !== undefined) clearTimeout(timer.current)
    const save = () => {
      timer.current = undefined
      void store.save(draftTarget).catch(() => {})
    }
    if (saveNow) save()
    else timer.current = setTimeout(save, 500)
  }
  function writeSelection(
    field: HTMLTextAreaElement,
    edit: ComposerSelection,
    completionCurrent?: () => boolean,
  ) {
    nativeField.request(edit)
    editText(edit.value, !!completionCurrent, edit.pastes)
    const version = store.drafts[draftTarget.id]!.version
    const current = attachmentVisit.capture()
    setTimeout(() => {
      if (!current() || input.current !== field || field.value !== edit.value ||
          store.drafts[draftTarget.id]?.version !== version) return
      if (completionCurrent) {
        if (!completionCurrent()) return
        field.focus()
      }
      field.setSelectionRange(edit.start, edit.end, edit.direction)
    }, 0)
    return version
  }
  function applyTextEdit(
    field: HTMLTextAreaElement,
    edit: {
      value: string
      cursor: number
      fold?: boolean
      insertedPastes?: readonly InlinePaste[]
      pastes?: readonly InlinePaste[]
    },
    completionCurrent?: () => boolean,
  ) {
    const slot = store.drafts[draftTarget.id]
    const current = slot?.version
    const before = composerSelection(slot?.draft.text ?? '', field)
    before.pastes = slot?.pastes ?? []
    const inserted = edit.insertedPastes ?? edit.fold
    const pastes = edit.pastes ?? (inserted
      ? splicePastes(before.pastes, before.start, before.end, edit.cursor, inserted)
      : editedPastes(before.pastes, before.value, edit.value, edit.cursor))
    const after = { value: edit.value, start: edit.cursor, end: edit.cursor, pastes }
    const next = writeSelection(field, after, completionCurrent)
    editHistory.record(current, next, before, after)
    if (edit.fold) {
      const chip = pastes?.find(paste => paste.end === edit.cursor)
      if (chip) classifyPaste(chip.revision)
    }
  }
  function classifyPaste(revision: string) {
    if (task.side_chat_of || !client?.connected) return
    const visit = attachmentVisit.capture()
    const active = () => mounted.current && currentClient.current === client && visit()
    void store.classifyPaste(client, draftTarget, revision, active).then(updated => {
      if (updated && active()) nativeField.sync()
    })
  }
  function attachPasted(
    load: (client: WakuClient, current: () => boolean) => Promise<MessageAttachment[]>,
  ) {
    if (!editable) return
    if (!client?.connected) return setSendError(desktopText(locale, 'errors.daemon_disconnected'))
    if (pickingRef.current) return setSendError('Wait for the current attachment to finish, then paste again.')
    const visit = attachmentVisit.capture()
    const current = () => mounted.current && visit() && !transitioningRef.current
    pickingRef.current = true
    setPicking(true)
    setSendError(null)
    void importComposerAttachments(client, store, draftTarget, current, load)
      .catch((cause) => {
        if (current()) setSendError(cause instanceof Error ? cause.message : 'Could not attach files.')
      })
      .finally(() => {
        pickingRef.current = false
        if (mounted.current) setPicking(false)
      })
  }
  function removeAttachment(index: number, attachment: MessageAttachment) {
    const current = store.drafts[draftTarget.id]?.draft.attachments ?? []
    const target = current[index]
    if (!editable || target?.path !== attachment.path || target.blob_reference !== attachment.blob_reference)
      return
    store.setAttachments(draftTarget, current.filter((_, i) => i !== index))
    void store.save(draftTarget).catch(() => {})
    input.current?.focus()
  }
  const approvalBlocked = !editable || !client?.connected || sendBlocked || sending || !!uncertain ||
    checkingDelivery || picking || !!state.queueRecoveryError || !!goalEditor || !!disclosure || escapeBlocked
  const approvalShortcut = !approvalBlocked && emptyApprovalDraft(slot)
  const landOffer = useLandSuggestion(
    client, landCheckout, suggestLand && client?.connected ? landTurn ?? null : null,
  )
  const followUpAction = useContext(LandingFollowUpAction)
  const { offer } = useSnapshot(landingFollowUp(client))
  const followUp = followUpAction && offer && matchesFollowUp(task, offer) &&
    landCheckout === JSON.stringify([offer.daemon, offer.cwd]) ? offer : null
  const predictions = predictionQueue(client)
  const ticket = useSnapshot(predictions)[task.id]
  const templates = useSnapshot(suggestedPrompts.state)
  const canSuggest = !promptBlocked && !!client?.connected && !busy && !approval && !draftProjectId &&
    !task.incognito && !task.planning && task.status === 'idle' && !task.queued_messages?.length
  const canPredict = canSuggest && choices.enabled
  const resumeTask = useMemo(() => continuationTarget(task, usageLive?.session, savedTranscript),
    [task, usageLive?.session, savedTranscript])
  const turnId = resumeTask?.turns.at(-1)?.id
  const status = useSnapshot(statusStore(client))[turnId ?? '']
  const review = counsel && resumeTask && (usageLive || savedTranscript) && canReview(resumeTask)
  const resumeId = turnId ?? (review ? task.id : undefined)
  const continuation = !promptBlocked && resumeTask && !draftProjectId && !approval && !busy && emptyApprovalDraft(slot)
    ? review ? 'ready' : continueState(resumeTask, choices.markers ? status : undefined)
    : undefined
  const resumed = useRef<string | null>(null)
  async function resumeTurn() {
    if (!resumeTask || continuation !== 'ready' || approvalBlocked || !resumeId || resumed.current === resumeId ||
        transitioningRef.current || !emptyApprovalDraft(store.drafts[draftTarget.id]) ||
        !store.beginSend(task.id)) return
    const version = slot?.version ?? 0
    setSendError(null)
    try {
      const receipt = await send(resumeTask, review ? counselReviewPrompt : continuePrompt, [], false, undefined, 'continue')
      resumed.current = resumeId
      if (receipt) await store.finishQueueSave(draftTarget, receipt)
    } catch (cause) {
      if (cause instanceof PromptDeliveryUncertainError)
        store.markUncertain(task.id, cause.messageId, version)
      if (!task.incognito) store.notePendingQueueSave(draftTarget.id, version)
      if (!(cause instanceof WorkspaceRecoveryRequired && cause.announced))
        setSendError(cause instanceof Error ? cause.message : 'Could not continue the task.')
    } finally {
      store.endSend(task.id)
    }
  }
  const reserved = canSuggest && choices.markers && !followUp && !ticket?.notification &&
    status?.session === task.id && status.generation === (task.history_generation ?? 0) && status.reserved
  const statusId = reserved && status.action && !choices.disabled.includes(status.action) ? status.action : undefined
  const automatic = useRef<DispatchAutomatic | null>(null)
  const visit = useMemo(() => ({}), [client, task.id, landCheckout])
  const currentVisit = useRef(visit)
  useEffect(() => {
    if (!client || !canPredict || !ticket || ticket.started) return
    let interrupted = !!landCheckout && !!pendingGitOperation(landCheckout)
    const stop = landCheckout ? watchGitOperation(landCheckout, () => { interrupted = true }) : undefined
    void claimPrediction(client, task.id, (action, turn) =>
      !interrupted && currentVisit.current === visit && !!automatic.current?.(action, turn),
    ).finally(stop)
  }, [client, canPredict, task.id, ticket?.turn, ticket?.started, visit, landCheckout])
  const dispatchGit = useContext(GitSuggestionAction)
  const checkout = useSnapshot(checkoutSignals(client))[task.id]
  const changing = useSyncExternalStore(
    notify => landCheckout ? watchGitOperation(landCheckout, notify) : () => {},
    () => !!landCheckout && !!pendingGitOperation(landCheckout),
  )
  const prRevision = useSnapshot(pullRequestRevision(client)).value
  const inbox = useContext(InboxActions)
  const { snapshot: inboxSnapshot } = useGithubInbox()
  useEffect(() => {
    if (!client || inbox?.client !== client || !canPredict || followUp || changing) return
    let interrupted = false
    const stop = landCheckout ? watchGitOperation(landCheckout, () => { interrupted = true }) : undefined
    const current = () => currentVisit.current === visit && !!automatic.current && !interrupted
    void inbox.actions.claim(task, current, (action, turn) =>
      current() && !!automatic.current?.(action, turn)).finally(stop)
  }, [inbox, inboxSnapshot.threads, client, canPredict, visit, task.id, task.last_reply_at,
    prRevision, checkout, changing, followUp])
  const openPR = useMemo(() => !!client && canSuggestPR(client, task.id),
    [client, task.id, checkout, prRevision])
  const matchesCheckout = !ticket?.cwd || (ticket.cwd === checkout?.cwd && ticket.branch === checkout.branch)
  const candidate = canPredict && !reserved && !followUp && ticket?.pick && !choices.disabled.includes(ticket.pick) &&
    matchesCheckout && (ticket.pick !== 'open-pr' || openPR) ? ticket.pick : undefined
  const gitAction = canPredict && !reserved && !followUp && !ticket?.notification && !changing && dispatchGit && landCheckout
    ? suggestedGitAction(checkout, choices.disabled, candidate) : undefined
  const promptId = statusId ?? (!gitAction && candidate !== 'commit' && candidate !== 'push' && candidate !== 'land' ? candidate : undefined)
  const canned = promptId ? statusPrompt(locale, promptId, templates.overrides, statusId ? status?.check : undefined) : null
  const suggestion = followUp
    ? followUp.phase === 'push' ? 'Push changes' : followUp.phase === 'queued' ? null : 'Archive'
    : gitAction ? desktopText(locale, `suggestions.${gitAction}`)
    : canned ? shortLabel(canned.label) : landOffer ? 'Land' : null
  const showSuggestion = !promptBlocked && !approval && approvalShortcut && !!suggestion
  const gitOffer = gitAction && checkout && client && landCheckout
    ? { action: gitAction, taskId: task.id, client, checkout: landCheckout, revision: checkout.revision }
    : null
  const displayedGit = useRef<typeof gitOffer>(null)
  const displayedPrompt = useRef<typeof canned>(null)
  useLayoutEffect(() => {
    displayedPrompt.current = canned
    displayedGit.current = gitOffer
    return () => { displayedPrompt.current = null; displayedGit.current = null }
  }, [canned, gitOffer])
  function canAcceptSuggestion() {
    const field = input.current as HTMLTextAreaElement | null
    return approvalShortcut && !store.sending[task.id] && !store.uncertain[task.id] &&
      !store.queueRecoveryError && field?.value?.trim() === '' && !pickingRef.current &&
      !transitioningRef.current && emptyApprovalDraft(store.drafts[draftTarget.id])
  }
  useLayoutEffect(() => {
    currentVisit.current = visit
    automatic.current = (action, turn) => {
      if (!client?.connected || !canPredict || followUp || changing || !canAcceptSuggestion() ||
          predictions[task.id]?.turn !== turn || predictions[task.id]?.pick !== action ||
          (landCheckout && pendingGitOperation(landCheckout))) return false
      if (action === 'push') {
        return !!checkout && !!landCheckout && !!dispatchGit?.({
          action, taskId: task.id, client, checkout: landCheckout, revision: checkout.revision,
        })
      }
      if (action === 'land') {
        if (landTurn?.turn !== turn || !landOffer?.()) return false
        onLand(task, client)
        return true
      }
      const text = promptText(locale, action, suggestedPrompts.state.overrides).prompt
      store.edit(draftTarget, text)
      void submit(false, action)
      return true
    }
    return () => { automatic.current = null }
  })
  function acceptSuggestion() {
    if (!canAcceptSuggestion()) return
    if (approval) approval.approve()
    else if (client && followUp) followUpAction?.(client, followUp)
    else if (gitOffer) {
      if (displayedGit.current !== gitOffer || !suggestions.state.enabled ||
        suggestions.state.disabled.includes(gitOffer.action)) return
      const latest = predictions[task.id]
      if (gitOffer.action !== 'sync' && (latest?.pick !== gitOffer.action || latest.turn !== ticket?.turn)) return
      if (dispatchGit?.(gitOffer) && gitOffer.action !== 'sync') {
        actionJournal(gitOffer.client).adopt(latest?.predictionId)
        delete predictions[task.id]
      }
    }
    else if (client && statusId && turnId && canned && displayedPrompt.current === canned) {
      const latest = statusStore(client)[turnId]
      if (!suggestions.state.markers || latest?.action !== statusId || latest.session !== task.id ||
        suggestions.state.disabled.includes(statusId)) return
      const value = statusPrompt(locale, statusId, suggestedPrompts.state.overrides, latest.check)
      if (value.label !== canned.label || value.prompt !== canned.prompt) return
      store.edit(draftTarget, value.prompt)
      void submit(false, statusId)
    }
    else if (!canned && client && landOffer?.()) {
      if (ticket?.pick === 'land') actionJournal(client).adopt(ticket.predictionId)
      delete predictions[task.id]
      onLand(task, client)
    }
    else if (client && promptId && canned && displayedPrompt.current === canned && predictions[task.id]?.turn === ticket?.turn &&
      predictions[task.id]?.pick === promptId && suggestions.state.enabled && !suggestions.state.disabled.includes(promptId)) {
      if (promptId === 'open-pr' && !canSuggestPR(client, task.id)) return
      const latest = promptText(locale, promptId, suggestedPrompts.state.overrides)
      if (latest.label !== canned.label || latest.prompt !== canned.prompt) return
      actionJournal(client).adopt(ticket?.predictionId)
      delete predictions[task.id]
      store.edit(draftTarget, canned.prompt)
      void submit(false, promptId)
    }
  }
  function pasteText(text: string, preventDefault: () => void, native?: NativePaste) {
    const field = input.current as HTMLTextAreaElement | null
    if (!field || !text) return
    const connected = client?.connected && !pickingRef.current
    const allowSubmit = connected && !sendBlocked && !sending && !uncertain &&
      !checkingDelivery && !state.queueRecoveryError && !transitioningRef.current
    const words = allowSubmit ? pasteSubmitWords : null
    const clip = readClipboardPastes(text, words)
    const start = field.selectionStart ?? field.value.length
    const paste = clip ? {
      kind: 'insert' as const,
      value: field.value.slice(0, start) + clip.text + field.value.slice(field.selectionEnd ?? start),
      cursor: start + clip.text.length,
      insertedPastes: clip.pastes,
      submit: clip.submit,
    } : composerPasteEdit(text, words, field)
    if (paste.kind === 'native') {
      if (native && !native(text)) applyTextEdit(field, {
        value: field.value.slice(0, start) + text + field.value.slice(field.selectionEnd ?? start),
        cursor: start + text.length,
        insertedPastes: [],
      })
      return
    }
    if (paste.kind === 'attachment') {
      // Never let a rejected upload fall through to native textarea insertion.
      preventDefault()
      attachPasted(async (client, current) => [
        await importPastedText(client, paste.text, paste.bytes, current),
      ])
      return
    }
    preventDefault()
    if (field.value !== (store.drafts[draftTarget.id]?.draft.text ?? '')) {
      setSendError('The draft changed. Paste again to use the current selection.')
      return
    }
    if (paste.kind === 'insert') {
      if (native && !paste.submit) {
        const chips = 'insertedPastes' in paste ? paste.insertedPastes : paste.fold
        if (native(paste.value.slice(start, paste.cursor), chips)) return
      }
      applyTextEdit(field, paste)
      if (!paste.submit) return
    }
    const advance = capturePasteAdvance?.()
    void submit().then((sent) => {
      if (sent && mounted.current && currentClient.current === client) advance?.()
    })
  }
  function handleComposerKey(event: Parameters<typeof picker.handleKey>[0] & { defaultPrevented: boolean }) {
    if (promptBlocked) return
    if (workItemPicker.handleKey(event) || filePicker.handleKey(event) || picker.handleKey(event)) return
    if (event.nativeEvent.isComposing) return
    if (editable && event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey &&
        !event.defaultPrevented && /^[cx]$/i.test(event.key)) {
      const field = input.current as HTMLTextAreaElement | null
      const current = store.drafts[draftTarget.id]
      if (!field || !current?.pastes?.length || field.value !== current.draft.text) return
      const selection = composerSelection(field.value, field)
      if (!copyClipboardPastes({ ...selection, pastes: current.pastes })) return
      event.preventDefault()
      event.stopPropagation()
      if (event.key.toLowerCase() === 'x') {
        const { value, start, end } = selection
        applyTextEdit(field, { value: value.slice(0, start) + value.slice(end), cursor: start, insertedPastes: [] })
      }
      return
    }
    if (editable && event.metaKey && !event.ctrlKey && !event.altKey &&
        event.key.toLowerCase() === 'z') {
      const field = input.current as HTMLTextAreaElement | null
      const current = store.drafts[draftTarget.id]
      if (field && current && field.value === current.draft.text &&
          editHistory.move(current.version, field.value, event.shiftKey,
            (edit) => writeSelection(field, edit))) {
        event.preventDefault()
        event.stopPropagation()
      }
      return
    }
    if (editable && event.key.length === 1 && !event.defaultPrevented) {
      const field = input.current as HTMLTextAreaElement | null
      const current = store.drafts[draftTarget.id]
      const wrap = field && current && wrapComposerSelection(event, current.draft.text ?? '', field, current.pastes)
      if (field && current && wrap) {
        event.preventDefault()
        event.stopPropagation()
        const version = current.version
        const next = writeSelection(field, wrap.after)
        editHistory.record(version, next, wrap.before, wrap.after)
        return
      }
    }
    const action = composerListKey(event, process.env.ONE_PLATFORM === 'macos')
    if (action) {
      const field = input.current as HTMLTextAreaElement | null
      if (!editable || !field) return
      const current = store.drafts[draftTarget.id]
      const value = current?.draft.text ?? ''
      if (field.value !== value) return
      if (action === 'backspace' && !value) {
        const attachments = slot?.draft.attachments
        if (!attachments?.length || current?.version !== slot.version) return
        event.preventDefault()
        event.stopPropagation()
        removeAttachment(attachments.length - 1, attachments[attachments.length - 1] as MessageAttachment)
        return
      }
      const start = field.selectionStart ?? value.length
      const end = field.selectionEnd ?? start
      const edit = start === end ? draftListEdit(value, start, action, current?.pastes) : null
      if (edit) {
        event.preventDefault()
        event.stopPropagation()
        if (edit.value !== value) applyTextEdit(field, edit)
      } else if (action === 'newline' && event.ctrlKey) {
        // Control-Return is a literal newline on macOS, even outside a list.
        event.preventDefault()
        applyTextEdit(field, {
          value: value.slice(0, start) + '\n' + value.slice(end),
          cursor: start + 1,
        })
      }
      return
    }
    if (event.key !== 'Enter' || event.shiftKey || event.altKey) return
    event.preventDefault()
    if ((approval || showSuggestion) && approvalShortcut && (event.metaKey || event.ctrlKey)) {
      if (!event.repeat) acceptSuggestion()
      return
    }
    if (continuation) {
      if (!event.repeat) void resumeTurn()
      return
    }
    const submission = composerSubmitAction(event, enterSteers, store.drafts[draftTarget.id]?.draft)
    if (submission === 'oldest') {
      if (event.repeat || approvalBlocked || approval || !busy || !steerOldest ||
        draftProjectId || task.archived_at != null || (input.current as HTMLTextAreaElement | null)?.value.trim()) return
      const turn = (usageLive?.session ?? task).turns.at(-1)
      const visiting = attachmentVisit.capture()
      setSendError(null)
      void steerOldest(turn?.status === 'running' ? turn.id : null).catch(cause => {
        if (mounted.current && visiting())
          setSendError(cause instanceof Error ? cause.message : 'Could not steer.')
      })
      return
    }
    void submit(submission === 'steer')
  }
  function focusComposer() {
    composerKeys?.focus(inChatPanel ? { taskId: task.id, client } : undefined)
    picker.onFocus()
    filePicker.onFocus()
    workItemPicker.onFocus()
  }
  function blurComposer() { picker.onBlur(); filePicker.onBlur(); workItemPicker.onBlur() }
  function selectComposer() { picker.trackCursor(); filePicker.trackCursor(); workItemPicker.trackCursor() }
  function changeComposer(text: string, pastes?: readonly InlinePaste[], handoff?: ComposerEdit) {
    if (!editable) return
    const previous = store.drafts[draftTarget.id]?.version
    editText(text, false, pastes)
    editHistory.nativeEdit(previous, store.drafts[draftTarget.id]!.version, handoff)
  }
  const [pasteEditor, setPasteEditor] = useState<(PasteEditorTarget & { owner: typeof editHistory }) | null>(null)
  const editingPaste = pasteEditor?.owner === editHistory && editable &&
    slot?.pastes?.some(paste => paste.revision === pasteEditor.revision) ? pasteEditor : null
  useLayoutEffect(() => {
    if (pasteEditor && !editingPaste) setPasteEditor(null)
  }, [pasteEditor, editingPaste])
  function closePasteEditor(replacement?: string) {
    setPasteEditor(null)
    const field = input.current as HTMLTextAreaElement | null
    if (!editingPaste || !field || !mounted.current || transitioningRef.current) return
    const current = store.drafts[draftTarget.id]
    if (replacement !== undefined && current?.pastes && field.value === current.draft.text) {
      const edit = replaceInlinePaste(field.value, current.pastes, editingPaste, replacement)
      if (edit) {
        if (nativeField.replacePaste?.(editingPaste, edit)) return
        applyTextEdit(field, { ...edit, fold: !!replacement.trim() })
      }
    }
    field.focus()
  }
  const nativeField = useComposerField({
    owner: editHistory, input,
    enabled: editable && !!slot?.pastes?.length,
    label: desktopText(locale, 'a11y.composer'),
    picker: !!(picker.popup || filePicker.popup || workItemPicker.popup),
    read() {
      const current = store.drafts[draftTarget.id]
      return { text: current?.draft.text ?? '', pastes: current?.pastes ?? [] }
    },
    focus: focusComposer, blur: blurComposer, select: selectComposer, change: changeComposer,
    editPaste: task.side_chat_of ? undefined : source => setPasteEditor({ ...source, owner: editHistory }),
    openPaste(source) {
      const current = attachmentVisit.capture()
      openPastedText?.(source, () => {
        if (mounted.current && current()) input.current?.focus()
      })
    },
    copyForCut: copyClipboardPastes,
    classifyPaste,
    paste(insert) {
      const { paths, image, text } = composerClipboard()
      if (paths.length) attachPasted((client, current) => importClipboardFiles(client, paths, current))
      else if (image) attachPasted(async (client, current) => [
        await importAttachmentBytes(client, 'image.png', 'image/png', new Uint8Array(image), current),
      ])
      else pasteText(text, () => {}, insert)
    },
    key(key, metaKey, repeat, shiftKey) {
      handleComposerKey({ key, metaKey, shiftKey, repeat, ctrlKey: false, altKey: false,
        defaultPrevented: false, nativeEvent: {}, preventDefault() {}, stopPropagation() {} })
    },
  })
  return (
    <div className={styles.root}>
      {editingPaste && <PasteEditor key={editingPaste.revision} source={editingPaste} close={closePasteEditor} />}
      {chatIntro}
      {disclosure && (
        <IncognitoDisclosure
          cancel={() => setDisclosure(null)}
          confirm={() => {
            const pending = disclosure
            setDisclosure(null)
            if (
              pending.taskId !== task.id || pending.projectId !== draftProjectId ||
              pending.client !== client || pending.store !== store || task.incognito
            ) {
              setSendError('The task changed. Review the draft before continuing.')
              return
            }
            acknowledgeIncognitoDisclosure()
            void changeTemporary(pending.version, pending.prompt, pending.prompt !== null)
          }}
        />
      )}
      {goalEditor && (
        <GoalDialog
          editor={goalEditor}
          onClose={() => {
            setGoalEditor(null)
            if (goalEditor.target.current()) input.current?.focus()
          }}
        />
      )}
      {!promptBlocked && picker.popup}
      {!promptBlocked && filePicker.popup}
      {!promptBlocked && workItemPicker.popup}
      {showSuggestion && <LandSuggestionChip git={gitAction} prompt={canned?.prompt} label={suggestion} accept={acceptSuggestion}>
        <FloatingStatus client={client} task={task} turn={turnId} composer />
      </LandSuggestionChip>}
      {approval && (
        <PlanApprovalChip approve={approval.approve} shortcut={approvalShortcut}
          error={approval.error} disabled={approvalBlocked} />
      )}
      <div className={styles.surface}>
        {rich && slot && (
          <div className={styles.annotationChip}>
            <span>
              {slot.draft.annotations!.length}{' '}
              {slot.draft.annotations!.length === 1 ? 'annotation' : 'annotations'}
            </span>
            <button
              type="button"
              className={styles.annotationClear}
              aria-label="Remove all annotations"
              disabled={!editable}
              onClick={() => {
                try {
                  if (!store.clearAnnotations(draftTarget, slot.version))
                    throw new Error('The draft changed. Review it before removing annotations.')
                  setSendError(null)
                  void store.save(draftTarget).catch(() => {})
                } catch (cause) {
                  setSendError(
                    cause instanceof Error ? cause.message : 'Could not remove annotations.',
                  )
                }
              }}
            >
              <svg
                width="10"
                height="10"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                <path d="m6 6 12 12M18 6 6 18" />
              </svg>
            </button>
          </div>
        )}
        {!!slot?.draft.attachments?.length && (
          <div className={styles.attachments}>
            {slot.draft.attachments.map((attachment, index) => (
              <AttachmentContextMenu
                key={`${attachment.path}-${index}`}
                path={attachment.path}
                canReveal={revealLocalAttachments && !!client?.connected}
              >
                <div className={`${styles.attachment} ${attachment.is_image ? styles.imageAttachment : ''}`}>
                  <AttachmentPreview client={client} attachment={attachment} />
                  {!attachment.is_image && (
                    attachment.pasted_text_preview != null ? (
                      <Tooltip.Root>
                        <Tooltip.Trigger
                          render={openPastedText && attachment.blob_reference ? undefined : <span tabIndex={0} />}
                          className={styles.pastedTextLabel}
                          onKeyDown={(event) => {
                            if (event.nativeEvent.isComposing || !editable ||
                              (event.key !== 'Backspace' && event.key !== 'Delete')) return
                            event.preventDefault()
                            event.stopPropagation()
                            removeAttachment(index, attachment as MessageAttachment)
                          }}
                          onClick={(event) => {
                            if (!openPastedText || !attachment.blob_reference) return
                            const button = event.currentTarget
                            openPastedText(attachment as MessageAttachment, () => {
                              if (mounted.current) button.focus()
                            })
                          }}
                        >
                          {attachment.name === 'paste.txt' ? desktopText(locale, 'composer.pasted_block') : attachment.name}
                        </Tooltip.Trigger>
                        <Tooltip.Popup side="top" sideOffset={4} className={styles.pastedTextPreview}>
                          {attachment.pasted_text_preview}
                        </Tooltip.Popup>
                      </Tooltip.Root>
                    ) : <span>{attachment.name}</span>
                  )}
                  <button
                    className={`retry-button ${attachment.is_image ? styles.removeImage : ''}`}
                    type="button"
                    aria-label={attachment.pasted_text_preview != null
                      ? desktopText(locale, 'composer.remove_pasted_block')
                      : desktopText(locale, 'composer.remove_attachment', { name: attachment.name })}
                    disabled={!editable}
                    onClick={() => removeAttachment(index, attachment as MessageAttachment)}
                  >
                    <svg
                      width="12"
                      height="12"
                      viewBox="0 0 24 24"
                      fill="none"
                      stroke="currentColor"
                      strokeWidth="2"
                      strokeLinecap="round"
                      aria-hidden="true"
                    >
                      <path d="m6 6 12 12M18 6 6 18" />
                    </svg>
                  </button>
                </div>
              </AttachmentContextMenu>
            ))}
          </div>
        )}
        {nativeField.element ?? <TextArea
          ref={input}
          aria-label={desktopText(locale, 'a11y.composer')}
          onFocus={focusComposer}
          onBlur={blurComposer}
          onSelect={selectComposer}
          value={slot?.draft.text ?? ''}
          readOnly={!editable}
          placeholder={task.side_chat_of ? desktopText(locale, 'side_chat.placeholder') : employeeRoute ? employeeRoute.direct
            ? desktopText(locale, 'boss.command_placeholder_direct', { name: employeeRoute.employee.name })
            : desktopText(locale, 'boss.command_placeholder_employee') : desktopText(locale, 'input.do_anything')}
          onPaste={(event) => {
            if (!editable) {
              event.preventDefault()
              return
            }
            const text = event.clipboardData.getData('text/plain')
            const filesFirst = event.clipboardData.types[0] === 'Files'
            if (!text || filesFirst) {
              // Finder folders need their paths so they can be imported as directories.
              const paths = clipboardFilePaths()
              if (paths.length) {
                event.preventDefault()
                attachPasted((client, current) => importClipboardFiles(client, paths, current))
                return
              }
              const files = Array.from(event.clipboardData.files)
              if (files.length) {
                event.preventDefault()
                attachPasted((client, current) => importPastedFiles(client, files, current))
                return
              }
            }
            pasteText(text, () => event.preventDefault())
          }}
          onKeyDown={handleComposerKey}
          onValueChange={(text) => {
            const current = store.drafts[draftTarget.id]
            const field = input.current as HTMLTextAreaElement | null
            const caret = field?.value === text ? field.selectionStart ?? undefined : undefined
            changeComposer(text, editedPastes(current?.pastes, current?.draft.text ?? '', text, caret))
          }}
          data-blocked={promptBlocked}
          className={styles.input}
        />}
        {promptBlocked && (
          <div className={styles.restriction} role="status">
            {employeeRoute.reason}
            {employeeRoute.openSuccessor && (
              <SuccessorButton type="button" onClick={employeeRoute.openSuccessor}>
                {desktopText(locale, 'boss.message_current_employee')}
              </SuccessorButton>
            )}
          </div>
        )}
        {message && (
          <div className={styles.status} role="status">
            {message}
          </div>
        )}
        {sendError && (
          <div className={styles.error} role="alert">
            {sendError}
          </div>
        )}
        {uncertain && (
          <div className={styles.status} role="status">
            {uncertain.queuedMessage
              ? uncertain.steerTurnId
                ? 'Checking the task will retry a saved steer on its original turn. '
                : 'The follow-up may have been saved. Check the task before sending again. '
              : uncertain.journaled
                ? 'A message may have been accepted. Check the task before sending this draft again. '
                : 'The message may have been accepted. Check the task before sending again. '}
            <button
              className="retry-button"
              type="button"
              disabled={!client?.connected || checkingDelivery}
              onClick={() => {
                if (!client?.connected || checkingDelivery) return
                setMissingMessageId(null)
                setCheckingDelivery(true)
                const check = async () => {
                  let found: boolean
                  if (uncertain.queuedMessage) {
                    found = await checkQueuedSave(
                      task.id,
                      uncertain.queuedMessage as QueuedMessage,
                      uncertain.steerTurnId,
                    )
                  } else {
                    const sessionId = uncertain.firstTurn?.taskId ?? uncertain.routedTo ?? task.id
                    const response = await client.request({ type: 'hydrateSession', sessionId })
                    if (response.type !== 'session') throw new Error('Could not check the task.')
                    const original = response.session
                    if (original && original.id !== sessionId) throw new Error('The task changed.')
                    if (uncertain.firstTurn) {
                      found = !!original && firstPromptStarted(
                        original, task.project_id, uncertain.firstTurn, uncertain.messageId,
                      )
                    } else {
                      if (!original) throw new Error('Could not check the task.')
                      found = original.messages.some((item) => item.id === uncertain.messageId) ||
                        !!(uncertain.journaled && original.queued_messages?.some(
                          (item) => !item.hidden && item.id === uncertain.messageId,
                        ))
                    }
                  }
                  if (currentClient.current !== client || !client.connected)
                    throw new Error('The daemon connection changed while checking the task.')
                  if (!found) {
                    if (!uncertain.journaled) throw new Error('Delivery is still uncertain. Check again later.')
                    setMissingMessageId(uncertain.messageId)
                    return
                  }
                  await store.resolveUncertain(draftTarget, uncertain.messageId)
                  if (uncertain.firstTurn) onFirstPromptResolved?.(uncertain.firstTurn.taskId)
                }
                void check()
                  .then(() => {
                    setSendError(null)
                  })
                  .catch((cause) =>
                    setSendError(
                      cause instanceof Error ? cause.message : 'Could not check the task.',
                    ),
                  )
                  .finally(() => setCheckingDelivery(false))
              }}
            >
              {checkingDelivery ? 'Checking…' : 'Check task'}
            </button>
            {missingMessageId === uncertain.messageId && uncertain.journaled && (
              <span>
                {' '}The message could still arrive. Sending the draft again may duplicate it.{' '}
                <button
                  className="retry-button"
                  type="button"
                  disabled={checkingDelivery}
                  onClick={() => {
                    setCheckingDelivery(true)
                    void store.resolveUncertain(draftTarget, uncertain.messageId, 'missing')
                      .then(() => {
                        if (uncertain.firstTurn) onFirstPromptResolved?.(uncertain.firstTurn.taskId)
                        setSendError(null)
                      })
                      .catch((cause) => setSendError(cause instanceof Error ? cause.message : 'Could not update recovery state.'))
                      .finally(() => setCheckingDelivery(false))
                  }}
                >
                  Allow sending again
                </button>
              </span>
            )}
          </div>
        )}
        <div className={styles.actions}>
          {employeeRoute && <EmployeeDestination route={employeeRoute} disabled={sending || !!uncertain} />}
          <AccessCommandHost.Provider value={accessCommand}>{modelControls}</AccessCommandHost.Provider>
          {task.incognito && (
            <IncognitoChip
              disabled={!editable || sending || sendBlocked}
              disable={disableTemporary}
            />
          )}
          <SavedDraftControl
            key={storageKey}
            storageKey={storageKey}
            directory={draftDirectory}
            project={task.project_id}
            store={store}
            target={draftTarget}
            input={input}
            blocked={promptBlocked || sending || !!uncertain || !!task.incognito}
            report={setSendError}
          />
          {goalState && compact && compact.client === client && compact.task.id === task.id && (
            <GoalChip
              goal={goalState}
              busy={busy}
              open={() => {
                if (!compact.current()) return
                setGoalEditor({
                  target: compact,
                  goal: goalState,
                  objective: goalState.objective,
                  replace: false,
                  managed: !!goalState.managedId || task.provider !== 'codex',
                })
              }}
            />
          )}
          {showDictation && <DictationChip dictation={dictation} />}
          <div className={footer.spacer} />
          <SendButton
            type="button"
            aria-label={desktopText(locale, 'file_picker.attach')}
            disabled={!editable || !client?.connected || picking}
            onClick={() => {
              if (!client?.connected) return
              attachPasted((_client, current) => pick(current))
            }}
          >
            <svg
              width="15"
              height="15"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path d="m16 6-8.414 8.586a2 2 0 0 0 2.829 2.829l8.414-8.586a4 4 0 1 0-5.657-5.657l-8.379 8.551a6 6 0 1 0 8.485 8.485l8.379-8.551" />
            </svg>
          </SendButton>
          {busy && (
            <SendButton
              type="button"
              aria-label={desktopText(locale, 'composer.stop')}
              disabled={stopping || !client?.connected}
              onClick={() => void stopCurrent()}
            >
              {escapeArmed ? (
                'Esc'
              ) : (
                <svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true">
                  <rect x="6" y="6" width="12" height="12" rx="2.5" fill="currentColor" />
                </svg>
              )}
            </SendButton>
          )}
          {continuation && !rewinding ? (
            <ContinueButton
              type="button"
              aria-label={desktopText(locale, continuation === 'queued' ? 'composer.continue_queued' : 'composer.continue')}
              disabled={approvalBlocked || continuation === 'queued' || resumed.current === resumeId}
              onClick={() => void resumeTurn()}
            >
              <svg className={continuation === 'queued' || sending ? styles.spinner : undefined}
                width="13" height="13" viewBox="0 0 24 24" aria-hidden="true">
                {continuation === 'queued' || sending ? (
                  <path d="M21 12a9 9 0 1 1-9-9" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
                ) : (
                  <path d="M7 4.5v15c0 .9 1 1.5 1.8 1l11.9-7.5c.8-.5.8-1.6 0-2.1L8.8 3.4C8 3 7 3.6 7 4.5Z" fill="currentColor" />
                )}
              </svg>
            </ContinueButton>
          ) : (
            <SendButton
              type="button"
              aria-label={rewinding ? 'Rewinding…' : undefined}
              disabled={
                !editable ||
                !client?.connected ||
                !!state.queueRecoveryError ||
                !!uncertain ||
                sendBlocked ||
                sending ||
                checkingDelivery ||
                picking ||
                (!slot?.draft.text?.trim() && !slot?.draft.attachments?.length && !rich)
              }
              onClick={() => {
                void submit()
              }}
            >
              {rewinding ? (
                <svg className={styles.spinner} width="18" height="18" viewBox="0 0 24 24"
                  fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
                  <path d="M21 12a9 9 0 1 1-9-9" />
                </svg>
              ) : desktopText(locale, sending ? 'transcript.sending_prompt' : 'common.send')}
            </SendButton>
          )}
        </div>
        {(state.status === 'error' || slot?.error) && (
          <button
            className="retry-button"
            type="button"
            onClick={() => {
              if (state.status === 'error') void store.load()
              else void store.save(draftTarget).catch(() => {})
            }}
          >
            Retry
          </button>
        )}
      </div>
      {usageLive !== undefined && (
        <div className={footer.footer}>
          {client?.connected && panelCheckout ? (
            <EmployeeWorkspace client={client} task={task} checkout={panelCheckout} project={draftDirectory.name} />
          ) : client?.connected && (
            <ComposerProject
              key={JSON.stringify([task.id, task.project_id])}
              client={client}
              task={task}
              store={store}
              draft={!!draftProjectId}
              label={draftDirectory.name}
              disableTemporary={disableTemporary}
              blocked={escapeBlocked || !!goalEditor || !!disclosure || sending || !!uncertain || sendBlocked}
              current={() => mounted.current && currentClient.current === client && client.connected &&
                taskRef.current.id === task.id && taskRef.current.project_id === task.project_id &&
                !!taskRef.current.incognito === !!task.incognito &&
                JSON.stringify(taskRef.current.workspace) === JSON.stringify(task.workspace)}
              restoreFocus={() => input.current?.focus()}
              onError={setSendError}
            />
          )}
          {!panelCheckout && workspaceTarget && client?.connected && (
            <ComposerWorkspace
              key={JSON.stringify([task.id, workspaceTarget.path])}
              client={client}
              task={task}
              target={workspaceTarget}
              preferences={workspaceTarget.preferences}
              blocked={overlayBlocked || !!goalEditor || !!disclosure || sending || !!uncertain || sendBlocked}
              restoreFocus={() => input.current?.focus()}
              onError={setSendError}
            />
          )}
          <div className={footer.spacer} />
          <BriefingControls />
          <UsageMeter
            key={task.id}
            task={task}
            client={client}
            allowAccountReset={allowAccountReset}
            live={usageLive}
            target={client?.connected && compact?.client === client && compact.task.id === task.id ? compact : null}
            toggleCommand={toggleUsage}
            blocked={overlayBlocked || !!goalEditor || !!disclosure}
            restoreFocus={() => input.current?.focus()}
            onError={setSendError}
          />
        </div>
      )}
    </div>
  )
}

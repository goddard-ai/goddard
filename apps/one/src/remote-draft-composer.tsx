import { remoteDraftOwner } from './remote-draft-owner'
import { recordPrompt } from './next-action'
import { submittedPrompt } from './suggested-prompts'
import { DesktopLanguage } from './desktop-language'
import { DesktopFavorites } from './model-favorites'
import { resolveDraftEnvironment } from './execution-environment'
import { accessPreferences } from './access-mode'
import { cleanupDraftCheckout } from './draft-worktree-cleanup'
import { remoteSavedTerminalUses, remoteTerminalUses } from './remote-terminals'
import { workspaceBaseMemory } from './workspace-base-memory'
import { remoteGitTarget } from './remote-git'
import { useRemoteTreeScope } from './workspace-tree-persistence'
import { useRemoteGitOwner } from './remote-git-owner'
import { chooseDraftWorkspace, workspacePreference, type WorkspacePreferences } from './workspace-picker'
import type { PendingSubmission } from './remote-submission'
import { useContext, useEffect, useRef, useState } from 'react'
import { useRemoteSubmission } from './remote-submission-recovery'
import {
  browserComposerPreferenceStorage,
  readComposerPreferences,
  sameSessionRuntimeOptions,
  type AgentSession,
  type WakuClient,
} from '@waku/client'
import { NewTaskGreeting } from './new-task-greeting'
import { Composer } from './composer'
import { ModelOptions } from './model-options'
import { NewTaskOptions } from './new-task-options'
import { pickMacAttachments } from './attachment-picker.macos'
import { renameDraft } from './rename-submission'
import { newTask } from './new-task'
import { startRemoteTask } from './remote-new-task'
import { remoteComposerActions, remoteDraftStore } from './remote-composer'
import { composerDraftTarget } from './composer-drafts'
import { remoteDraftsForHost, remoteDraftState, saveRemoteDraftState } from './remote-draft-state'
import type { DraftWorktree } from './remote-task-selection'
import { canMoveTaskToWorktree, copyCheckoutForWorktree } from './move-task-worktree'
import { captureRemoteDraftFinder, type RemoteDraftFinder } from './remote-file-finder'
import type { RemoteWorkspace } from './remote-workspace-mount'
import type { DraftDirectory } from './saved-drafts'
import styles from './desktop-home.style'
import type { OpenPastedTextPanel } from './pasted-text-attachment'

export function RemoteDraftComposer({
  workspacePreferences,
  workspace,
  hostId,
  identity,
  projectId,
  path,
  projectless,
  restoreFocus,
  initialWorktree,
  incognitoId,
  directory,
  client,
  focus,
  onLand,
  onFinderDraft,
  promptHandle,
  dictation,
  composerKeys,
  onSubmittedPrompt,
  openPastedTextPanel,
}: {
  workspacePreferences: WorkspacePreferences
  workspace: RemoteWorkspace
  hostId: string
  identity: object
  projectId: string
  path: string
  projectless: boolean
  restoreFocus: () => void
  initialWorktree?: DraftWorktree
  incognitoId?: string
  directory: DraftDirectory
  client: WakuClient | null
  promptHandle?: React.ComponentProps<typeof Composer>['promptHandle']
  dictation?: React.ComponentProps<typeof Composer>['dictation']
  composerKeys?: React.ComponentProps<typeof Composer>['composerKeys']
  onSubmittedPrompt?: React.ComponentProps<typeof Composer>['onSubmittedPrompt']
  focus?: number
  onLand: (task: AgentSession, client: WakuClient) => void
  onFinderDraft: (draft: RemoteDraftFinder | null) => void
  openPastedTextPanel?: OpenPastedTextPanel
}) {
  const { selection } = workspace.catalogs
  const owner = JSON.stringify(['remote', hostId])
  const store = remoteDraftStore(identity)
  const draftKey = incognitoId ?? (initialWorktree?.kind === 'worktree' ? JSON.stringify([projectId, initialWorktree.path]) : projectId)
  function freshWorkspace() {
    const transport = workspace.remotes.knownTerminalScope(hostId, identity)
    const scope = transport ? JSON.stringify(['remote', transport]) : null
    return workspaceBaseMemory(scope, { project_id: projectId, incognito: !!incognitoId })
      .initial(workspacePreferences, !projectless)
  }
  const locale = useContext(DesktopLanguage)
  const { routing = 'disabled', defaults, record: recordRecent } = useContext(DesktopFavorites)
  const [draft, setDraftValue] = useState(() => {
    const saved = remoteDraftState(identity, draftKey, () => {
      const prefs = readComposerPreferences(browserComposerPreferenceStorage(), owner)
      const transport = workspace.remotes.knownTerminalScope(hostId, identity)
      return {
        ...newTask(projectId, prefs.lastProvider),
        auto_route: defaults?.pending(routing) ?? false,
        runtime_mode: accessPreferences(transport ? JSON.stringify(['remote', transport]) : null).initial(projectId),
        workspace: freshWorkspace(),
        ...(incognitoId ? { id: incognitoId, incognito: true } : {}),
        model: prefs.lastModel,
        reasoning_effort: prefs.lastReasoningEffort,
        service_tier: prefs.lastServiceTier,
        context_window: prefs.lastContextWindow,
      } as AgentSession
    })
    return initialWorktree ? { ...saved, workspace: initialWorktree } : saved
  })
  const checkout = remoteGitTarget(hostId, draft, [{ id: projectId, path }])
  const remoteScope = useRemoteTreeScope(workspace.remotes, hostId, identity)
  const gitOwner = useRemoteGitOwner(checkout ? JSON.stringify([checkout.daemon, checkout.cwd]) : null, remoteScope)
  const latestDraft = useRef(draft)
  latestDraft.current = draft
  function setDraft(change: AgentSession | ((previous: AgentSession) => AgentSession)) {
    const next = typeof change === 'function' ? change(latestDraft.current) : change
    latestDraft.current = next
    const key = JSON.stringify([next.id, next.project_id, next.workspace, !!next.incognito])
    if (scopeRevision.current.key !== key)
      scopeRevision.current = { key, value: scopeRevision.current.value + 1 }
    saveRemoteDraftState(identity, draftKey, next)
    setDraftValue(next)
  }
  useEffect(() => {
    if (routing === 'disabled' && latestDraft.current.auto_route)
      setDraft({ ...latestDraft.current, auto_route: false })
  }, [routing])
  const scopeKey = JSON.stringify([draft.id, draft.project_id, draft.workspace, !!draft.incognito])
  const scopeRevision = useRef({ key: scopeKey, value: 0 })
  if (scopeRevision.current.key !== scopeKey)
    scopeRevision.current = { key: scopeKey, value: scopeRevision.current.value + 1 }
  const [moving, setMoving] = useState(false)
  const operation = useRef<'move' | 'submit' | null>(null)
  const submissionBusy = useRef(false)
  useEffect(() => {
    if (!client) return
    const finder = captureRemoteDraftFinder(
      workspace,
      hostId,
      identity,
      projectId,
      path,
      client,
      draft,
      () => latestDraft.current,
      () => scopeRevision.current.value,
    )
    if (finder && canMoveTaskToWorktree(draft)) finder.moveToWorktree = async () => {
      if (!finder.current() || operation.current || submissionBusy.current)
        throw new Error('The remote draft or its workspace changed.')
      operation.current = 'move'
      setMoving(true)
      try {
        const checkout = await copyCheckoutForWorktree(client, path)
        if (!finder.current())
          throw new Error(`The worktree copy is at ${checkout.path}. The remote draft changed during the move.`)
        setDraft((previous) => ({
          ...previous,
          workspace: { kind: 'worktree', path: checkout.path, name: checkout.name },
        }))
      } finally {
        operation.current = null
        setMoving(false)
      }
    }
    onFinderDraft(finder)
    return () => onFinderDraft(null)
  }, [
    workspace,
    hostId,
    identity,
    projectId,
    path,
    client,
    draft.id,
    draft.workspace,
    draft.incognito,
    onFinderDraft,
  ])
  const visit = selection.captureDraft()
  const revision = scopeRevision.current.value
  const currentOwner = () =>
    visit() &&
    workspace.remotes.identityFor(hostId) === identity &&
    workspace.remotes.clientFor(hostId) === client
  const current = () => currentOwner() && scopeRevision.current.value === revision
  async function reveal(sessionId: string) {
    if (!currentOwner()) return
    await workspace.remotes.connect(hostId)
    if (currentOwner() && !(await selection.select({ hostId, identity, projectId, sessionId })))
      throw new Error('Refresh the remote project to open the task.')
  }
  const { controls, busy, pending, setPending, journal, reload, setNotice } = useRemoteSubmission({
    store,
    owner: remoteDraftOwner(identity),
    projectId,
    path,
    taskId: draft.id,
    privateTask: !!draft.incognito,
    client,
    current,
    resolved: async (id) => {
      if (!id && draft.incognito) return
      setDraft((previous) => ({
        ...previous, id: crypto.randomUUID(), workspace: id ? freshWorkspace() : previous.workspace,
      }))
      if (id) await reveal(id)
    },
  })
  submissionBusy.current = busy
  return (
    <>
      <header className="task-header">{draft.title}</header>
      <div className={styles.taskBody}>
        <NewTaskGreeting
          client={client}
          task={draft}
          store={store}
          label={directory.name}
          projectless={projectless}
          blocked={!client?.connected || busy || moving || !!pending}
          current={() => current() && !operation.current && !submissionBusy.current}
          restoreFocus={restoreFocus}
          onError={message => { if (message) setNotice(message) }}
        />
        {controls}
        <NewTaskOptions
          draftTask={draft}
          disabled={busy || moving || !client}
          setDraftTask={(change) =>
            setDraft((previous) =>
              typeof change === 'function' ? (change(previous) ?? previous) : change,
            )
          }
        />
        <ModelOptions
            accessScope={remoteScope}
            client={client}
            task={draft}
            disabled={busy || moving || !!pending}
            onChange={async (patch) => {
              if (!current() || operation.current || submissionBusy.current || latestDraft.current.id !== draft.id)
                throw new Error('The draft has changed.')
              const next = { ...latestDraft.current, ...patch }
              setDraft(next)
              if (patch.auto_route !== undefined || patch.model !== undefined)
                defaults?.remember(browserComposerPreferenceStorage(), owner, next)
            }}
        >
        <Composer
          promptHandle={promptHandle}
          dictation={dictation}
          dictationRemote={{ identity, current }}
          composerKeys={composerKeys}
          onSubmittedPrompt={onSubmittedPrompt}
          task={draft}
          usageLive={null}
          workspaceTarget={client && !projectless ? {
            path, preferences: workspacePreferences, draft: true, disabled: busy || moving || !!pending,
            choose: async (choice, preferences) => {
              if (!current() || operation.current || submissionBusy.current) return
              operation.current = 'move'
              setMoving(true)
              try {
                const branch = choice.kind === 'branch' && choice.mode !== 'plan'
                if (branch && (!checkout || gitOwner.state !== 'ready'))
                  throw new Error('Check the remote checkout in the Git panel before switching branches.')
                const bases = workspaceBaseMemory(remoteScope ?? null, draft)
                const next = await chooseDraftWorkspace(
                  client,
                  draft,
                  path,
                  choice.kind === 'planned' ? { ...choice, base: bases.read() } : choice,
                  preferences,
                  () => current() && (!branch || gitOwner.current()),
                  checkout?.daemon ?? JSON.stringify(['remote', hostId, projectId]),
                  remoteScope ?? undefined,
                )
                if (!current()) {
                  const location =
                    next.kind === 'worktree' ? ' The checkout is at ' + next.path + '.' : ''
                  throw new Error(
                    'The remote draft changed during the workspace switch.' + location,
                  )
                }
                bases.remember(workspacePreference(choice, next))
                setDraft((previous) => ({ ...previous, workspace: next }))
                if (
                  draft.workspace?.kind === 'worktree' &&
                  checkout &&
                  remoteScope &&
                  (next.kind !== 'worktree' || next.path !== draft.workspace.path)
                ) {
                  void workspace.remotes
                    .terminalScopeFor(hostId, identity)
                    .then((transport) => {
                      if (!transport || JSON.stringify(['remote', transport]) !== remoteScope)
                        return
                      return cleanupDraftCheckout(client, draft, {
                        projectPath: path,
                        git: {
                          daemon: checkout.daemon,
                          storage: localStorage,
                          rewindScope: remoteScope,
                          remoteScope,
                        },
                        current: () => currentOwner() && gitOwner.current(),
                        drafts: () => remoteDraftsForHost(identity),
                        held: (ids, cwd) =>
                          remoteTerminalUses(identity, ids, cwd) ||
                          remoteSavedTerminalUses(localStorage, transport, ids, cwd),
                      })
                    })
                    .catch(() => {})
                }
              } finally {
                operation.current = null
                setMoving(false)
              }
            },
          } : undefined}
          openPastedText={client && openPastedTextPanel
            ? (attachment, restoreFocus) => openPastedTextPanel(client, attachment, current, restoreFocus)
            : undefined}
          onSetIncognito={(id, previous, next) => {
            if (
              !current() ||
              latestDraft.current.id !== id ||
              !!latestDraft.current.incognito !== previous ||
              busy || operation.current
            )
              return false
            setDraft((value) => ({ ...value, incognito: next }))
            return true
          }}
          sendBlocked={busy || moving}
          store={store}
          draftOwner={remoteDraftOwner(identity)}
          draftDirectory={directory}
          draftProjectId={projectId}
          compact={null}
          fileTarget={client ? {
            client, task: draft, cwd: draft.workspace?.kind === 'worktree' ? draft.workspace.path : path,
            draft: true, current,
          } : null}
          client={client}
          focusRequest={focus ?? 0}
          onLand={onLand}
          onRename={async (title) => {
            if (busy) throw new Error('The task has already started.')
            setDraft(renameDraft(draft, title))
          }}
          {...remoteComposerActions(
            client,
            current,
            async () => {},
            () => {},
            pickMacAttachments,
          )}
          send={async (task, text, attachments, _steer, annotations) => {
            if (!client || !current() || operation.current ||
                !!latestDraft.current.auto_route !== !!task.auto_route ||
                !sameSessionRuntimeOptions(latestDraft.current, task) ||
                JSON.stringify(latestDraft.current.workspace) !== JSON.stringify(task.workspace))
              throw new Error('The remote draft or its workspace changed.')
            if (task.auto_route && routing === 'disabled')
              throw new Error('Automatic routing is disabled. Choose a model before sending.')
            const recovery = journal()
            const version = store.drafts[composerDraftTarget(task, projectId).id]?.version
            if (version === undefined || pending !== null)
              throw new Error('Check the remote draft before sending.')
            let record: PendingSubmission | undefined
            let acknowledged = false
            operation.current = 'submit'
            try {
              const resolved = await resolveDraftEnvironment(client, task, remoteScope)
              const started = await startRemoteTask(
                client,
                () => current() && !!latestDraft.current.auto_route === !!task.auto_route &&
                  sameSessionRuntimeOptions(latestDraft.current, task),
                resolved,
                path,
                text,
                attachments,
                annotations,
                (ids) => {
                  record = recovery.begin(ids, version)
                  setPending(record)
                },
                (checkout) => recovery.recordWorktree(record!, checkout),
                workspacePreferences,
                task.auto_route ? readComposerPreferences(browserComposerPreferenceStorage(), owner) : undefined,
              )
              acknowledged = true
              if (!started.incognito) {
                recordPrompt(client, started.id, submittedPrompt(locale, text))
                defaults?.remember(browserComposerPreferenceStorage(), owner, started)
                if (started.route_decision) recordRecent?.(client, started)
              }
              await recovery.finish(record!, 'confirmed', version)
              setPending(null)
              setDraft((previous) => ({
                ...previous, id: crypto.randomUUID(), workspace: freshWorkspace(),
                auto_route: defaults?.pending(routing) ?? false,
                provider: started.provider, model: started.model, agent_preset: started.agent_preset,
                reasoning_effort: started.reasoning_effort, service_tier: started.service_tier,
                context_window: started.context_window,
              }))
            } catch (error) {
              if (record) {
                setNotice(
                  acknowledged
                    ? 'Message sent. Check the task before clearing the recovery copy.'
                    : 'Check the remote task before sending again.',
                )
                if (current()) void workspace.remotes.connect(hostId).catch(() => {})
              }
              throw error
            } finally {
              operation.current = null
              if (record) recovery.release(record)
              reload()
            }
            void reveal(task.id).catch(() => setNotice('Message sent. Reconnect to open the task.'))
          }}
        />
        </ModelOptions>
      </div>
    </>
  )
}

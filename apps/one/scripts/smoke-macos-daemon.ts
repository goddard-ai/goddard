import { bindTerminalGit, createTerminalGitDraft } from '../src/terminal-git'
import { gitTabMessage } from '../src/panel-tabs'
import { applyGitCleanup, gitCleanup, pruneGitWorktrees } from '../src/git-settings-cleanup'
import { createGitCheckout, startGitDraft, type GitDraft } from '../src/git-settings-actions'
import { repositoryRemotes } from '../src/git-settings-remotes'
import { readGitSettings, visibleGitRows } from '../src/git-settings'
import { applyTerminalShellEvent, initialTerminalShell } from '../src/terminal-shell-state'
import { checkInterruptedTerminalReplay } from './smoke-terminal-replay'
import { checkedSearchWorkspace, worktreeChoices } from '../src/worktree-search'
import { cleanupDraftCheckout } from '../src/draft-worktree-cleanup'
import { createDraftWorktree } from '../src/draft-workspace'
import { readWorkspaceOverrides, saveWorkspaceEdit, syncBranchNames } from '../src/workspace-settings'
import { chooseDraftWorkspace, workspaceDefaults, listExistingWorktrees } from '../src/workspace-picker'
import { parseSessionMessageSearch } from '@waku/client/session-search'
import { projectDisplayNames } from '../src/project-display-names'
import { paletteProjectIds, paletteSearchJobs, searchPaletteMessages } from '../src/palette-message-search'
import { relocateProject } from '../src/project-location'
import { readDraftSync, draftSyncScript } from '../src/draft-sync'
import { refreshUpstream } from '../src/upstream-refresh'
import { watchLandedStatus } from '../src/landed-status'
import { createTerminalCommand, recoverTerminalCommand, type TerminalCommandReviews } from '../src/terminal-command'
import { checkAttention } from './smoke-attention'
import { checkMovedPrompts, checkProjectSwitchRestart } from './smoke-move'
import { checkFirstPrompt, checkRemoteFirstPrompt, checkRewindPrompt, checkStoppedQueue, checkWorkspaceRecovery } from './smoke-first-prompt'
import { checkResponseFork } from './smoke-response-fork'
import { checkIntegrations } from './smoke-integrations'
import { checkComputerSettings, checkComputerUse } from './smoke-computer-use'
import { discoverTaskCommands } from '../src/command-submission'
import { Database } from 'bun:sqlite'
import { isDeepStrictEqual } from 'node:util'
import { rejects } from 'node:assert/strict'
import { existsSync } from 'node:fs'
import { mkdir, mkdtemp, readFile, realpath, rename, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { daemonUrl, landingStore, loadComposerDrafts, observedLanding, WakuClient, type AgentSession, type McpServerSetting, type Project, type QueuedMessage } from '@waku/client'
import { importPastedFiles, importPastedText, readPastedText } from '../src/attachments'
import { codeBlockCommand } from '../src/code-block-command'
import { readTerminalLayout, writeTerminalLayout } from '../src/terminal-layout'
import { remoteDock } from '../src/remote-terminals'
import { changeCustomCommand, launchSavedCommand, loadCustomCommands } from '../src/custom-commands'
import { classifyComposerPaste } from '../src/composer-paste'
import { removeCatalogProject } from '../src/project-removal'
import { createProjectBrowser } from '../src/project-browser'
import { addProject, pickProjectFolder } from '../src/projects'
import { composerDraftTarget, loadTaskDrafts, saveTaskDraft } from '../src/composer-drafts'
import { importComposerAttachments } from '../src/composer-attachment-import'
import { closeRequests } from '../src/app-close'
import { createComposerDraftStore } from '../src/composer-draft-store'
import { createDesktopWorkspaceCatalogs } from '../src/desktop-workspace-catalogs'
import { createFollowUpStore } from '../src/follow-up-store'
import { commitBranchWarning, confirmedPanelDraft } from '../src/git-commit-journal'
import { readHistorySearch } from '../src/git-history-search'
import { finishHistoryPage, nextHistoryPage, readHistoryPage, refreshHistory, type HistoryPages } from '../src/git-history-pages'
import { createGitPanelReader } from '../src/git-panel-read'
import { gitPanelPrimary } from '../src/git-panel-primary'
import { captureTaskCheckout } from '../src/palette-git'
import { inspectGitRoot } from '../src/git-file-content'
import { loadCommitRecovery, loadCommitReview, resumeCommitReview, resumePanelCommitReview, runCommitAction, type CommitContext } from '../src/git-dialog-actions'
import { beginGitOperation, requireClearGitJournal } from '../src/git-operation'
import { discardGitFile, prepareDiscard } from '../src/git-discard'
import { loadReviewPatch, registerCommitReviews, verifyReviewedPatch } from '../src/git-reviewed-patch'
import { includeStoppedTargets, pickerConflict, preparePickerResolution, reviewBaseSync, syncCheckout } from '../src/palette-sync'
import {
  checkLandingQueue, landingResolutionPrompt, mergeLandingInstead, pendingLandingConflict, verifyLandingCheckout,
} from '../src/git-landing-recovery'
import { pushReviewedBranch } from '../src/git-push'
import { retryBasePush } from '../src/base-push-recovery'
import { BasePushFailure, pushLandedBase } from '../src/landed-push-action'
import { resolveSyncInChat, runGitSync, saveResolutionDraft, syncDetails } from '../src/git-sync'
import { resolvePaletteArchive, unarchiveResults } from '../src/palette-unarchive'
import { archivedCatalog, searchArchive } from '../src/archived-settings'
import { createArchiveBatch, remainingArchiveReceipts } from '../src/archive-batch'
import { createDesktopNavigationHistory, localInspectionFor, matchesInspection } from '../src/desktop-navigation-history'
import { remoteTaskVisit } from '../src/remote-palette'
import { managedChats } from '../src/managed-chats'
import { remoteManagedInspection } from '../src/remote-managed-chats'
import { sidebarDormancyTargets } from '../src/sidebar-selection'
import { sidebarTaskDormant } from '../src/sidebar-tasks'
import { restoreDormantWorkspace } from '../src/restore-dormant-workspace'
import { archivableTask, archiveTask, removeArchivedTask, sweepTask, undoTaskArchive, type ArchiveContext } from '../src/task-archive'
import { cleanupArchivedWorkspace } from '../src/archive-cleanup'
import { landingFollowUp, matchesFollowUp, acceptArchive } from '../src/landing-follow-up'
import { pushWorkspaceBranch } from '../src/workspace-push'
import { gitLandingQueue } from '../src/git-landing-queue-state'
import { subscribeWorkspaceInvalidation } from '../src/workspace-invalidation'
import { automationDraft, validateAutomation } from '../src/automation-editor'
import { changeAutomation, saveAutomation, scheduleRows, watchAutomations, type AutomationHost } from '../src/automations'
import { landTask, landingProgress, resumeLandingProgress } from '../src/landing-command'
import { createManagedDaemon } from '../src/managed-daemon'
import { managedDaemonEnvironment } from '../src/managed-daemon-environment'
import { activateLocalDraft, newTask, prepareNewTask } from '../src/new-task'
import { discoverTaskDirectories } from '../src/projects'
import { discoverProjectScripts, projectScriptCommand, projectScriptLocations } from '../src/project-scripts'
import { githubFileUrl } from '../src/git-file-link'
import { readFileImage } from '../src/file-image'
import { workspaceEditorTarget } from '../src/workspace-tree-data'
import { createFileEditors } from '../src/git-file-editors'
import { moveTaskToWorktree } from '../src/move-task-worktree'
import { remoteReconnectProbe } from './smoke-remote-reconnect'
import { createRemoteDaemons, openDirectRemote } from '../src/remote-daemons'
import { remoteCheckoutCurrent, remoteGitTarget } from '../src/remote-git'
import { inspectMessageRewind } from '../src/rewind-preflight'
import { loadComposerTarget, sendPrompt } from '../src/send-prompt'
import { checkReclaimSpace } from './smoke-reclaim-space'
import { daemonSwitch } from '../src/daemon-settings'
import { checkDisabledDraft, setFixtureDrafts } from './smoke-drafts'
import { checkSshRemote } from './smoke-macos-ssh'
import { TerminalBridge } from '../src/terminal-bridge'
import { missingShellHandler } from '../src/terminal-relaunch'
import { TerminalSession } from '../src/terminal-session'
import { findRetainedTranscript } from '../src/transcript-find-pages'
import { createTranscriptStore } from '../src/transcript-store'
import { readTaskChangeCounts, watchTaskChangeCounts } from '../src/task-change-counts'
import { commitEditorPath } from '../src/git-editor'
import { readCommitTip } from '../src/git-commit-journal'
import { reviewPath, readCommitReview, readLatestReviewTurn, readSelectedFileReview, readWorkspaceReview, reviewTarget } from '../src/workspace-review-data'
import { appendDeepLinkPrompt } from '../src/desktop-deep-link'
import { switchTaskProject } from '../src/project-switch'
import { createProjectlessProject, isProjectlessPath } from '../src/projectless'
import { readTranscriptCommit, transcriptCommitCheckout } from '../src/transcript-commit-reference'

if (process.platform !== 'darwin') throw new Error('The bundle smoke test requires macOS.')
const data = await mkdtemp(join(tmpdir(), 'goddard-one-smoke-'))
const automationsOnly = process.argv[2] === '--automations-only'
const archiveOnly = process.argv[2] === '--archive-only'
const integrationsOnly = process.argv[2] === '--integrations-only'
const sshOnly = process.argv[2] === '--ssh-only'
const rewindOnly = process.argv[2] === '--rewind-only'
const gitOnly = process.argv[2] === '--git-only'
const recoveryOnly = process.argv[2] === '--recovery-only'
const promptOnly = recoveryOnly || process.argv[2] === '--prompt-only'
const attentionOnly = process.argv[2] === '--attention-only'
const terminalOnly = process.argv[2] === '--terminal-only'
const projectlessOnly = process.argv[2] === '--projectless-only'
const projectsOnly = process.argv[2] === '--projects-only'
const remoteOnly = process.argv[2] === '--remote-only'
const moveOnly = process.argv[2] === '--move-only'
const focused = rewindOnly || moveOnly || remoteOnly || projectsOnly || projectlessOnly || sshOnly || automationsOnly || archiveOnly || integrationsOnly || gitOnly || promptOnly || attentionOnly || terminalOnly
const bundle = process.argv[focused ? 3 : 2] ?? fileURLToPath(
  new URL('../.one/native/macos/Goddard.app', import.meta.url),
)
const executable = join(bundle, 'Contents/MacOS/One')
const token = crypto.randomUUID()
const fixtureEnvironment = {
  PATH: '/usr/bin:/bin', HOME: data, SHELL: '/bin/sh', GIT_CONFIG_NOSYSTEM: '1',
}
const clients = new Set<WakuClient>()
const children = new Set<ReturnType<typeof spawnDaemon>>()

function spawnDaemon(directory: string, appExecutable: string) {
  return Bun.spawn([
    join(dirname(appExecutable), 'goddard-daemon'),
    '--bind', '127.0.0.1:0',
    '--parent-pid', String(process.pid),
  ], {
    env: managedDaemonEnvironment({
      ...fixtureEnvironment,
      HOME: join(data, 'inherited-home'),
      GODDARD_DEV_DATA_DIR: directory,
    }, token, appExecutable, directory),
    stdin: 'ignore',
    stdout: 'pipe',
    stderr: 'ignore',
  })
}

const makeDaemon = (
  directory = data,
  appExecutable = executable,
  spawned?: (child: ReturnType<typeof spawnDaemon>) => void,
) => createManagedDaemon({
  async loadSettings() {
    return { token, allowedOrigins: [] }
  },
  async spawn({ onStdout, onExit }) {
    const process = spawnDaemon(directory, appExecutable)
    children.add(process)
    spawned?.(process)
    void process.exited.then(() => {
      children.delete(process)
      onExit()
    })
    void (async () => {
      const decoder = new TextDecoder()
      for await (const chunk of process.stdout) onStdout(decoder.decode(chunk, { stream: true }))
    })().catch(() => {})
    return {
      pid: process.pid,
      isAlive: () => process.exitCode === null && process.signalCode === null,
      async terminate() {
        process.kill()
        const deadline = Date.now() + 1000
        while (process.exitCode === null && process.signalCode === null && Date.now() < deadline)
          await Bun.sleep(25)
        if (process.exitCode === null && process.signalCode === null)
          throw new Error('The bundled daemon did not stop.')
      },
    }
  },
}, 15_000)

async function connect(daemon: ReturnType<typeof makeDaemon>, desktop = false) {
  const endpoint = await daemon.start()
  const client = new WakuClient({
    address: endpoint.address, token,
    ...(desktop ? { bufferUnsubscribedRuntimeEvents: false, retainUnfilteredAttention: true } : {}),
  })
  clients.add(client)
  await client.connect()
  return client
}

function git(cwd: string, ...args: string[]) {
  const result = Bun.spawnSync(['git', ...args], { cwd, env: fixtureEnvironment })
  if (result.exitCode !== 0) throw new Error(`Git fixture failed: ${args[0]}`)
  return result.stdout.toString()
}

async function initRepository(repository: string) {
  await mkdir(repository)
  git(repository, 'init', '-b', 'main')
  git(repository, 'config', 'user.name', 'Goddard Smoke Test')
  git(repository, 'config', 'user.email', 'smoke@example.invalid')
}

async function createRepository(repository: string) {
  await initRepository(repository)
  await writeFile(join(repository, 'staged.txt'), 'original\n')
  await writeFile(join(repository, 'unstaged.txt'), 'original\n')
  git(repository, 'add', '--', 'staged.txt', 'unstaged.txt')
  git(repository, 'commit', '-m', 'Initial fixture')
}

function fixtureStorage(): Storage {
  const entries = new Map<string, string>()
  return {
    getItem: (key: string) => entries.get(key) ?? null,
    setItem: (key: string, value: string) => entries.set(key, value),
    removeItem: (key: string) => entries.delete(key),
    clear: () => entries.clear(),
    key: (index: number) => [...entries.keys()][index] ?? null,
    get length() { return entries.size },
  }
}

async function checkWorktreePreferences(client: WakuClient) {
  const repo = join(data, 'worktree-settings')
  const upstream = join(data, 'worktree-settings.git')
  await createRepository(repo)
  const original = git(repo, 'rev-parse', 'HEAD')
  git(repo, 'init', '--bare', '-b', 'main', upstream)
  git(repo, 'remote', 'add', 'origin', upstream)
  git(repo, 'branch', 'release')
  git(repo, 'branch', 'unlisted')
  git(repo, 'push', '-u', 'origin', 'main', 'release', 'unlisted')
  git(repo, 'remote', 'set-head', 'origin', 'main')
  git(repo, 'switch', '-c', 'advance')
  git(repo, 'commit', '--allow-empty', '-m', 'Advance only the upstream branches')
  const advanced = git(repo, 'rev-parse', 'HEAD')
  git(repo, 'push', 'origin', 'HEAD:main', 'HEAD:release', 'HEAD:unlisted')

  // Finish writing the tracking refs before the daemon can refresh them.
  const project = await addProject(client, repo)
  const storage = fixtureStorage()
  saveWorkspaceEdit('fixture', { syncDefault: true }, storage)
  saveWorkspaceEdit('fixture', { syncBranches: syncBranchNames('release, release') }, storage)
  const prefs = { ...workspaceDefaults, ...readWorkspaceOverrides('fixture', storage) }
  for (const baseBranch of ['main', 'release', 'unlisted']) {
    const draft = newTask(project.id)
    draft.workspace = { kind: 'newWorktree', baseBranch }
    const { workspace } = await createDraftWorktree(client, draft, project.path, undefined, prefs)
    const expected = baseBranch === 'unlisted' ? original : advanced
    if (
      workspace?.kind !== 'worktree' ||
      !workspace.path.startsWith((await realpath(data)) + '/') ||
      git(workspace.path, 'rev-parse', 'HEAD') !== expected ||
      git(repo, 'rev-parse', baseBranch) !== expected ||
      git(repo, 'branch', '--show-current').trim() !== 'advance'
    ) throw new Error('Unexpected worktree sync result for ' + baseBranch)
  }
  const scope = {
    client, cwd: project.path, projectId: project.id, id: project.id, name: project.name,
    daemon: 'local', current: () => client.connected,
  }
  const branches = await readGitSettings(client, project.path, 'branches')
  const remote = branches?.find(row => row.key === 'remotes/origin/release')
  if (!remote || remote.kind !== 'branch') throw new Error('Missing tracking branch in Git settings.')
  const before = git(repo, 'worktree', 'list', '--porcelain')
  const drafts: GitDraft[] = []
  await startGitDraft(scope, remote, draft => drafts.push(draft))
  if (!drafts[0] || !('fixBranch' in drafts[0]) || drafts[0].fixBranch !== 'origin/release' ||
      git(repo, 'worktree', 'list', '--porcelain') !== before)
    throw new Error('Starting a branch draft materialized a checkout too early.')
  const created = await createGitCheckout(scope, remote, prefs)
  const trees = await readGitSettings(client, project.path, 'worktrees')
  // Git canonicalizes symlinks and removes trailing slashes when listing checkouts.
  const canonical = await realpath(created.path)
  if (!canonical.startsWith((await realpath(data)) + '/')) throw new Error('Unexpected checkout location.')
  const paths = await Promise.all((trees ?? []).map(row => realpath(row.key)))
  const linked = trees?.[paths.indexOf(canonical)]
  if (linked?.kind !== 'worktree') throw new Error('New checkout missing from the worktree list.')
  if (linked.entry.branch) throw new Error('The new checkout was not detached.')
  if (git(created.path, 'rev-parse', 'HEAD') !== advanced)
    throw new Error('The new checkout did not use the selected tracking branch.')
  await startGitDraft(scope, linked, draft => drafts.push(draft))
  const draft = drafts[1]
  if (!draft || !('worktree' in draft) || draft.worktree.kind !== 'worktree' ||
      !draft.worktree.borrowed || await realpath(draft.worktree.path) !== canonical)
    throw new Error('Git settings lost the existing checkout or claimed ownership.')
  console.log('Git settings deferred a branch draft, created a detached checkout and borrowed it for a task.')
  const removal = gitCleanup([linked])
  if (!removal) throw new Error('Missing linked checkout cleanup.')
  const dirty = join(canonical, 'untracked.txt')
  await writeFile(dirty, 'keep me')
  const failures = await applyGitCleanup(scope, removal)
  if (failures.length !== 1 || await readFile(dirty, 'utf8') !== 'keep me')
    throw new Error('Dirty worktree removal was not refused.')
  await rm(dirty)
  if ((await applyGitCleanup(scope, removal)).length || existsSync(canonical))
    throw new Error('A clean detached fixture checkout was not removed.')

  git(repo, 'branch', 'merged-fixture')
  git(repo, 'switch', '-c', 'unmerged-fixture')
  git(repo, 'commit', '--allow-empty', '-m', 'Unmerged fixture')
  git(repo, 'switch', 'advance')
  const localRefs = await readGitSettings(client, repo, 'branches')
  const batch = gitCleanup((localRefs ?? [])
    .filter(row => row.kind === 'branch')
    .filter(row => ['merged-fixture', 'unmerged-fixture', 'advance'].includes(row.entry.name)))
  if (!batch || batch.entries.length !== 3) throw new Error('Missing branch cleanup targets.')
  const refused = await applyGitCleanup(scope, batch)
  const remaining = git(repo, 'branch', '--format=%(refname:short)').trim().split('\n')
  if (refused.length !== 2 || remaining.includes('merged-fixture') ||
      !remaining.includes('unmerged-fixture') || !remaining.includes('advance'))
    throw new Error('Branch cleanup bypassed a Git refusal or skipped a merged branch.')

  const stale = join(data, 'stale-settings-tree')
  git(repo, 'worktree', 'add', '--detach', stale, 'HEAD')
  await rm(stale, { recursive: true })
  git(repo, 'config', 'gc.worktreePruneExpire', 'now')
  await pruneGitWorktrees(scope)
  if (git(repo, 'worktree', 'list', '--porcelain').includes('stale-settings-tree'))
    throw new Error('Pruning left the stale fixture registered.')
  console.log('Git settings removed clean work, preserved dirty, checked-out and unmerged work, and pruned stale metadata.')
  console.log('Bundled daemon updated the default and listed bases and left the unlisted branch unchanged.')
}

async function checkDraftCheckoutCleanup(client: WakuClient) {
  const repo = join(data, 'draft-cleanup')
  await createRepository(repo)
  const project = await addProject(client, repo)
  const guard = {
    projectPath: project.path,
    current: () => client.connected,
    held: () => false,
    drafts: () => [],
    git: { daemon: 'local', storage: fixtureStorage(), rewindScope: 'local' },
  }
  for (const name of ['clean', 'dirty', 'committed']) {
    const draft = newTask(project.id)
    const workspace = await chooseDraftWorkspace(
      client,
      draft,
      project.path,
      { kind: 'create', name, base: 'main' },
      workspaceDefaults,
      guard.current,
    )
    if (workspace.kind !== 'worktree' || !workspace.path.startsWith((await realpath(data)) + '/'))
      throw new Error('Unexpected draft workspace location.')
    const path = join(workspace.path, 'untracked.txt')
    if (name === 'dirty') await writeFile(path, 'keep this change')
    if (name === 'committed') {
      git(workspace.path, 'commit', '--allow-empty', '-m', 'Keep detached work')
    }
    const removed = await cleanupDraftCheckout(client, { ...draft, workspace }, guard)
    if (
      removed !== (name === 'clean') ||
      existsSync(workspace.path) === removed ||
      (name === 'dirty' && !existsSync(path))
    )
      throw new Error('Draft checkout cleanup failed for ' + name)
  }
  console.log(
    'Bundled daemon removed a clean draft checkout and kept untracked files and detached commits.',
  )
}

async function checkProjectRelocation(client: WakuClient) {
  const before = join(data, 'location-before')
  const after = join(data, 'location-after')
  await mkdir(before)
  const repo = join(before, 'repo')
  await createRepository(repo)
  const project = await addProject(client, repo)
  const relative = 'worktrees/repo/task/repo'
  const checkout = join(before, relative)
  git(repo, 'worktree', 'add', '-b', 'relocated', checkout)
  const { task } = prepareNewTask(newTask(project.id), 'Keep this transcript')
  task.status = 'idle'
  task.turns = task.turns.map(turn => ({ ...turn, status: 'completed' }))
  task.workspace = { kind: 'worktree', name: 'task', branch: 'relocated', path: checkout, baseBranch: 'main' }
  await client.request({
    type: 'saveTaskState', projects: [], sessions: [task], sessionTails: [], liveSessionIds: [task.id],
  })
  await writeFile(join(checkout, 'unstaged.txt'), 'keep these edits')
  await rename(before, after)
  const moved = join(after, 'repo')
  const files = { directory: existsSync, bookmark: () => undefined, resolve: () => undefined }
  const interrupted = {
    connected: true,
    async request(command: Parameters<WakuClient['request']>[0]) {
      const reply = await client.request(command)
      if (command.type === 'workspace' && command.operation.type === 'repairWorktrees')
        throw new Error('Lost Git repair reply')
      return reply
    },
  } as unknown as WakuClient
  await rejects(
    () => relocateProject(interrupted, project, moved, files, () => client.connected),
    /Lost Git repair reply/,
  )
  const pending = await client.request({ type: 'loadTaskState' })
  if (pending.type !== 'taskState' || !pending.projects.some(row => row.id === project.id && row.path === repo))
    throw new Error('Unconfirmed worktree repair lost the original project location.')
  await relocateProject(client, project, moved, files, () => client.connected)
  const renamed = join(after, 'renamed')
  await rename(moved, renamed)
  await relocateProject(client, { ...project, path: moved }, renamed, files, () => client.connected)
  const saved = await client.request({ type: 'hydrateSession', sessionId: task.id })
  const target = join(after, relative)
  if (saved.type !== 'session' || saved.session?.workspace?.kind !== 'worktree' ||
      saved.session.workspace.path !== target || saved.session.project_id !== project.id ||
      saved.session.messages[0]?.content !== 'Keep this transcript' ||
      git(target, 'branch', '--show-current').trim() !== 'relocated' ||
      await readFile(join(target, 'unstaged.txt'), 'utf8') !== 'keep these edits' ||
      existsSync(before))
    throw new Error('Project relocation lost the task, Git link or working edits.')
  const standalone = join(data, 'standalone')
  const sibling = join(data, 'standalone-sibling')
  const destination = join(data, 'renamed')
  await createRepository(standalone)
  git(standalone, 'worktree', 'add', '-b', 'independent', sibling)
  const extra = await addProject(client, standalone)
  await rename(standalone, destination)
  await relocateProject(client, extra, destination, files, () => client.connected)
  if (git(sibling, 'branch', '--show-current').trim() !== 'independent')
    throw new Error('A sibling worktree without a task lost its Git link.')
  const catalog = await client.request({ type: 'loadTaskState' })
  if (catalog.type !== 'taskState') throw new Error('Missing relocated projects.')
  const name = projectDisplayNames([catalog], 'en')
  const scope = {
    client, daemon: 'local', projectId: project.id, id: project.id,
    name: name(project.id)!, cwd: renamed, current: () => client.connected,
  }
  const entries = await listExistingWorktrees(client, renamed)
  const rows = worktreeChoices({ project: scope, query: 'relocated' }, [scope], entries,
    catalog.sessions, target, null, 'en', Date.now())
  const choice = rows[0]
  if (choice?.kind !== 'checkout' || await realpath(choice.entry.path) !== await realpath(target) ||
      !choice.detail?.includes('Current'))
    throw new Error('Worktree search lost the moved checkout.')
  const tasks = worktreeChoices({ project: scope, entry: choice.entry, query: '' }, [scope], entries,
    catalog.sessions, target, null, 'en', Date.now())
  const draftWorkspace = await checkedSearchWorkspace(scope, choice.entry)
  if (tasks[1]?.id !== task.id || draftWorkspace.kind !== 'worktree' || !draftWorkspace.borrowed ||
      draftWorkspace.path !== choice.entry.path || draftWorkspace.branch !== 'relocated')
    throw new Error('Worktree search failed to route the existing task or new draft.')
  console.log('Bundled daemon located the moved task and verified its linked checkout for a new draft.')
  const query = 'project:location-after/renamed "Keep this transcript"'
  const parsed = parseSessionMessageSearch(query)
  const ids = paletteProjectIds(parsed.projects, catalog.projects, new Map(), name)
  if (ids.size !== 1 || !ids.has(project.id)) throw new Error('Ambiguous renamed project in the palette.')
  const jobs = paletteSearchJobs(client, catalog.sessions.filter(row => ids.has(row.project_id)), new Map(), new Set())
  const matches: string[] = []
  const failed = await searchPaletteMessages(jobs, query, parsed, batch => matches.push(...batch.map(row => row.session_id)))
  if (failed || matches.length !== 1 || matches[0] !== task.id)
    throw new Error('Qualified project search lost the relocated transcript.')
  console.log('Bundled daemon found the relocated transcript by its qualified project name.')
  console.log('Bundled daemon preserved linked worktrees across a lost repair reply, parent move and repository renames.')
}

async function checkPagedHistory(client: WakuClient) {
  const cwd = join(data, 'paged-history')
  await initRepository(cwd)
  const stream = Array.from({ length: 205 }, (_, index) => {
    const message = 'History ' + index
    return [
      'commit refs/heads/main',
      'committer Smoke <smoke@example.invalid> ' + (1700000000 + index) + ' +0000',
      'data ' + message.length,
      message,
      '',
    ].join('\n')
  }).join('\n')
  const imported = Bun.spawnSync(['git', 'fast-import', '--quiet'], {
    cwd, env: fixtureEnvironment, stdin: Buffer.from(stream),
  })
  if (imported.exitCode !== 0) throw new Error('Could not create paged history fixture')
  git(cwd, 'branch', 'fixture-base', 'HEAD~103')

  async function fetchPage(history: HistoryPages, base: string | null = null) {
    if (!history.pending) throw new Error('History stopped before the expected page')
    const commits = await readHistoryPage(client, cwd, base !== null, base, history.pending)
    return finishHistoryPage(history, history.pending, commits)
  }
  function checkWindow(history: HistoryPages, ref: string, count: number) {
    const expected = git(cwd, 'rev-list', '--max-count=' + count, ref).trim()
    if (history.entries.length !== count || history.entries.map((entry) => entry.sha).join('\n') !== expected)
      throw new Error('Unexpected commit order or count in paged Git history')
  }

  const first = await fetchPage(refreshHistory())
  const second = await fetchPage(nextHistoryPage(first))
  checkWindow(second, 'HEAD', 200)
  const selected = second.entries[75]!
  git(cwd, 'commit', '--allow-empty', '-m', 'Refresh history')
  const restored = await readHistorySearch(client, cwd, { type: 'head' }, 'History', 0, () => true, {
    sha: selected.sha, pages: 2,
  })
  if (!restored || restored.failed || restored.index !== 76 || restored.entries[76]?.sha !== selected.sha ||
      restored.pages !== 2 || restored.next !== 100)
    throw new Error('Reopening commit search lost its second-page selection after HEAD moved.')
  console.log('Commit search restored the selected SHA on the second page after HEAD moved.')
  const refreshed = await fetchPage(refreshHistory(second.entries))
  checkWindow(refreshed, 'HEAD', 200)
  const last = await fetchPage(nextHistoryPage(refreshed))
  checkWindow(last, 'HEAD', 206)
  const base = await fetchPage(refreshHistory(), 'fixture-base')
  const lastBase = await fetchPage(nextHistoryPage(base), 'fixture-base')
  checkWindow(lastBase, 'fixture-base', 102)
  if (last.hasMore || lastBase.hasMore) throw new Error('Short Git history page did not stop paging')
}

async function checkFirstCommit(client: WakuClient) {
  for (const mode of ['staged', 'untracked', 'concurrent']) {
    const include = mode === 'untracked'
    const cwd = join(data, 'first-' + mode)
    await initRepository(cwd)
    await writeFile(join(cwd, 'first.txt'), 'initial contents\n')
    if (!include) git(cwd, 'add', '--', 'first.txt')
    const context = {
      client, cwd, base: null, task: null, checkout: cwd, current: () => client.connected,
    }
    const storage = fixtureStorage()
    const review = await loadCommitReview(context)
    if (review.historyHead !== null || gitPanelPrimary(review.reviewed) !== (include ? 'confirm-all' : 'commit'))
      throw new Error('The initial review did not identify the expected action on an unborn branch.')
    const submit = () => runCommitAction(context, review, 'commit', 'First change', include, storage)
    if (mode === 'concurrent') {
      git(cwd, 'commit', '--allow-empty', '--only', '-m', 'Concurrent root')
      const head = git(cwd, 'rev-parse', 'HEAD')
      await rejects(submit(), /checkout changed after review/)
      if (git(cwd, 'rev-parse', 'HEAD') !== head ||
          git(cwd, 'diff', '--cached', '--name-only').trim() !== 'first.txt' || storage.length)
        throw new Error('Rejecting a stale root commit changed the checkout or journal.')
    } else {
      await submit()
      if (git(cwd, 'rev-list', '--count', 'HEAD').trim() !== '1' ||
          git(cwd, 'show', 'HEAD:first.txt') !== 'initial contents\n' ||
          git(cwd, 'status', '--porcelain') || storage.length)
        throw new Error('The first commit did not record only the reviewed file.')
    }
  }
}

function disconnectBeforeCommit(client: WakuClient) {
  return {
    get connected() { return client.connected },
    subscribeConnectionState: client.subscribeConnectionState.bind(client),
    async request(...args: Parameters<WakuClient['request']>) {
      if (args[0].type === 'workspace' && args[0].operation.type === 'commit')
        throw new Error('Fixture disconnected before commit dispatch.')
      return client.request(...args)
    },
  } as WakuClient
}

async function checkCommitBranchRecovery(context: CommitContext, storage: Storage) {
  const { cwd, checkout, client } = context
  const owner = {
    ...context,
    task: context.task ?? prepareNewTask(newTask(crypto.randomUUID()), 'Branch recovery').task,
  }
  const review = await loadCommitReview(owner)
  const branch = review.reviewed.branch
  const before = git(cwd, 'rev-parse', 'HEAD')
  const status = git(cwd, 'status', '--porcelain')
  // Change only the catalog owner while a real review read is outstanding.
  // Git cannot detect this change by comparing HEAD, branch or patch bytes.
  const workspace = { kind: 'worktree' as const, name: 'fixture', path: cwd, branch, borrowed: false }
  const task = { ...owner.task, workspace }
  const reviewOwner = captureTaskCheckout(task, cwd)
  const changedOwner = {
    get connected() { return client.connected },
    subscribeConnectionState: client.subscribeConnectionState.bind(client),
    async request(...args: Parameters<WakuClient['request']>) {
      if (args[0].type === 'workspace' && args[0].operation.type === 'commit')
        throw new Error('A stale review dispatched a commit.')
      const response = await client.request(...args)
      workspace.borrowed = true
      return response
    },
  } as WakuClient
  await rejects(
    runCommitAction({
      ...owner, task, client: changedOwner, current: () => owner.current() && reviewOwner.matches(task, cwd),
    }, review, 'commit', 'Stale checkout ownership', true, storage),
    /changed/,
  )
  if (!workspace.borrowed || storage.length || git(cwd, 'rev-parse', 'HEAD') !== before ||
      git(cwd, 'status', '--porcelain') !== status)
    throw new Error('A change of checkout ownership did not preserve review state.')
  const interrupted = disconnectBeforeCommit(client)
  await rejects(
    runCommitAction({ ...owner, client: interrupted }, review, 'commit', 'Original branch only', true, storage),
    /before commit dispatch/,
  )
  const receipt = storage.getItem('goddard.one.pending-commit:' + checkout)
  if (!receipt) throw new Error('Interrupted commit lost its receipt.')
  // Exercise earlier desktop receipts against the same real checkout. Keep
  // their acknowledgement separate from the current task's branch review.
  const key = 'goddard.one.pending-commit:' + checkout
  const legacy = JSON.parse(receipt)
  delete legacy.taskId
  const unowned = JSON.stringify(legacy)
  const legacyStorage = fixtureStorage()
  legacyStorage.setItem(key, unowned)
  const hidden = await loadCommitRecovery(owner, unowned, legacyStorage)
  if (hidden.intent || hidden.subject !== undefined || hidden.head !== before.trim())
    throw new Error('An ownerless commit exposed private details or hid the current HEAD.')
  await rejects(
    runCommitAction(owner, review, 'commit', 'Blocked retry', true, legacyStorage),
    /pending Git operations/,
  )
  const cleared = await resumeCommitReview(owner, hidden, legacyStorage, unowned)
  if (cleared.message || legacyStorage.length || storage.getItem(key) !== receipt)
    throw new Error('Acknowledging an ownerless commit restored a draft or changed another receipt.')

  const combined = fixtureStorage()
  const syncKey = 'goddard.one.pending-sync:' + checkout
  combined.setItem(key, receipt)
  combined.setItem(syncKey, 'pending:sync')
  const restored = await resumePanelCommitReview(owner, review, combined, receipt, 'pending:sync')
  if (restored.recoveredIntent?.message !== 'Original branch only')
    throw new Error('The unchanged working copy lost its Commit All draft.')
  if (combined.getItem(key) !== null || combined.getItem(syncKey) !== 'pending:sync')
    throw new Error('Confirming commit history did not preserve the separate sync receipt.')
  await rejects(
    runCommitAction(owner, review, 'commit', 'Blocked during sync recovery', true, combined),
    /pending Git operations/,
  )

  const workingFile = join(cwd, 'unstaged.txt')
  const original = await readFile(workingFile, 'utf8')
  const retry = fixtureStorage()
  retry.setItem(key, receipt)
  const previous = await loadCommitRecovery(owner, receipt, retry)
  try {
    await writeFile(workingFile, 'same-count replacement\n')
    const result = await resumeCommitReview(owner, previous, retry, receipt)
    if (!previous.intent?.workingRevisionBefore || result.message || result.include ||
        result.review.reviewed.staged_revision !== review.reviewed.staged_revision ||
        git(cwd, 'rev-parse', 'HEAD') !== before || git(cwd, 'status', '--porcelain') !== status ||
        await readFile(workingFile, 'utf8') !== 'same-count replacement\n')
      throw new Error('Unstaged replacement reused the previous subject or changed the checkout.')
  } finally {
    await writeFile(workingFile, original)
  }

  // Rename only this disposable fixture branch, leaving HEAD and both diffs identical.
  git(cwd, 'branch', '-m', 'renamed-for-recovery')
  try {
    const recovery = await loadCommitRecovery(owner, receipt, storage)
    if (recovery.intent?.branchBefore !== branch || recovery.head !== before.trim() ||
        !commitBranchWarning(recovery.intent, recovery.branch))
      throw new Error('Recovery missed a same-HEAD branch change.')
    const panelStorage = fixtureStorage()
    panelStorage.setItem(key, receipt)
    const panel = await resumePanelCommitReview(owner, await loadCommitReview(owner), panelStorage, receipt)
    const draft = confirmedPanelDraft(
      null, recovery.intent, owner.task, panel.reviewed.head ?? panel.historyHead, panel.reviewed.branch,
      panel.reviewed.staged_revision,
    )
    if (draft || panelStorage.length)
      throw new Error('Panel confirmation retained a draft belonging to the previous branch.')
    const resumed = await resumeCommitReview(owner, recovery, storage, receipt)
    if (resumed.message || resumed.include || storage.length || git(cwd, 'rev-parse', 'HEAD') !== before ||
        git(cwd, 'status', '--porcelain') !== status)
      throw new Error('Branch recovery reused the previous draft or changed the worktree.')
  } finally {
    git(cwd, 'branch', '-m', branch)
  }
}

async function checkRejectedCommitPush(context: CommitContext, upstream: string, storage: Storage) {
  const { cwd, checkout } = context
  const branch = 'refs/heads/smoke-worktree'
  const before = git(cwd, 'rev-parse', 'HEAD')
  const subject = 'Commit before rejected push'
  await writeFile(join(cwd, 'recovery.txt'), 'local commit received\n')
  git(cwd, 'add', '--', 'recovery.txt')
  const review = await loadCommitReview(context)
  // Reject publication in the temporary bare repository, without changing
  // the client-side tracking ref or simulating a transport error.
  git(upstream, 'config', 'receive.hideRefs', branch)
  try {
    await rejects(runCommitAction(context, review, 'both', subject, false, storage), /reject|hidden ref/i)
  } finally {
    git(upstream, 'config', '--unset', 'receive.hideRefs')
  }
  const receipt = storage.getItem('goddard.one.pending-commit:' + checkout)
  const head = git(cwd, 'rev-parse', 'HEAD')
  if (!receipt || git(upstream, 'rev-parse', branch) !== before ||
      git(cwd, 'rev-parse', 'HEAD^') !== before || git(cwd, 'log', '-1', '--format=%s').trim() !== subject)
    throw new Error('The rejected push must leave one local commit and an unchanged upstream.')
  const recovery = await loadCommitRecovery(context, receipt, storage)
  if (recovery.head !== head.trim())
    throw new Error('The commit dialog could not acknowledge the new local HEAD.')
  const resumed = await resumeCommitReview(context, recovery, storage, receipt)
  if (resumed.message || resumed.review.counts.has_staged || !resumed.review.counts.can_push ||
      git(upstream, 'rev-parse', branch) !== before || storage.length)
    throw new Error('Review did not offer the pending push separately from the completed commit.')
  await runCommitAction(context, resumed.review, 'push', '', false, storage)
  if (git(upstream, 'rev-parse', branch) !== head || git(cwd, 'rev-parse', 'HEAD') !== head ||
      git(cwd, 'diff', '--cached', '--name-only') ||
      await readFile(join(cwd, 'unstaged.txt'), 'utf8') !== 'unreviewed change\n')
    throw new Error('The separate push changed local work or did not publish the recovered commit.')
  return head
}

async function checkGithubFileLinks(client: WakuClient) {
  const repo = join(data, 'github-file-links')
  await initRepository(repo)
  const nested = join(repo, 'nested')
  await mkdir(nested)
  const path = 'file #1%.txt'
  await writeFile(join(nested, path), 'tracked\n')
  git(repo, 'add', '--', 'nested')
  git(repo, 'commit', '-m', 'Tracked file')
  // Populate only local tracking refs. No fetch or connection to GitHub.
  git(repo, 'remote', 'add', 'origin', 'git@github.com:example/fixture.git')
  git(repo, 'update-ref', 'refs/remotes/origin/topic/files', 'HEAD')
  git(repo, 'branch', '--set-upstream-to=origin/topic/files', 'main')
  const expected = 'https://github.com/example/fixture/blob/topic/files/nested/file%20%231%25.txt'
  const canonical = await realpath(nested)
  const local = await workspaceEditorTarget(client, canonical, { path, root: canonical, source: 'worktree' })
  if (local.root || local.path !== 'nested/' + path)
    throw new Error('The nested workspace did not resolve to the Git editor path.')
  if (nested !== canonical) {
    const alias = await workspaceEditorTarget(client, nested, { path, root: nested, source: 'worktree' })
    if (alias.root !== nested || alias.path !== path)
      throw new Error('An unverified workspace alias was joined to a different root.')
  }
  const finder = await githubFileUrl(client, nested, { path, root: nested, source: 'worktree' })
  const gitFile = await githubFileUrl(client, nested, { path: 'nested/' + path, source: 'worktree' })
  if (finder !== expected || gitFile !== expected)
    throw new Error('GitHub file links lost the tracked ref or nested repo path.')
  await writeFile(join(nested, 'local.txt'), 'unpublished\n')
  git(repo, 'add', '--', 'nested/local.txt')
  git(repo, 'commit', '-m', 'Local only')
  if (await githubFileUrl(client, nested, { path: 'local.txt', root: nested, source: 'worktree' }))
    throw new Error('An unpushed file received a GitHub link.')
}

async function checkEditorRefresh(client: WakuClient, cwd: string) {
  const path = 'staged.txt'
  const editors = createFileEditors()
  const target = { path, source: 'worktree' as const }
  const scope = { daemon: 'smoke', taskId: 'first', cwd, privateTask: false }
  const editor = editors.acquire(client, scope, target)
  const other = editors.acquire(client, { ...scope, taskId: 'second' }, target)
  async function load(file: typeof editor) {
    const ready = Promise.withResolvers<void>()
    const unsubscribe = file.subscribe(() => {
      if (!file.getSnapshot().loading) ready.resolve()
    })
    file.start()
    await ready.promise
    unsubscribe()
  }
  try {
    if (editor === other) throw new Error('Two tasks shared one live file editor.')
    await load(editor)
    if (editor.getSnapshot().text !== 'original\n')
      throw new Error('The editor did not load the worktree file.')
    await writeFile(join(cwd, path), 'external edit\n')
    await editor.reloadIfClean()
    if (editor.getSnapshot().text !== 'external edit\n')
      throw new Error('The clean editor did not refresh from the daemon.')
    editor.edit('unsaved text\n')
    await load(other)
    if (other.getSnapshot().text !== 'external edit\n' || other.hasPendingChanges())
      throw new Error('The second task inherited an unsaved draft.')
    other.edit('reviewed change\n')
    await other.save()
    if (other.hasPendingChanges()) throw new Error('The second task could not save its edit.')
    await editor.reloadIfClean()
    await editor.save()
    if (!editor.hasPendingChanges() || editor.getSnapshot().text !== 'unsaved text\n' ||
        !editor.getSnapshot().error?.includes('changed on disk') ||
        await readFile(join(cwd, path), 'utf8') !== 'reviewed change\n')
      throw new Error('An external edit was overwritten or the unsaved buffer was lost.')
  } finally {
    editor.dispose()
    other.dispose()
  }
}

// Exercise the real daemon prompt with a local provider. Change a file after
// generation but before the dialog receives the reply, keeping line counts stable.
async function checkCommitGeneration(
  context: CommitContext,
  review: Awaited<ReturnType<typeof loadCommitReview>>,
) {
  const { client, cwd } = context
  const binary = join(await realpath(data), 'commit-provider')
  await writeFile(binary, [
    '#!/bin/sh',
    'case "$*" in',
    '  *"+reviewed change"*"+unreviewed change"*) echo "Describe both files" ;;',
    '  *"+changed during generation"*) exit 1 ;;',
    '  *"+reviewed change"*) echo "Describe staged file" ;;',
    '  *) exit 1 ;;',
    'esac',
  ].join('\n'), { mode: 0o700 })
  const working = join(cwd, 'unstaged.txt')
  const provider = {
    get connected() { return client.connected },
    subscribeConnectionState: client.subscribeConnectionState.bind(client),
    async request(...args: Parameters<WakuClient['request']>) {
      const [command] = args
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { provider_binary_overrides: { codex: binary } } }
      if (command.type !== 'workspace' || command.operation.type !== 'generateCommitMessage')
        return client.request(...args)
      if (command.operation.invocation.binary !== binary)
        throw new Error('The commit provider escaped the isolated fixture.')
      const response = await client.request(...args)
      if (command.operation.include_unstaged) {
        if (response.type !== 'workspace' || response.result.type !== 'commitMessage' ||
            response.result.message !== 'Describe both files')
          throw new Error('The generated subject did not include the working changes.')
        await writeFile(working, 'changed during generation\n')
      }
      return response
    },
  } as WakuClient
  const owner = { ...context, client: provider, task: { provider: 'codex' } as AgentSession }
  const storage = fixtureStorage()
  const generate = (all: boolean) => runCommitAction(owner, review, 'both', '', all, storage)
  const head = git(cwd, 'rev-parse', 'HEAD')
  await rejects(generate(true), /Files changed since review/)
  if ((await generate(false)).subject !== 'Describe staged file' ||
      git(cwd, 'rev-parse', 'HEAD') !== head || storage.length)
    throw new Error('Commit generation crossed the staged boundary or changed commit state.')
  await writeFile(working, 'unreviewed change\n')
}

async function checkNestedProject(client: WakuClient, root: string, local: boolean) {
  await initRepository(root)
  const cwd = join(root, 'src')
  await mkdir(cwd)
  const path = 'file[1].txt'
  const selected = join(root, path)
  const sibling = join(root, 'file1.txt')
  const nested = join(cwd, path)
  for (const file of [selected, sibling, nested]) await writeFile(file, 'original\n')
  git(root, 'add', '.')
  git(root, 'commit', '-m', 'Nested project')
  git(root, 'config', 'diff.relative', 'true')
  git(root, 'config', 'diff.noprefix', 'true')
  await writeFile(selected, 'selected edit\n')
  await writeFile(sibling, 'keep sibling\n')
  const current = () => client.connected
  const context = { client, cwd, base: null, task: null, checkout: root, current }
  const outside = await loadCommitReview(context)
  if (outside.counts.has_unstaged || outside.counts.additions || outside.counts.deletions)
    throw new Error('The dialog counted unrelated edits outside the project.')
  const storage = fixtureStorage()
  await rejects(
    runCommitAction(context, outside, 'commit', 'Outside only', true, storage),
    /There are no changes to commit/,
  )
  if (storage.length) throw new Error('An empty project commit left a pending receipt.')
  await writeFile(nested, 'keep nested\n')
  const mutate = async (type: 'stageFile' | 'unstageFile') => {
    const result = await client.request({ type: 'workspace', operation: { type, cwd, path } })
    if (result.type !== 'workspace' || result.result.type !== 'ack')
      throw new Error('The nested project file action failed.')
  }
  const target = reviewTarget(path, false)
  const { reviewed: { data: preview } } = await loadReviewPatch(client, cwd, target.source, target, undefined, current)
  if (reviewPath(preview.patch) !== path || !preview.patch.includes('+selected edit') ||
      preview.patch.includes('+keep'))
    throw new Error('The nested project preview did not isolate the selected file.')
  await mutate('stageFile')
  const staged = await loadCommitReview(context)
  if (staged.counts.staged_additions !== 1 || staged.counts.staged_deletions !== 1 ||
      staged.counts.additions !== 2 || staged.counts.deletions !== 2)
    throw new Error('The dialog totals do not match the staged and combined commit scopes.')
  if (staged.reviewed.staged.length !== 1 || staged.reviewed.staged[0]?.path !== path)
    throw new Error('The nested project staged a different file.')
  await mutate('unstageFile')
  const unstaged = await loadCommitReview(context)
  if (unstaged.reviewed.staged.length) throw new Error('The nested project did not unstage the file.')
  const discard = await prepareDiscard(client, cwd, unstaged.reviewed, path)
  await discardGitFile(client, cwd, null, discard, current)
  if (await readFile(selected, 'utf8') !== 'original\n')
    throw new Error('The nested project did not discard the selected edit.')
  await writeFile(selected, 'reviewed edit\n')
  await mutate('stageFile')
  const patch = await readWorkspaceReview(client, cwd, 'staged')
  if (reviewPath(patch.patch) !== path || !patch.patch.includes('+reviewed edit'))
    throw new Error('Staged review omitted a file outside the project subdirectory.')
  const combined = await readWorkspaceReview(client, cwd, 'uncommitted')
  const closeReview = registerCommitReviews(context, { current: [{ data: combined }, { data: patch }] })
  const before = git(root, 'rev-parse', 'HEAD')
  try {
    await writeFile(selected, 'replaced edit\n')
    await mutate('stageFile')
    const changed = await loadCommitReview(context)
    await rejects(
      runCommitAction(context, changed, 'commit', 'Stale outside edit', true, storage),
      /Files changed since review/,
    )
    if (storage.length || git(root, 'rev-parse', 'HEAD') !== before)
      throw new Error('A project-only review authorized a changed staged file outside the project.')
  } finally {
    closeReview()
  }
  await writeFile(selected, 'reviewed edit\n')
  await mutate('stageFile')
  const review = await loadCommitReview(context)
  await runCommitAction(context, review, 'commit', 'Nested review', false, fixtureStorage())
  const sha = git(root, 'rev-parse', 'HEAD').trim()
  const history = await readCommitReview(client, cwd, sha)
  const tip = await readCommitTip(client, cwd)
  if (tip?.sha !== sha || tip.additions !== 1 || tip.deletions !== 1)
    throw new Error('The history totals omitted the committed root file.')
  const file = reviewPath(history.patch)
  if (file !== path || !history.patch.includes('+reviewed edit') ||
      git(root, 'diff-tree', '--no-commit-id', '--name-only', '-r', sha).trim() !== path ||
      await readFile(sibling, 'utf8') !== 'keep sibling\n' ||
      await readFile(nested, 'utf8') !== 'keep nested\n')
    throw new Error('The nested project commit crossed file boundaries or lost its review.')
  const editor = await commitEditorPath({ client, cwd, local }, file, current)
  if (editor !== (local ? await realpath(selected) : null))
    throw new Error('The nested project commit resolved the wrong editor destination.')
  // Older shells saved commit recovery under the shell directory. Once
  // acknowledged, even a still-open action must use a fresh root review.
  const visit = {
    root: await inspectGitRoot(client, cwd),
    verifyRoot: async () => (await inspectGitRoot(client, cwd)) === visit.root,
  }
  const bind = () => bindTerminalGit(storage, 'shell', cwd, visit, local ? undefined : 'project')
  const checkout = JSON.stringify(['shell', cwd])
  const receipt = 'pending:' + crypto.randomUUID()
  storage.setItem('goddard.one.pending-commit:' + checkout, receipt)
  const legacy = bind()
  if (!legacy?.recovered || legacy.cwd !== cwd) throw new Error('Lost nested terminal recovery.')
  const scope = { ...context, checkout, verifyRoot: legacy.verifyRoot }
  const baseline = await loadCommitReview(scope)
  await resumePanelCommitReview(scope, baseline, storage, receipt)
  await rejects(runCommitAction(scope, baseline, 'commit', 'Old terminal', true, storage), /terminal checkout changed/)
  const shared = bind()
  if (!legacy.recovered() || storage.length || !shared || shared.cwd !== visit.root ||
      shared.daemon !== (local ? 'shell' : 'project') || !(await shared.verifyRoot()) ||
      git(root, 'rev-parse', 'HEAD').trim() !== sha)
    throw new Error('Terminal recovery did not return to the shared checkout.')
  // Switching branches at the same tip leaves the directory and patch unchanged.
  // Only the live branch from the daemon distinguishes these two reviews.
  const drafts = createTerminalGitDraft()
  const draft = drafts.resolve(shared, visit.root)
  const branch = baseline.reviewed.branch
  draft.current = { owner: checkout, branch, message: 'Original branch only' }
  git(root, 'switch', '-c', 'terminal-draft-check')
  const switched = await loadCommitReview({ ...context, cwd: shared.cwd, verifyRoot: shared.verifyRoot })
  if (switched.reviewed.branch !== 'terminal-draft-check' ||
      gitTabMessage(draft.current, checkout, switched.reviewed.branch) !== null)
    throw new Error('A terminal commit draft crossed branches at the same tip.')
  git(root, 'switch', branch)
  const returned = await loadCommitReview({ ...context, cwd: shared.cwd, verifyRoot: shared.verifyRoot })
  const restored = drafts.resolve(shared, visit.root).current
  if (!restored || gitTabMessage(restored, checkout, returned.reviewed.branch) !== 'Original branch only')
    throw new Error('Returning to the original branch lost the terminal draft.')
  // A terminal in src initially belongs to the parent. Simulate another
  // shell running git init just after the daemon answers the first probe.
  git(root, 'add', '--', 'file1.txt')
  const parent = { ...context, cwd: root }
  const stagedParent = await loadCommitReview(parent)
  const parentDiscard = await prepareDiscard(client, root, stagedParent.reviewed, 'file1.txt')
  const originalRoot = await inspectGitRoot(client, cwd)
  if (!originalRoot || await realpath(originalRoot) !== await realpath(root))
    throw new Error('The terminal did not start in the parent checkout.')
  let initialized = false
  await rejects(runCommitAction({
    ...parent,
    async verifyRoot() {
      const found = await inspectGitRoot(client, cwd)
      if (!initialized) {
        git(cwd, 'init', '-b', 'main')
        initialized = true
      }
      return found === originalRoot
    },
  }, stagedParent, 'commit', 'Stale terminal target', false, storage), /terminal checkout changed/)
  if (!initialized || storage.length || git(root, 'rev-parse', 'HEAD').trim() !== sha ||
      git(root, 'diff', '--cached', '--name-only').trim() !== 'file1.txt' ||
      git(root, 'show', ':file1.txt') !== 'keep sibling\n')
    throw new Error('The stale terminal commit changed parent history, staging or recovery state.')
  await rejects(discardGitFile(client, root, null, parentDiscard, current,
    async () => (await inspectGitRoot(client, cwd)) === originalRoot), /file or checkout changed/)

  // Delay delivery of the confirmed staged patch until another editor has
  // saved a working copy. The patch itself is still byte-for-byte identical.
  let editing = false
  const editingClient = {
    async request(...args: Parameters<WakuClient['request']>) {
      const result = await client.request(...args)
      if (editing && result.type === 'workspace' && result.result.type === 'reviewDiff')
        await writeFile(sibling, 'late working edit\n')
      return result
    },
  } as WakuClient
  const stagedDiscard = await prepareDiscard(editingClient, root, stagedParent.reviewed, 'file1.txt')
  editing = true
  await rejects(discardGitFile(editingClient, root, null, stagedDiscard, current), /file or checkout changed/)
  if (git(root, 'show', ':file1.txt') !== 'keep sibling\n' ||
      await readFile(sibling, 'utf8') !== 'late working edit\n')
    throw new Error('Discard lost the staged or newly edited copy.')
  console.log('Stale discard preserved the staged version and the later working edit.')
  console.log('Nested terminal root change preserved the parent commit and staged edit.')
  console.log(`Nested project preview, stage, unstage, discard, commit and history passed over ${local ? 'local' : 'SSH'}.`)
}

// Hold Git after the ref update so the SSH link really closes before the
// daemon can acknowledge the commit. Only the disposable clone uses this hook.
async function checkSshCommitDisconnect(
  client: WakuClient,
  directory: string,
  reconnect: () => Promise<WakuClient>,
  taskId: string,
  projectId: string,
) {
  const repository = join(directory, 'repository')
  async function contextFor(link: WakuClient): Promise<CommitContext> {
    const result = await link.request({ type: 'hydrateSession', sessionId: taskId })
    if (result.type !== 'session' || !result.session || result.session.id !== taskId)
      throw new Error('The SSH commit task was unavailable.')
    const task = result.session
    const target = remoteGitTarget('ssh-fixture', task, [{ id: projectId, path: repository }])
    if (!target?.linked || git(target.cwd, 'rev-parse', '--path-format=absolute', '--git-common-dir').trim() !==
        await realpath(join(repository, '.git')))
      throw new Error('The SSH task did not select the disposable linked checkout.')
    return {
      client: link, task, cwd: target.cwd, base: target.base,
      checkout: JSON.stringify([target.daemon, target.cwd]),
      current: () => link.connected,
    }
  }
  const context = await contextFor(client)
  const { cwd, checkout } = context
  const before = git(cwd, 'rev-parse', 'HEAD').trim()
  const original = git(repository, 'status', '--porcelain')
  const hooks = join(directory, 'commit-hooks')
  await mkdir(hooks)
  git(repository, 'config', 'user.name', 'Goddard Smoke Test')
  git(repository, 'config', 'user.email', 'smoke@example.invalid')
  git(repository, 'config', 'core.hooksPath', hooks)
  await writeFile(join(hooks, 'post-commit'), `#!/bin/sh
cd "$(dirname "$0")" || exit 1
touch committed
for i in $(seq 1 300); do
  test -f release && exit 0
  sleep 0.1
done
exit 1
`, { mode: 0o755 })
  await writeFile(join(cwd, 'staged.txt'), 'SSH reviewed\n')
  git(cwd, 'add', '--', 'staged.txt')
  await writeFile(join(cwd, 'staged.txt'), 'SSH working copy\n')
  const storage = fixtureStorage()
  const key = 'goddard.one.pending-commit:' + checkout
  const review = await loadCommitReview(context)
  const message = 'SSH interrupted commit'
  const attempt = runCommitAction(context, review, 'commit', message, false, storage)
  let settled = false
  const interrupted = attempt.then(() => false, () => true).finally(() => { settled = true })
  let replacement: WakuClient
  try {
    const deadline = Date.now() + 15_000
    while (!existsSync(join(hooks, 'committed'))) {
      if (Date.now() >= deadline) throw new Error('The SSH commit did not reach the post-commit hook.')
      if (settled) await attempt
      await Bun.sleep(25)
    }
    if (settled) throw new Error('The commit settled before the SSH disconnect.')
    replacement = await reconnect()
    if (!(await interrupted)) throw new Error('The disconnected client acknowledged the SSH commit.')
  } finally {
    await writeFile(join(hooks, 'release'), '')
  }
  const receipt = storage.getItem(key)
  const next = await contextFor(replacement)
  if (!receipt || client.connected || next.checkout !== checkout)
    throw new Error('The SSH reconnect lost the pending commit or changed the task checkout.')
  const recovery = await loadCommitRecovery(next, receipt, storage)
  if (recovery.intent?.headBefore !== before || recovery.subject !== message ||
      recovery.head !== git(cwd, 'rev-parse', 'HEAD').trim())
    throw new Error('The SSH replacement could not identify the commit and reviewed parent.')
  const resumed = await resumeCommitReview(next, recovery, storage, receipt)
  if (resumed.message || storage.length || git(cwd, 'rev-list', '--count', before + '..HEAD').trim() !== '1' ||
      git(cwd, 'show', 'HEAD:staged.txt') !== 'SSH reviewed\n' ||
      await readFile(join(cwd, 'staged.txt'), 'utf8') !== 'SSH working copy\n' ||
      await readFile(join(cwd, 'unstaged.txt'), 'utf8') !== 'dirty SSH checkout\n' ||
      git(cwd, 'diff', '--cached', '--name-only') !== '' ||
      await readFile(join(cwd, 'untracked.txt'), 'utf8') !== 'untracked SSH file\n' ||
      git(repository, 'status', '--porcelain') !== original || git(repository, 'rev-parse', 'HEAD').trim() !== before)
    throw new Error('SSH recovery replayed the commit or changed unreviewed files.')
  console.log('OpenSSH disconnected during post-commit and recovered one staged commit on the moved task.')
  return replacement
}

async function checkWorktreeCommit(client: WakuClient, repository: string, remote?: CommitContext) {
  const worktree = remote?.cwd ?? join(data, 'worktree')
  const base = git(repository, 'rev-parse', 'HEAD')
  if (!remote) git(repository, 'worktree', 'add', '-b', 'smoke-worktree', worktree)
  async function mutateFile(type: 'stageFile' | 'unstageFile' | 'ignoreFile', path: string) {
    const response = await client.request({
      type: 'workspace',
      operation: { type, cwd: worktree, path },
    })
    if (response.type !== 'workspace' || response.result.type !== 'ack')
      throw new Error(`The daemon did not confirm ${type}.`)
  }
  const context = remote ?? {
    client, cwd: worktree, base: 'main', task: null, checkout: worktree,
    current: () => client.connected,
  }
  const stagedPath = join(worktree, 'staged.txt')
  if (await readTaskChangeCounts(client, worktree))
    throw new Error('A clean task checkout showed a change count.')
  await checkEditorRefresh(client, worktree)
  await writeFile(join(worktree, 'unstaged.txt'), 'unreviewed change\n')
  await mutateFile('stageFile', 'staged.txt')
  const panel = createGitPanelReader()
  const header = await readTaskChangeCounts(client, worktree)
  const uncommitted = await readWorkspaceReview(client, worktree, 'uncommitted')
  if (header?.additions !== 2 || header.deletions !== 2 ||
      !uncommitted.patch.includes('+reviewed change') || !uncommitted.patch.includes('+unreviewed change'))
    throw new Error('The header counts or uncommitted review missed staged or working changes.')
  const stagedPanel = await panel.read(client, worktree, context.base, false)
  const stagedState = await loadCommitReview(context)
  if (
    !stagedPanel || gitPanelPrimary(stagedPanel.reviewed) !== 'commit' ||
    stagedPanel.reviewed.staged_revision !== stagedState.reviewed.staged_revision ||
    gitPanelPrimary(stagedState.reviewed) !== 'commit' ||
    stagedState.reviewed.staged.map((file) => file.path).join() !== 'staged.txt' ||
    git(worktree, 'show', ':staged.txt') !== 'reviewed change\n' ||
    git(repository, 'diff', '--cached', '--name-only')
  ) throw new Error('Staging did not update only the selected worktree and file.')
  if (!remote) await checkCommitGeneration(context, stagedState)
  await mutateFile('unstageFile', 'staged.txt')
  panel.invalidate()
  const unstagedPanel = await panel.read(client, worktree, context.base, false)
  const unstagedState = await loadCommitReview(context)
  if (
    !unstagedPanel || gitPanelPrimary(unstagedPanel.reviewed) !== 'confirm-all' ||
    unstagedPanel.reviewed.staged.length ||
    gitPanelPrimary(unstagedState.reviewed) !== 'confirm-all' ||
    unstagedState.reviewed.staged.length ||
    !unstagedState.reviewed.unstaged.some((file) => file.path === 'staged.txt') ||
    git(worktree, 'show', ':staged.txt') !== 'original\n' ||
    await readFile(stagedPath, 'utf8') !== 'reviewed change\n'
  ) throw new Error('Unstaging did not restore the index while preserving the working copy.')
  await mutateFile('stageFile', 'staged.txt')
  await writeFile(stagedPath, 'working copy change\n')

  // Exercise the same commit paths against a pre-revision Git panel response.
  let dropHistory = false
  const legacyContext = {
    ...context,
    client: {
      get connected() { return client.connected },
      subscribeConnectionState: client.subscribeConnectionState.bind(client),
      async request(...args: Parameters<WakuClient['request']>) {
        const reply = await client.request(...args)
        if (dropHistory && reply.type === 'workspace' && reply.result.type === 'commits')
          throw new Error('Fixture dropped the history response.')
        if (reply.type !== 'workspace' || reply.result.type !== 'gitPanel' || !reply.result.snapshot)
          return reply
        const snapshot = { ...reply.result.snapshot }
        delete snapshot.head
        delete snapshot.staged_revision
        return { ...reply, result: { ...reply.result, snapshot } }
      },
    } as WakuClient,
  }
  const legacyReview = await loadCommitReview(legacyContext)
  if (!legacyReview.stagedPatch) throw new Error('Could not capture legacy staged contents.')
  if (!legacyReview.historyHead) throw new Error('Could not capture legacy HEAD.')
  if (!legacyReview.workingPatch) throw new Error('Could not capture legacy working changes.')
  const initialReview = await loadCommitReview(context)
  const { reviewed, counts } = initialReview
  if (!counts.has_staged || !counts.has_unstaged || reviewed.branch !== 'smoke-worktree')
    throw new Error('One did not identify the intended worktree and commit scope.')
  if (gitPanelPrimary(reviewed) !== 'commit')
    throw new Error('A partially staged file must keep the Git panel focused on the index.')
  const [staged, unstaged] = await Promise.all([
    readSelectedFileReview(client, worktree, reviewTarget('staged.txt', true)),
    readSelectedFileReview(client, worktree, reviewTarget('staged.txt', false)),
  ])
  if (
    !staged?.patch.includes('-original\n+reviewed change\n') ||
    staged.patch.includes('working copy change') ||
    !unstaged?.patch.includes('-reviewed change\n+working copy change\n')
  ) throw new Error('One did not keep the index and working-copy diffs separate.')
  const storage = fixtureStorage()
  dropHistory = true
  const incomplete = await loadCommitReview(legacyContext)
  await rejects(
    runCommitAction(legacyContext, legacyReview, 'commit', 'No current HEAD', false, storage),
    /Could not verify checkout history/,
  )
  dropHistory = false
  await rejects(
    runCommitAction(legacyContext, incomplete, 'commit', 'No reviewed HEAD', false, storage),
    /Could not verify checkout history/,
  )
  if (git(worktree, 'rev-parse', 'HEAD') !== base || storage.length ||
      git(worktree, 'show', ':staged.txt') !== 'reviewed change\n' ||
      await readFile(stagedPath, 'utf8') !== 'working copy change\n')
    throw new Error('A missing history reply changed the worktree, index or commit journal.')
  const retryOwner = {
    ...context,
    task: context.task ?? prepareNewTask(newTask(crypto.randomUUID()), 'Index recovery').task,
  }
  const retryStorage = fixtureStorage()
  await rejects(
    runCommitAction({ ...retryOwner, client: disconnectBeforeCommit(client) },
      initialReview, 'commit', 'Original index only', false, retryStorage),
    /before commit dispatch/,
  )
  const retryReceipt = retryStorage.getItem('goddard.one.pending-commit:' + context.checkout)
  if (!retryReceipt) throw new Error('Missing interrupted staged commit.')
  const retry = await loadCommitRecovery(retryOwner, retryReceipt, retryStorage)
  await writeFile(stagedPath, 'different staged bytes\n')
  git(worktree, 'add', '--', 'staged.txt')
  await writeFile(stagedPath, 'working copy change\n')
  const changedIndex = await loadCommitReview(context)
  if (!reviewed.staged_revision || !changedIndex.reviewed.staged_revision ||
    reviewed.staged_revision === changedIndex.reviewed.staged_revision ||
    JSON.stringify(reviewed.staged) !== JSON.stringify(changedIndex.reviewed.staged))
    throw new Error('The staged revision did not distinguish a same-count index edit.')
  const retryResult = await resumeCommitReview(retryOwner, retry, retryStorage, retryReceipt)
  if (retry.intent?.stagedRevisionBefore !== reviewed.staged_revision ||
      retryResult.message || retryResult.include || retryStorage.length ||
      git(worktree, 'rev-parse', 'HEAD') !== base ||
      git(worktree, 'show', ':staged.txt') !== 'different staged bytes\n' ||
      await readFile(stagedPath, 'utf8') !== 'working copy change\n')
    throw new Error('Same-count index replacement reused a draft or changed checkout state.')
  await rejects(
    runCommitAction(legacyContext, legacyReview, 'commit', 'Stale legacy staged bytes', false, storage),
    /Files changed since review/,
  )
  await rejects(
    runCommitAction(context, initialReview, 'commit', 'Stale staged bytes', false, storage),
    /The checkout changed after review/,
  )
  await writeFile(stagedPath, 'reviewed change\n')
  git(worktree, 'add', '--', 'staged.txt')
  await writeFile(stagedPath, 'working copy change\n')
  // Move HEAD without changing the staged and unstaged file lists.
  git(worktree, 'commit', '--allow-empty', '--only', '-m', 'Concurrent empty commit')
  const movedHead = git(worktree, 'rev-parse', 'HEAD')
  await rejects(
    runCommitAction(legacyContext, legacyReview, 'commit', 'Stale legacy HEAD', false, storage),
    /The checkout changed after review/,
  )
  await rejects(
    runCommitAction(context, initialReview, 'commit', 'Stale fixture review', false, storage),
    /The checkout changed after review/,
  )
  if (
    git(worktree, 'rev-parse', 'HEAD') !== movedHead ||
    git(worktree, 'show', ':staged.txt') !== 'reviewed change\n' ||
    storage.length !== 0
  ) throw new Error('Rejecting a stale review changed the index, HEAD, or commit recovery state.')

  await checkCommitBranchRecovery(context, storage)
  const fresh = await loadCommitReview(context)
  // The two panel snapshots can verify HEAD without a history reply.
  // Lose the commit acknowledgement too, after the real commit succeeds.
  const owner = remote ?? {
    ...context,
    task: prepareNewTask(newTask(crypto.randomUUID()), 'Review fixture').task,
  }
  const interrupted = {
    get connected() { return client.connected },
    subscribeConnectionState: client.subscribeConnectionState.bind(client),
    async request(...args: Parameters<WakuClient['request']>) {
      const reply = await client.request(...args)
      if (reply.type === 'workspace' && reply.result.type === 'commitSnapshot')
        throw new Error('Fixture dropped the recovery snapshot.')
      if (reply.type === 'workspace' && reply.result.type === 'commits')
        throw new Error('Fixture dropped the history response.')
      if (args[0].type === 'workspace' && args[0].operation.type === 'commit' &&
          reply.type === 'workspace' && reply.result.type === 'ack')
        throw new Error('Fixture dropped the commit acknowledgment.')
      return reply
    },
  } as WakuClient
  await rejects(
    runCommitAction({ ...owner, client: interrupted }, fresh, 'commit',
      'Review fixture change', false, storage),
    /dropped the commit acknowledgment/,
  )
  const receipt = storage.getItem('goddard.one.pending-commit:' + context.checkout)
  if (!receipt) throw new Error('An unconfirmed commit did not leave a review record.')
  // The open panel still shows the pre-commit HEAD. Its acknowledgement
  // must leave the record available for a fresh review from either surface.
  await rejects(resumePanelCommitReview(owner, fresh, storage, receipt), /checkout changed/)
  if (storage.getItem('goddard.one.pending-commit:' + context.checkout) !== receipt)
    throw new Error('Stale Git panel consumed an unconfirmed commit.')
  const recovery = await loadCommitRecovery(owner, receipt, storage)
  if (!remote && recovery.intent?.headBefore !== movedHead.trim())
    throw new Error('The receipt lost the reviewed parent after a missing history reply.')
  if (recovery.branch !== 'smoke-worktree' || recovery.head !== git(worktree, 'rev-parse', 'HEAD').trim() ||
      recovery.head === movedHead.trim() || Number(storage.length) !== 1)
    throw new Error('Commit recovery did not show the actual new HEAD on the selected branch.')
  await rejects(
    runCommitAction(context, fresh, 'commit', 'Review fixture change', false, storage),
    /pending Git operations/,
  )
  await rejects(
    resumeCommitReview({ ...owner, client: interrupted }, recovery, storage, receipt),
    /dropped the recovery snapshot/,
  )
  if (storage.getItem('goddard.one.pending-commit:' + context.checkout) !== receipt)
    throw new Error('Interrupted review lost the pending commit record.')
  const reopened = await loadCommitRecovery(owner, receipt, storage)
  const resumed = await resumeCommitReview(owner, reopened, storage, receipt)
  if (git(worktree, 'rev-list', '--count', movedHead.trim() + '..HEAD').trim() !== '1' || storage.length)
    throw new Error('Commit recovery duplicated a commit or failed to clear its own record.')
  if (resumed.message || git(worktree, 'rev-parse', 'HEAD').trim() !== recovery.head)
    throw new Error('Recovery reused a completed commit subject or replayed the commit.')
  if (
    git(worktree, 'show', 'HEAD:staged.txt') !== 'reviewed change\n' ||
    await readFile(join(worktree, 'staged.txt'), 'utf8') !== 'working copy change\n' ||
    git(worktree, 'show', 'HEAD:unstaged.txt') !== 'original\n' ||
    !git(worktree, 'diff', '--name-only').includes('unstaged.txt') ||
    git(repository, 'rev-parse', 'HEAD') !== base
  ) throw new Error('One did not commit only the reviewed staged change on the intended worktree.')

  const commitSha = git(worktree, 'rev-parse', 'HEAD').trim()
  const referenceCwd = await transcriptCommitCheckout(client, repository, { projectRoot: repository, worktree })
  const entry = await readTranscriptCommit(client, referenceCwd, commitSha.slice(0, 10))
  if (referenceCwd !== worktree || entry?.sha !== commitSha || entry.subject !== 'Review fixture change')
    throw new Error('Transcript commit lookup did not resolve the abbreviated SHA in its turn workspace.')
  const commitDiff = await readCommitReview(client, referenceCwd, entry.sha)
  if (!commitDiff.patch.includes('-original\n+reviewed change\n') ||
      commitDiff.patch.includes('working copy change'))
    throw new Error('Transcript commit review did not show the confirmed commit patch.')

  const beforeDiscard = await loadCommitReview(context)
  const originalDiscard = await prepareDiscard(client, worktree, beforeDiscard.reviewed, 'staged.txt')
  const file = join(worktree, 'staged.txt')
  await writeFile(file, 'new working copy change\n')
  const afterEdit = await loadCommitReview(context)
  const freshDiscard = await prepareDiscard(client, worktree, afterEdit.reviewed, 'staged.txt')
  if (JSON.stringify(originalDiscard.scope) !== JSON.stringify(freshDiscard.scope))
    throw new Error('The discard fixture did not preserve the reviewed file counts.')
  await rejects(
    discardGitFile(client, worktree, 'main', originalDiscard, context.current),
    /file or checkout changed/,
  )
  if (await readFile(file, 'utf8') !== 'new working copy change\n')
    throw new Error('Rejecting stale discard changed the worktree.')
  // A second window records an interrupted sync after the first status read.
  const syncReceipt = 'goddard.one.pending-sync:' + context.checkout
  let checks = 0
  await rejects(
    discardGitFile(client, worktree, 'main', freshDiscard, () => {
      if (++checks === 2) storage.setItem(syncReceipt, 'other-window')
      requireClearGitJournal(storage, context.checkout)
      return context.current()
    }),
    /pending Git operations/,
  )
  if (storage.getItem(syncReceipt) !== 'other-window' || await readFile(file, 'utf8') !== 'new working copy change\n')
    throw new Error('Discard overwrote a pending sync or a working file.')
  storage.removeItem(syncReceipt)
  await discardGitFile(client, worktree, 'main', freshDiscard, context.current)
  if (
    await readFile(file, 'utf8') !== 'reviewed change\n' ||
    await readFile(join(worktree, 'unstaged.txt'), 'utf8') !== 'unreviewed change\n'
  ) throw new Error('Discard did not restore only the reviewed file.')
  const upstream = join(dirname(worktree), 'upstream.git')
  git(repository, 'init', '--bare', upstream)
  git(worktree, 'remote', 'add', 'origin', upstream)
  git(worktree, 'push', 'origin', `${base.trim()}:refs/heads/smoke-worktree`)
  git(worktree, 'branch', '--set-upstream-to=origin/smoke-worktree')
  if (!remote) {
    const trees = await readGitSettings(client, repository, 'worktrees')
    const branches = await readGitSettings(client, repository, 'branches')
    const checkout = trees?.find(row => row.kind === 'worktree' && row.entry.branch === 'smoke-worktree')
    const local = branches?.find(row => row.key === 'heads/smoke-worktree')
    const tracking = visibleGitRows(branches ?? [], 'origin', new Set())
    if (!trees?.some(row => row.kind === 'worktree' && row.entry.isMain) ||
        checkout?.kind !== 'worktree' || await realpath(checkout.entry.path) !== await realpath(worktree) ||
        !checkout.entry.dirtyFiles || local?.kind !== 'branch' || !local.entry.checkedOutIn ||
        await realpath(local.entry.checkedOutIn) !== await realpath(worktree) ||
        !tracking.some(row => row.key === 'remotes/origin/smoke-worktree'))
      throw new Error('Git settings lost a dirty linked worktree or confused its local and tracking refs.')
    // Only the disposable bare fixture has this branch. A stale local tracking
    // ref should disappear when the origin group is explicitly reopened.
    git(upstream, 'update-ref', 'refs/heads/browser-new', base.trim())
    git(repository, 'update-ref', 'refs/remotes/origin/browser-stale', base.trim())
    const groups = repositoryRemotes(client, 'fixture', repository)
    await groups.toggle('origin')
    if (groups.state.revision !== 0) throw new Error('Closing origin fetched remote refs.')
    await groups.toggle('origin')
    const refreshed = await readGitSettings(client, repository, 'branches')
    if (!refreshed?.some(row => row.key === 'remotes/origin/browser-new') ||
        refreshed.some(row => row.key === 'remotes/origin/browser-stale'))
      throw new Error('Opening origin did not refresh and prune its local tracking refs.')
    console.log('Git settings refreshed and pruned tracking refs from the local bare remote.')
  }
  const pushReview = await loadCommitReview(context)
  if (gitPanelPrimary(pushReview.reviewed) !== 'confirm-all')
    throw new Error('Unstaged edits must take priority over pushing ahead commits.')
  await writeFile(join(worktree, 'unstaged.txt'), 'original\n')
  const cleanAhead = await loadCommitReview(context)
  const legacyAhead = await loadCommitReview(legacyContext)
  if (!legacyAhead.historyHead) throw new Error('Clean legacy push review has no HEAD.')
  if (gitPanelPrimary(cleanAhead.reviewed) !== 'push')
    throw new Error('A clean ahead checkout should offer Push changes.')
  await writeFile(join(worktree, 'unstaged.txt'), 'unreviewed change\n')
  git(worktree, 'commit', '--allow-empty', '--only', '-m', 'Moved HEAD after push review')
  const pushedHead = git(worktree, 'rev-parse', 'HEAD')
  await rejects(
    pushReviewedBranch(client, worktree, 'main', pushReview, context.current),
    /commit changed after review/,
  )
  await rejects(
    pushReviewedBranch(legacyContext.client, worktree, 'main', legacyAhead, context.current),
    /commit changed after review/,
  )
  if (git(upstream, 'rev-parse', 'refs/heads/smoke-worktree') !== base)
    throw new Error('A stale push review published the new commit.')
  const readyToPush = await loadCommitReview(context)
  await pushReviewedBranch(client, worktree, 'main', readyToPush, context.current)
  if (
    git(upstream, 'rev-parse', 'refs/heads/smoke-worktree') !== pushedHead ||
    git(worktree, 'diff', '--cached', '--name-only') ||
    await readFile(join(worktree, 'unstaged.txt'), 'utf8') !== 'unreviewed change\n'
  ) throw new Error('Pushing did not preserve the worktree and index while publishing HEAD.')

  const expectedHead = await checkRejectedCommitPush(context, upstream, storage)
  const peer = join(dirname(worktree), 'upstream-writer')
  git(repository, 'clone', '--branch', 'smoke-worktree', upstream, peer)
  git(peer, 'config', 'user.name', 'Goddard Smoke Test')
  git(peer, 'config', 'user.email', 'smoke@example.invalid')
  await writeFile(join(peer, 'upstream.txt'), 'from upstream\n')
  git(peer, 'add', '--', 'upstream.txt')
  git(peer, 'commit', '-m', 'Upstream fixture change')
  git(peer, 'push', 'origin', 'smoke-worktree')
  const fetchUpstream = () => client.request({
    type: 'workspace',
    operation: { type: 'fetchUpstream', cwd: worktree, base: 'smoke-worktree' },
  })
  let invalidated = false
  const unwatch = subscribeWorkspaceInvalidation(client, 'upstream-fixture', () => {
    invalidated = true
  }, worktree)
  try {
    await refreshUpstream(client, worktree, 'smoke-worktree')
  } finally {
    unwatch()
  }
  const draftSync = await readDraftSync({ client, cwd: worktree })
  if (draftSync?.behind !== 1 || draftSync.base !== 'smoke-worktree' ||
    draftSyncScript(draftSync, false) !== 'git -c core.editor=true -c sequence.editor=true pull --rebase')
    throw new Error('Draft sync did not offer a rebase pull for the peer commit.')
  const fetched = await loadCommitReview(context)
  if (
    !invalidated ||
    gitPanelPrimary(fetched.reviewed) !== 'sync' ||
    fetched.reviewed.upstream?.behind !== 1 ||
    git(worktree, 'rev-parse', 'origin/smoke-worktree') !== git(peer, 'rev-parse', 'HEAD') ||
    git(worktree, 'rev-parse', 'HEAD') !== expectedHead ||
    await readFile(join(worktree, 'unstaged.txt'), 'utf8') !== 'unreviewed change\n'
  ) throw new Error('Fetching did not refresh upstream status while preserving the checkout.')

  const syncKey = 'smoke-worktree-sync'
  const sync = (action: Parameters<typeof runGitSync>[3]) =>
    runGitSync(client, worktree, 'main', action, storage, syncKey, context.current)
  git(worktree, 'config', 'rebase.autoStash', 'false')
  await rejects(sync({ kind: 'sync', reviewed: fetched.reviewed }), /unstaged changes/i)
  const refused = storage.getItem(syncKey)
  if (
    !refused || git(worktree, 'rev-parse', 'HEAD') !== expectedHead ||
    await readFile(join(worktree, 'unstaged.txt'), 'utf8') !== 'unreviewed change\n'
  ) throw new Error('A refused sync did not preserve the local changes or recovery record.')
  await sync({ kind: 'abort', record: refused })
  await writeFile(join(worktree, 'unstaged.txt'), 'original\n')
  const clean = await loadCommitReview(context)
  if (
    await sync({ kind: 'sync', reviewed: clean.reviewed }) !== 'Sync completed.' ||
    storage.getItem(syncKey) !== null ||
    git(worktree, 'rev-parse', 'HEAD') !== git(peer, 'rev-parse', 'HEAD') ||
    await readFile(join(worktree, 'upstream.txt'), 'utf8') !== 'from upstream\n'
  ) throw new Error('The clean sync did not fast-forward the worktree and clear recovery state.')

  // Diverge on separate files. Sync branch must publish the rebased
  // commit, not the original pre-pull HEAD, to this disposable remote.
  await writeFile(join(worktree, 'outgoing.txt'), 'outgoing\n')
  git(worktree, 'add', '--', 'outgoing.txt')
  git(worktree, 'commit', '-m', 'Outgoing sync change')
  const beforeSync = git(worktree, 'rev-parse', 'HEAD')
  await writeFile(join(peer, 'incoming.txt'), 'incoming\n')
  git(peer, 'add', '--', 'incoming.txt')
  git(peer, 'commit', '-m', 'Incoming sync change')
  git(peer, 'push', 'origin', 'smoke-worktree')
  const pickerScope = { client, daemon: context.checkout, cwd: worktree, current: context.current }
  const pickerTarget = {
    cwd: worktree, branch: 'smoke-worktree', upstream: 'origin/smoke-worktree', current: true,
  }
  // Leave both branches diverged while the terminal's directory becomes
  // a separate repository between the opening and final identity probes.
  const shell = await mkdtemp(join(worktree, 'terminal-sync-'))
  const parentRoot = await inspectGitRoot(client, shell)
  if (!parentRoot || await realpath(parentRoot) !== await realpath(worktree))
    throw new Error('Terminal sync did not resolve the original worktree.')
  let nested = false
  await rejects(syncCheckout({
    ...pickerScope,
    async verifyRoot() {
      const root = await inspectGitRoot(client, shell)
      if (!nested) {
        git(shell, 'init', '-b', 'main')
        nested = true
      }
      return root === parentRoot
    },
  }, pickerTarget, false, storage), /terminal checkout changed/)
  if (!nested || storage.length || git(worktree, 'rev-parse', 'HEAD') !== beforeSync ||
      git(upstream, 'rev-parse', 'refs/heads/smoke-worktree') !== git(peer, 'rev-parse', 'HEAD'))
    throw new Error('A stale terminal sync changed history or left an attempt pending.')
  await rename(shell, join(data, crypto.randomUUID()))
  console.log('Terminal root change left both sides of the diverged branch untouched.')
  await syncCheckout(pickerScope, pickerTarget, false, storage)
  const published = git(upstream, 'rev-parse', 'refs/heads/smoke-worktree')
  if (published === beforeSync || published !== git(worktree, 'rev-parse', 'HEAD') ||
      git(upstream, 'show', 'smoke-worktree:outgoing.txt') !== 'outgoing\n' ||
      git(upstream, 'show', 'smoke-worktree:incoming.txt') !== 'incoming\n' || storage.length)
    throw new Error('Sync branch did not publish the rebased commit to the selected remote.')
  git(peer, 'pull', '--ff-only')

  await writeFile(stagedPath, 'local branch change\n')
  await mutateFile('stageFile', 'staged.txt')
  git(worktree, 'commit', '-m', 'Local conflicting fixture change')
  const localHead = git(worktree, 'rev-parse', 'HEAD')
  await writeFile(join(peer, 'staged.txt'), 'upstream branch change\n')
  git(peer, 'add', '--', 'staged.txt')
  git(peer, 'commit', '-m', 'Upstream conflicting fixture change')
  git(peer, 'push', 'origin', 'smoke-worktree')
  // The remote advanced before the local tracking ref was refreshed.
  const staleUpstream = await loadCommitReview(context)
  if (gitPanelPrimary(staleUpstream.reviewed) !== 'push')
    throw new Error('The local branch should appear pushable before fetching the competing commit.')
  await rejects(
    pushReviewedBranch(client, worktree, 'main', staleUpstream, context.current),
    /Check the remote before retrying/,
  )
  if (
    git(upstream, 'rev-parse', 'refs/heads/smoke-worktree') !== git(peer, 'rev-parse', 'HEAD') ||
    git(worktree, 'rev-parse', 'HEAD') !== localHead ||
    git(worktree, 'status', '--porcelain')
  ) throw new Error('A rejected push changed the remote, local commit or working tree.')
  const conflictFetch = await fetchUpstream()
  if (conflictFetch.type !== 'workspace' || conflictFetch.result.type !== 'bool' || !conflictFetch.result.value)
    throw new Error('Could not fetch the conflicting upstream fixture commit.')
  const beforeConflict = await loadCommitReview(context)
  if (gitPanelPrimary(beforeConflict.reviewed) !== 'sync')
    throw new Error('Fetching after push rejection should switch the panel to Sync changes.')
  async function stopRebase(closePanel = false) {
    let visible = true
    const panelClient = {
      get connected() { return client.connected },
      request(...args: Parameters<WakuClient['request']>) {
        const pending = client.request(...args)
        if (closePanel && args[0].type === 'workspace' && args[0].operation.type === 'pullUpstream')
          visible = false
        return pending
      },
    } as WakuClient
    const result = await runGitSync(
      panelClient, worktree, 'main', { kind: 'sync', reviewed: beforeConflict.reviewed },
      storage, syncKey, () => visible && context.current(), { canInspectConflict: context.current },
    )
    if (closePanel && visible) throw new Error('The fixture did not close during the pull.')
    const record = storage.getItem(syncKey)
    const details = syncDetails(record)
    if (
      result !== null || !record ||
      !details?.canMerge || details.detail !== 'Conflict during rebase: staged.txt'
    ) throw new Error('One did not record the actual stopped rebase and conflicted file.')
    return record
  }
  async function abortConflict(record: string) {
    if (
      await sync({ kind: 'abort', record }) !== 'Sync aborted.' ||
      storage.getItem(syncKey) !== null ||
      git(worktree, 'rev-parse', 'HEAD') !== localHead ||
      git(worktree, 'branch', '--show-current').trim() !== 'smoke-worktree' ||
      await readFile(stagedPath, 'utf8') !== 'local branch change\n'
    ) throw new Error('Aborting the sync did not restore the original branch and file.')
  }
  await abortConflict(await stopRebase())
  const stopped = await stopRebase(true)
  const merge = await sync({ kind: 'merge', record: stopped })
  const mergeRecord = storage.getItem(syncKey)
  const mergeDetails = syncDetails(mergeRecord)
  if (
    merge !== null || !mergeRecord || mergeRecord === stopped ||
    !mergeDetails || mergeDetails.canMerge || mergeDetails.detail !== 'Conflict during merge: staged.txt' ||
    git(worktree, 'branch', '--show-current').trim() !== 'smoke-worktree'
  ) throw new Error('Retrying as a merge did not replace the stopped rebase with a merge conflict.')
  await rejects(sync({ kind: 'abort', record: stopped }), /selected checkout or pending sync changed/)
  await abortConflict(mergeRecord)

  await syncCheckout(pickerScope, pickerTarget, false, storage)
  const pickerRebase = pickerConflict(pickerScope, worktree, storage)
  if (!pickerRebase?.canMerge) throw new Error('Missing picker rebase recovery.')
  await syncCheckout(pickerScope, pickerTarget, true, storage, {
    kind: 'merge', record: pickerRebase.record,
  })
  const pickerMerge = pickerConflict(pickerScope, worktree, storage)
  if (pickerMerge?.conflict.in_progress !== 'merge') throw new Error('Missing picker merge recovery.')
  let registrations = 0
  const interruptedRegistration = {
    async request(command: Parameters<WakuClient['request']>[0]) {
      const reply = await client.request(command)
      if (command.type === 'saveTaskState' && reply.type === 'taskStateSaved') {
        registrations++
        throw new Error('Dropped worktree registration reply.')
      }
      return reply
    },
  } as unknown as WakuClient
  const project = await addProject(interruptedRegistration, worktree, true, context.current)
  if (registrations !== 1 || project.path !== worktree || !project.temporary)
    throw new Error('Worktree registration did not recover the original temporary project.')
  console.log('Recovered one temporary worktree registration after reply loss.')
  const draft = composerDraftTarget({ id: project.id }, project.id)
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  drafts.edit(draft, 'Worktree notes')
  for (let attempt = 0; attempt < 2; attempt++) {
    await rejects(preparePickerResolution(pickerMerge, storage, async (prompt, _current, recheck) => {
      await saveResolutionDraft(drafts, draft, prompt, recheck)
      throw new Error('Navigation interrupted')
    }, 'ja'), /Navigation interrupted/)
    const text = drafts.status === 'disabled' ? drafts.drafts[draft.id]?.draft.text
      : (await loadComposerDrafts(client)).new_sessions?.[project.id]?.text
    if (!text?.startsWith('Worktree notes\n\n') || text.split('マージを完了してください').length !== 2)
      throw new Error('Picker recovery lost notes or duplicated the resolution prompt.')
  }
  drafts.setClient(null)
  await syncCheckout(pickerScope, pickerTarget, true, storage, {
    kind: 'abort', record: pickerMerge.record,
  })
  if (storage.length || git(worktree, 'rev-parse', 'HEAD') !== localHead ||
      git(worktree, 'status', '--porcelain') ||
      git(upstream, 'rev-parse', 'refs/heads/smoke-worktree') !== git(peer, 'rev-parse', 'HEAD'))
    throw new Error('Picker recovery failed to restore the checkout or changed the remote.')

  const ignoredPath = 'local output.log'
  await writeFile(join(worktree, ignoredPath), 'generated fixture output\n')
  const beforeIgnore = await loadCommitReview(context)
  if (!beforeIgnore.reviewed.unstaged.some((file) => file.path === ignoredPath && file.untracked))
    throw new Error('The untracked file did not appear before ignoring it.')
  await mutateFile('ignoreFile', ignoredPath)
  const ignored = await loadCommitReview(context)
  if (
    ignored.reviewed.unstaged.some((file) => file.path === ignoredPath) ||
    git(worktree, 'check-ignore', '--', ignoredPath).trim() !== ignoredPath ||
    await readFile(join(worktree, ignoredPath), 'utf8') !== 'generated fixture output\n' ||
    existsSync(join(repository, '.gitignore'))
  ) throw new Error('Ignoring the file did not preserve it or isolate the rule to the worktree.')
  await writeFile(stagedPath, 'commit all index\n')
  await mutateFile('stageFile', 'staged.txt')
  await writeFile(join(worktree, 'unstaged.txt'), 'commit all working copy\n')
  const stale = await loadCommitReview(context)
  const newPath = 'untracked fixture.txt'
  await writeFile(join(worktree, newPath), 'commit all untracked\n')
  await rejects(
    runCommitAction(context, stale, 'commit', 'Stale commit all', true, storage),
    /The checkout changed after review|Files changed since review/,
  )
  if (git(worktree, 'rev-parse', 'HEAD') !== localHead || storage.length)
    throw new Error('Rejecting commit all advanced HEAD or left a pending receipt.')

  const all = await loadCommitReview(context)
  const workingPatch = { data: await readWorkspaceReview(client, worktree, 'unstaged') }
  const workingPath = join(worktree, 'unstaged.txt')
  await writeFile(workingPath, 'commit all working edit\n')
  const edited = await loadCommitReview(context)
  if (JSON.stringify(edited.reviewed.unstaged) !== JSON.stringify(all.reviewed.unstaged))
    throw new Error('The edited fixture unexpectedly changed the Git status projection.')
  await rejects(
    verifyReviewedPatch(client, worktree, workingPatch, true, true),
    /Files changed since review/,
  )
  await rejects(
    runCommitAction(context, all, 'commit', 'Same-count working edit', true, storage),
    /Files changed since review/,
  )
  if (git(worktree, 'rev-parse', 'HEAD') !== localHead || storage.length)
    throw new Error('A same-count edit advanced HEAD or left a pending commit receipt.')
  await writeFile(workingPath, 'commit all working copy\n')
  await verifyReviewedPatch(client, worktree, workingPatch, true, true)
  await runCommitAction(context, all, 'commit', 'Commit all fixture changes', true, storage)
  if (
    git(worktree, 'show', 'HEAD:staged.txt') !== 'commit all index\n' ||
    git(worktree, 'show', 'HEAD:unstaged.txt') !== 'commit all working copy\n' ||
    git(worktree, 'show', 'HEAD:' + newPath) !== 'commit all untracked\n' ||
    git(worktree, 'ls-files', '--', ignoredPath) ||
    await readFile(join(worktree, ignoredPath), 'utf8') !== 'generated fixture output\n' ||
    git(worktree, 'status', '--porcelain') ||
    git(repository, 'rev-parse', 'HEAD') !== base ||
    storage.length
  ) throw new Error('Commit all did not preserve the ignored file or isolate the commit to the worktree.')

  // Replay a stale receipt against a later commit on the same branch.
  const staleReceipt = fixtureStorage()
  staleReceipt.setItem('goddard.one.pending-sync:' + pickerMerge.checkout, pickerMerge.record)
  await rejects(preparePickerResolution(pickerMerge, staleReceipt, async () => {
    throw new Error('Stale merge reached the draft.')
  }), /no longer matches/)
  await rejects(syncCheckout(pickerScope, pickerTarget, true, staleReceipt, {
    kind: 'abort', record: pickerMerge.record,
  }), /no longer matches/)
  if (pickerConflict(pickerScope, worktree, staleReceipt)?.record !== pickerMerge.record)
    throw new Error('Stale recovery consumed the original conflict.')
  console.log('Bundled daemon rejected stale merge recovery after a same-branch commit.')

}

async function checkLostBaseSync(daemon: ReturnType<typeof makeDaemon>, client: WakuClient) {
  const repo = join(data, 'base-sync')
  const remote = join(data, 'base-sync.git')
  const peer = join(data, 'base-peer')
  const task = join(data, 'base-task')
  await createRepository(repo)
  git(repo, 'init', '--bare', '-b', 'main', remote)
  git(repo, 'remote', 'add', 'origin', remote)
  git(repo, 'push', '-u', 'origin', 'main')
  git(repo, 'worktree', 'add', '-b', 'task', task, 'main')
  const taskHead = git(task, 'rev-parse', 'HEAD')
  await initRepository(peer)
  git(peer, 'pull', remote, 'main')
  await writeFile(join(peer, 'staged.txt'), 'upstream change\n')
  git(peer, 'commit', '-am', 'Peer commit')
  git(peer, 'push', remote, 'main')
  const upstream = git(peer, 'rev-parse', 'HEAD')
  await writeFile(join(repo, 'unstaged.txt'), 'base change\n')
  git(repo, 'commit', '-am', 'Local base commit')
  const cwd = await realpath(task)
  const checkout = JSON.stringify(['local', await realpath(repo)])
  const storage = fixtureStorage()
  const key = 'goddard.one.pending-sync:' + checkout
  const current = () => true
  const link = await connect(daemon)
  const interrupted = {
    get connected() { return link.connected },
    subscribeConnectionState: link.subscribeConnectionState.bind(link),
    async request(...args: Parameters<WakuClient['request']>) {
      const reply = await link.request(...args)
      if (args[0].type === 'workspace' && args[0].operation.type === 'syncBase') {
        link.disconnect()
        throw new Error('Dropped the completed sync reply.')
      }
      return reply
    },
  } as WakuClient
  const failure = await pushLandedBase(interrupted, cwd, 'main', 'origin/main', current)
    .catch(error => error)
  if (!(failure instanceof BasePushFailure) || failure.kind !== 'rejected')
    throw new Error('The peer commit did not trigger rejected base push recovery.')
  const scope = { daemon: 'local', cwd, current }
  await rejects(
    retryBasePush({ ...scope, client: interrupted }, failure, false, storage),
    /Could not confirm the sync/,
  )
  const receipt = storage.getItem(key)
  const rebased = git(repo, 'rev-parse', 'HEAD')
  if (!receipt || syncDetails(receipt)?.picker !== cwd || link.connected ||
      git(repo, 'rev-parse', 'HEAD^') !== upstream || git(remote, 'rev-parse', 'main') !== upstream ||
      git(task, 'rev-parse', 'HEAD') !== taskHead || git(repo, 'status', '--porcelain'))
    throw new Error('Lost sync reply did not preserve the rebased checkout for review.')

  // Reopen the same checkout over an independent connection, then acknowledge
  // only the attempt whose result was checked above.
  const retry = () => retryBasePush(
    { ...scope, client },
    new BasePushFailure('sync', client, cwd, failure.base, failure.upstream, failure.message),
    false, storage,
  )
  await rejects(retry(), /needs attention/)
  await rejects(
    pushLandedBase(client, cwd, 'main', 'origin/main', current, undefined, {
      storage, origin: JSON.stringify(['local', cwd]),
    }),
    /base sync needs attention/,
  )
  if (git(remote, 'rev-parse', 'main') !== upstream)
    throw new Error('Reopening an unconfirmed sync published the base before review.')
  const reopened = { ...scope, client }
  const [target] = includeStoppedTargets(reopened, [], storage)
  if (!target || target.review !== receipt) throw new Error('The sync picker lost the base review.')
  const review = await reviewBaseSync(reopened, target, storage)
  if (review.head !== rebased.trim() || storage.getItem(key) !== receipt)
    throw new Error('The picker did not retain the attempt while displaying the rebased commit.')
  await reviewBaseSync(reopened, target, storage, review)
  if (git(remote, 'rev-parse', 'main') !== upstream)
    throw new Error('Acknowledging the base sync pushed without a separate request.')
  await retry()
  if (storage.getItem(key) !== null || git(remote, 'rev-parse', 'main') !== rebased ||
      git(repo, 'rev-parse', 'HEAD') !== rebased || git(task, 'rev-parse', 'HEAD') !== taskHead)
    throw new Error('Reviewed sync recovery did not publish just the rebased base branch.')
  console.log('Bundled daemon preserved a sibling base rebase across a lost reply and pushed only after review.')
}

async function checkAutomations(daemon: ReturnType<typeof makeDaemon>, home: string) {
  const writer = await connect(daemon)
  const client = await connect(daemon, true)
  let host: AutomationHost | undefined
  let failed = false
  const current = () => host
  const stop = watchAutomations({ key: 'local', identity: {}, client }, document => {
    host = document ?? undefined
  }, () => { failed = true })
  async function waitFor(count: number, name?: string) {
    const deadline = Date.now() + 5000
    while (current()?.state.automations.length !== count ||
        (name && current()?.state.automations[0]?.name !== name)) {
      if (failed || Date.now() >= deadline) throw new Error('Missing automation document.')
      await Bun.sleep(15)
    }
    return current()!
  }
  try {
    await waitFor(0)
    const draft = automationDraft('codex', home)
    const form = validateAutomation({
      ...draft, name: 'Paused fixture', prompt: 'Do not dispatch', enabled: false,
      preset: 'weekly', time: '09:05', timezone: 'UTC', graceMinutes: '15',
    }, null, 'en')
    if ('error' in form) throw new Error(form.error)
    const saved = await writer.request({ type: 'upsertAutomation', input: form.input })
    const original = scheduleRows([await waitFor(1)], 'paused')[0]
    if (saved.type !== 'automation' || !original || original.automation.id !== saved.automation.id)
      throw new Error('The second client missed a new paused automation.')
    client.disconnect()
    if (current()) throw new Error('Disconnected automation owner remained actionable.')
    await client.connect()
    const restored = scheduleRows([await waitFor(1)], 'paused')[0]
    if (!restored || restored.automation.id !== original.automation.id || restored.automation.enabled)
      throw new Error('Reconnection lost the paused schedule.')
    if (restored.host.state.runs.length) throw new Error('A paused automation produced a run.')
    const edit = automationDraft('claude', null, restored.automation)
    if (edit.provider !== 'codex' || edit.preset !== 'weekly' || edit.dayOfWeek !== 5 ||
        edit.time !== '09:05' || edit.timezone !== 'UTC' || edit.graceMinutes !== '15' ||
        !restored.automation.nextRunAt || restored.automation.webhookSecret !== null)
      throw new Error('The paused schedule did not round-trip through the editor.')
    const revised = validateAutomation({ ...edit, name: 'Edited fixture' }, restored.automation.id, 'en')
    if ('error' in revised) throw new Error(revised.error)
    await saveAutomation(restored.host, restored.automation, revised.input, current(), 'en')
    const changed = await waitFor(1, 'Edited fixture')
    const stale = await saveAutomation(restored.host, restored.automation,
      { ...revised.input, name: 'Stale fixture' }, changed, 'en').then(() => false, () => true)
    const peer = await writer.request({ type: 'getAutomations' })
    if (!stale || peer.type !== 'automations' || peer.state.automations[0]?.name !== 'Edited fixture' ||
        peer.state.automations[0]?.enabled || peer.state.runs.length)
      throw new Error('A stale form replaced a newer schedule or dispatched a run.')
    const removed = await changeAutomation(scheduleRows([changed], '')[0]!, 'remove', current, 'en')
    if (removed.type !== 'ack' || (await waitFor(0)).state.runs.length)
      throw new Error('Automation removal did not settle cleanly.')
    console.log('Automation seed, peer broadcast, reconnect, edit, stale form rejection and removal passed without dispatch.')
  } finally {
    stop()
    writer.disconnect()
    client.disconnect()
  }
}

// Lose the admission reply, let the original daemon finish, then reconnect
// the same desktop client to an empty in-memory queue on a new loopback port.
async function checkExpiredLanding(project: Project) {
  const directory = join(data, 'landing-restart')
  await mkdir(directory)
  const repo = join(directory, 'base')
  await createRepository(repo)
  const branch = 'restart-landing'
  const path = join(directory, 'checkout')
  git(repo, 'worktree', 'add', '-b', branch, path, 'main')
  const cwd = await realpath(path)
  await writeFile(join(cwd, 'change.txt'), 'land once\n')
  git(cwd, 'add', '--', 'change.txt')
  git(cwd, 'commit', '-m', 'Land exactly once')
  const head = git(cwd, 'rev-parse', 'HEAD')
  const { task } = prepareNewTask(newTask(project.id), branch)
  task.workspace = { kind: 'worktree', path: cwd, name: branch, branch, baseBranch: 'main' }
  task.status = 'idle'
  task.turns = task.turns.map(turn => ({ ...turn, status: 'completed' }))

  let daemon = makeDaemon(directory)
  let endpoint = await daemon.start()
  const client = new WakuClient({
    address: endpoint.address, token,
    webSocketFactory: () => new WebSocket(daemonUrl(endpoint.address)),
  })
  clients.add(client)
  await client.connect()
  const saved = await client.request({
    type: 'saveTaskState', projects: [{ ...project, path: repo }], sessions: [task],
    liveSessionIds: [task.id], sessionTails: [],
  })
  if (saved.type !== 'taskStateSaved') throw new Error('Could not save the restart fixture.')
  const observer = await connect(daemon)
  const request = client.request.bind(client)
  let admissions = 0
  let admitted = ''
  client.request = async (...args) => {
    const command = args[0]
    if (command.type !== 'workspace' || command.operation.type !== 'startLanding')
      return request(...args)
    admissions++
    const reply = await request(...args)
    if (reply.type !== 'workspace' || reply.result.type !== 'landingJob' || !reply.result.job)
      throw new Error('Landing was not admitted.')
    admitted = reply.result.job.id
    client.disconnect()
    throw new Error('Dropped landing admission.')
  }
  const store = landingStore(client)
  let receipts = 0
  await rejects(store.land(task.id, cwd, 'main', 'rebase', () => { receipts++ }))
  if (!admitted || store.get(task.id, cwd).phase !== 'unavailable')
    throw new Error('Lost admission did not leave a pending status check.')
  const deadline = Date.now() + 15000
  for (;;) {
    const reply = await observer.request({
      type: 'workspace', operation: { type: 'landingJob', id: admitted },
    })
    if (reply.type !== 'workspace' || reply.result.type !== 'landingJob' || !reply.result.job)
      throw new Error('The original daemon lost its admitted job.')
    const job = reply.result.job
    if (job.state === 'finished') {
      if (job.result?.type !== 'land' || !('landed' in job.result.outcome))
        throw new Error('The original landing did not finish successfully.')
      break
    }
    if (Date.now() >= deadline) throw new Error('Timed out waiting for the original landing.')
    await Bun.sleep(25)
  }
  if (git(repo, 'rev-parse', 'HEAD') !== head) throw new Error('Landing did not advance main.')
  observer.disconnect()
  await daemon.stop()
  daemon = makeDaemon(directory)
  endpoint = await daemon.start()
  await client.connect()
  await store.retryStatus(task.id, cwd)
  if (store.get(task.id, cwd).phase !== 'unavailable')
    throw new Error('Reconnecting silently cleared an unknown landing result.')
  await store.retryStatus(task.id, cwd, { inspectCheckout: true })
  const view = store.get(task.id, cwd)
  if (view.phase !== 'known' || !view.expired || view.job || admissions !== 1 || receipts)
    throw new Error('Refresh did not recover the idle checkout with an unknown result.')
  if (git(repo, 'rev-parse', 'HEAD') !== head || git(cwd, 'rev-parse', 'HEAD') !== head ||
      git(repo, 'status', '--porcelain') || git(cwd, 'status', '--porcelain'))
    throw new Error('Status recovery changed one of the checkouts.')
  client.disconnect()
  await daemon.stop()
}

async function checkLandingFollowUp(client: WakuClient, project: Project) {
  const repo = project.path
  const upstream = join(data, 'upstream.git')
  const cwd = join(data, 'land-and-push')
  const branch = 'smoke-land'
  git(repo, 'push', '-u', 'origin', 'main')
  const original = git(repo, 'rev-parse', 'HEAD')
  git(repo, 'worktree', 'add', '-b', branch, cwd, 'main')
  await writeFile(join(cwd, 'landed.txt'), 'landed from One\n')
  git(cwd, 'add', '--', 'landed.txt')
  git(cwd, 'commit', '-m', 'Land and push fixture')
  const { task } = prepareNewTask(newTask(project.id), branch)
  task.workspace = { kind: 'worktree', path: cwd, name: branch, branch, baseBranch: 'main' }
  task.status = 'idle'
  task.turns = task.turns.map(turn => ({ ...turn, status: 'completed' }))
  const saved = await client.request({
    type: 'saveTaskState', projects: [project], sessions: [task], liveSessionIds: [task.id], sessionTails: [],
  })
  if (saved.type !== 'taskStateSaved') throw new Error('Could not save the landing fixture.')
  const current = () => client.connected
  const warnings: string[] = []
  let refreshed = false
  const unsubscribe = subscribeWorkspaceInvalidation(client, 'base-view', () => {
    refreshed = true
  }, await realpath(repo))
  let conflict: boolean
  let receiptSaved = false
  try {
    conflict = await landTask(client, task, 'local', fixtureStorage(), current,
      () => { receiptSaved = true }, warning => warnings.push(warning), undefined, undefined, 'ja')
    const deadline = Date.now() + 5000
    while ((!refreshed || !receiptSaved) && Date.now() < deadline) await Bun.sleep(20)
    if (!refreshed) throw new Error('Landing did not refresh the checked out base branch.')
    const hydrated = await client.request({ type: 'hydrateSession', sessionId: task.id })
    const landed = hydrated.type === 'session' && hydrated.session?.messages.filter(
      row => row.notice?.type === 'landed')
    if (!landed || landed.length !== 1 || landed[0].content !== 'main に取り込みました')
      throw new Error('Expected one Japanese landing receipt in the saved transcript.')
  } finally {
    unsubscribe()
  }
  const slot = landingFollowUp(client)
  const offer = slot.offer && { ...slot.offer }
  if (conflict || !offer || offer.phase !== 'push' || offer.base !== 'main' || !matchesFollowUp(task, offer) ||
      git(repo, 'show', 'main:landed.txt') !== 'landed from One\n' ||
      git(upstream, 'rev-parse', 'refs/heads/main') !== original)
    throw new Error('Landing did not offer a separate push for the newly updated base.')
  const counts: Array<number | null> = []
  const stopReceipt = watchLandedStatus(client, task.id, cwd, offer.base, state => {
    if (state) counts.push(state.ahead)
  })
  async function waitForReceipt(ahead: number) {
    const deadline = Date.now() + 5000
    while (counts.at(-1) !== ahead && Date.now() < deadline) await Bun.sleep(20)
    if (counts.at(-1) !== ahead) throw new Error('Landed card did not reflect the base push state.')
  }
  try {
    await waitForReceipt(1)
    await pushWorkspaceBranch(client, task, cwd, current, offer)
    await waitForReceipt(0)
  } finally {
    stopReceipt()
  }
  const archive = slot.offer && { ...slot.offer }
  if (!archive || archive.phase !== 'archive' || archive.id !== offer.id ||
      git(upstream, 'rev-parse', 'refs/heads/main') !== git(repo, 'rev-parse', 'main'))
    throw new Error('The confirmed base push did not offer Archive on its original task.')
  let generation = 0
  const context: ArchiveContext = {
    client, clientId: crypto.randomUUID(), generation: () => ++generation, current,
    async confirm() { return true },
  }
  const catalog = await client.request({ type: 'loadTaskState' })
  const selected = catalog.type === 'taskState' && catalog.sessions.find(row => row.id === task.id)
  if (!selected || !matchesFollowUp(selected, archive)) throw new Error('Lost the landed task.')
  let pending: ReturnType<typeof archiveTask> | undefined
  acceptArchive(client, archive, () => {
    pending = archiveTask(context, selected)
    return true
  })
  const receipt = await pending
  if (receipt?.archived_at == null || slot.offer || warnings.length)
    throw new Error('Archive did not consume the landing offer cleanly.')
  const restored = await undoTaskArchive(context, receipt)
  if (restored.archived_at != null || slot.offer)
    throw new Error('Undoing archive replayed a landing suggestion.')
}

async function checkArchiveRestoration(client: WakuClient, project: Project, directory: string) {
  for (const name of ['snapshot-archive', 'clean-archive', 'lost-archive-reply']) {
    const clean = name === 'clean-archive'
    const path = join(await realpath(directory), name)
    git(project.path, 'worktree', 'add', '-b', name, path, 'main')
    const tracked = join(path, 'staged.txt')
    const untracked = join(path, 'not-committed.txt')
    await writeFile(tracked, 'committed work\n')
    git(path, 'add', 'staged.txt')
    git(path, 'commit', '-m', 'Keep this work')
    await writeFile(tracked, 'edited work\n')
    await writeFile(untracked, 'untracked work\n')
    const { task } = prepareNewTask(newTask(project.id), name)
    task.workspace = { kind: 'worktree', path, branch: name, name, baseBranch: 'main' }
    task.status = 'idle'
    task.turns = task.turns.map(turn => ({ ...turn, status: 'completed' }))
    const saved = await client.request({
      type: 'saveTaskState', projects: [], sessions: [task], liveSessionIds: [task.id], sessionTails: [],
    })
    if (saved.type !== 'taskStateSaved') throw new Error('Could not seed archive fixture.')
    const catalog = await client.request({ type: 'loadTaskState' })
    const selected = catalog.type === 'taskState' && catalog.sessions.find(row => row.id === task.id)
    if (!selected) throw new Error('The archive fixture task is missing.')
    let generation = 0
    let committedOnly = false
    const context: ArchiveContext = {
      client, clientId: crypto.randomUUID(), generation: () => ++generation, current: () => client.connected,
      committedOnly: () => { committedOnly = true },
      async confirm(warning) {
        if (!warning.canClean || !warning.preview.files.some(file => file.path === 'not-committed.txt'))
          throw new Error('The archive preview missed uncommitted fixture work.')
        return clean ? 'clean' : true
      },
    }
    const receipt = await archiveTask(context, selected)
    if (!receipt || committedOnly !== clean)
      throw new Error('The archive action did not preserve the selected snapshot mode.')
    const storage = fixtureStorage()
    const guard = {
      git: { daemon: 'local', storage, rewindScope: 'fixture' },
      projectPath: project.path, committedOnly, current: context.current,
      held: () => false, checkpoint: async () => {},
    }
    if (!clean) {
      const checkout = JSON.stringify([guard.git.daemon, path])
      const release = beginGitOperation(checkout)
      if (!release) throw new Error('Fixture checkout already busy.')
      try {
        if (await cleanupArchivedWorkspace(client, receipt, guard) || !existsSync(untracked))
          throw new Error('Cleanup removed a checkout during a Git operation.')
      } finally {
        release()
      }
      const key = 'goddard.one.pending-commit:' + checkout
      storage.setItem(key, 'pending')
      if (await cleanupArchivedWorkspace(client, receipt, guard) || !existsSync(untracked))
        throw new Error('Cleanup removed a checkout awaiting commit recovery.')
      storage.removeItem(key)
    }
    const removed = await cleanupArchivedWorkspace(client, receipt, guard)
    if (!removed || existsSync(path)) throw new Error('The fixture checkout was not archived.')
    const archive = 'refs/waku/session-' + task.id + '-archive'
    const lost = name === 'lost-archive-reply'
    if (lost) {
      const droppingClient = {
        get connected() { return client.connected },
        async request(...args: Parameters<WakuClient['request']>) {
          const response = await client.request(...args)
          const [command] = args
          if (command.type === 'applySidebarIntent' && command.intent.edit.type === 'task' &&
              command.intent.edit.edit.type === 'archive')
            throw new Error('Lost unarchive acknowledgement')
          return response
        },
      } as WakuClient
      await rejects(undoTaskArchive({ ...context, client: droppingClient }, receipt), /Lost unarchive/)
    } else {
      await undoTaskArchive(context, receipt)
    }
    const refreshed = await client.request({ type: 'loadTaskState' })
    const restored = refreshed.type === 'taskState' && refreshed.sessions.find(row => row.id === task.id)
    const ref = await client.request({
      type: 'workspace', operation: { type: 'hasRef', cwd: project.path, git_ref: archive },
    })
    if (ref.type !== 'workspace' || ref.result.type !== 'bool' || ref.result.value !== lost)
      throw new Error('Archive snapshot retention did not match the unarchive acknowledgement.')
    if (!restored || restored.archived_at != null || existsSync(untracked) !== !clean ||
        await readFile(tracked, 'utf8') !== (clean ? 'committed work\n' : 'edited work\n') ||
        (!clean && await readFile(untracked, 'utf8') !== 'untracked work\n'))
      throw new Error('Unarchiving did not restore the selected version of the worktree.')
  }
}

async function checkBaseChange(
  client: WakuClient,
  repository: string,
  project: Project,
  existingTask: AgentSession,
  reconnect: () => Promise<WakuClient>,
  directory: string,
) {
  await checkArchiveRestoration(client, project, directory)
  const destination = 'smoke-new-base'
  const branch = 'smoke-base-change'
  const baseCheckout = join(directory, 'new-base')
  const worktree = join(directory, 'base-change')
  git(repository, 'worktree', 'add', '-b', destination, baseCheckout, 'main')
  await writeFile(join(baseCheckout, 'base.txt'), 'new base content\n')
  git(baseCheckout, 'add', '--', 'base.txt')
  git(baseCheckout, 'commit', '-m', 'New base fixture')
  git(repository, 'worktree', 'add', '-b', branch, worktree, 'main')
  await writeFile(join(worktree, 'topic.txt'), 'task change\n')
  git(worktree, 'add', '--', 'topic.txt')
  git(worktree, 'commit', '-m', 'Task change fixture')

  const linked = ['Base-change owner', 'Linked task'].map((title) => ({
    ...prepareNewTask(newTask(project.id), title).task,
    title,
    status: 'failed' as const,
    workspace: { kind: 'worktree' as const, path: worktree, name: branch, branch, baseBranch: 'main' },
  }))
  const queuedPath = join(directory, 'queued-landing')
  const queuedBranch = 'smoke-queued-landing'
  git(repository, 'worktree', 'add', '-b', queuedBranch, queuedPath, 'main')
  git(queuedPath, 'commit', '--allow-empty', '-m', 'Must stay on the queued branch')
  const queued: AgentSession = {
    ...prepareNewTask(newTask(project.id), 'Queued landing').task,
    status: 'failed',
    workspace: {
      kind: 'worktree', path: queuedPath, name: queuedBranch, branch: queuedBranch, baseBranch: 'main',
    },
  }
  const [owner, peer] = linked
  if (!owner || !peer) throw new Error('Could not build the linked-task fixture.')
  const current = await client.request({ type: 'hydrateSession', sessionId: existingTask.id })
  if (current.type !== 'session' || !current.session)
    throw new Error('Could not preserve the existing fixture task.')
  const seed = await client.request({
    type: 'saveTaskState',
    projects: [project],
    sessions: [current.session, ...linked, queued],
    liveSessionIds: [current.session.id, owner.id, peer.id, queued.id],
    sessionTails: [],
  })
  if (seed.type !== 'taskStateSaved') throw new Error('Could not seed the base-change fixture.')

  const target = { taskId: owner.id, branch, original: 'main', destination }
  const storage = fixtureStorage()
  let saves = 0
  const interrupted = {
    get connected() { return client.connected },
    request(...args: Parameters<WakuClient['request']>) {
      if (args[0].type === 'applySidebarIntent' && ++saves === 2)
        return Promise.reject(new Error('Fixture interrupted the second task metadata save.'))
      return client.request(...args)
    },
  } as WakuClient
  await rejects(
    runGitSync(interrupted, worktree, 'main', { kind: 'base', target }, storage, branch, () => true),
    /Git completed but task metadata may be stale/,
  )
  const receipt = storage.getItem(branch)
  const details = syncDetails(receipt)
  const rebasedHead = git(worktree, 'rev-parse', 'HEAD')
  const upstreamHead = git(baseCheckout, 'rev-parse', 'HEAD')
  const rebasedParent = git(worktree, 'rev-parse', 'HEAD^')
  const partial = await client.request({ type: 'loadTaskState' })
  if (
    !receipt || !details?.completed || !details.canSave || saves !== 2 ||
    partial.type !== 'taskState' ||
    partial.sessions.filter((task) =>
      linked.some((row) => row.id === task.id) &&
      task.workspace?.kind === 'worktree' && task.workspace.baseBranch === destination
    ).length !== 1 ||
    rebasedParent !== upstreamHead ||
    await readFile(join(worktree, 'topic.txt'), 'utf8') !== 'task change\n'
  ) throw new Error('The interrupted base change did not preserve the completed Git result and partial metadata.')

  await runGitSync(client, worktree, 'main', { kind: 'save', record: receipt }, storage, branch, () => true)
  const saved = await client.request({ type: 'loadTaskState' })
  if (
    storage.getItem(branch) !== null || git(worktree, 'rev-parse', 'HEAD') !== rebasedHead ||
    saved.type !== 'taskState' ||
    !linked.every((row) => saved.sessions.some((task) =>
      task.id === row.id && task.workspace?.kind === 'worktree' &&
      task.workspace.path === worktree && task.workspace.baseBranch === destination
    )) ||
    !saved.sessions.some((task) => task.id === existingTask.id && task.workspace?.kind === current.session?.workspace?.kind)
  ) throw new Error('Retrying metadata did not finish only the linked tasks without rebasing again.')

  const savedOwner = saved.sessions.find((task) => task.id === owner.id)
  if (savedOwner?.workspace?.kind !== 'worktree')
    throw new Error('The repaired owner is no longer a worktree task.')
  function saveCheckoutMetadata(
    session: AgentSession,
    workspace: NonNullable<AgentSession['workspace']>,
  ) {
    const edit = {
      type: 'workspace' as const,
      workspace: session.workspace!,
      moved_from: session.workspace_moved_from ?? null,
    }
    return client.request({
      type: 'applySidebarIntent',
      intent: {
        client_id: crypto.randomUUID(),
        generation: 1,
        operation_id: crypto.randomUUID(),
        expected_revision: session.metadata_revision ?? 0,
        expected: { type: 'task', id: session.id, edit },
        edit: { type: 'task', id: session.id, edit: { ...edit, workspace } },
      },
    })
  }
  const denied = await saveCheckoutMetadata(
    savedOwner, { ...savedOwner.workspace, path: baseCheckout, baseBranch: 'main' },
  )
  if (denied.type !== 'sidebarIntent' || denied.result.type !== 'blocked')
    throw new Error('A worktree base edit was able to move the task to a different checkout.')

  const newBranch = 'smoke-checkout-branch'
  const switched = await client.request({
    type: 'workspace',
    operation: { type: 'checkoutBranch', cwd: worktree, branch: newBranch, create: true },
  })
  if (switched.type !== 'workspace' || switched.result.type !== 'branchChanged' ||
      switched.result.snapshot.current !== newBranch)
    throw new Error('The daemon did not create and check out the intended branch.')
  const recorded = await saveCheckoutMetadata(savedOwner, { ...savedOwner.workspace, branch: newBranch })
  if (
    recorded.type !== 'sidebarIntent' || recorded.result.type !== 'task' ||
    recorded.result.session.workspace?.kind !== 'worktree' ||
    recorded.result.session.workspace.branch !== newBranch ||
    recorded.result.session.workspace.baseBranch !== destination ||
    git(worktree, 'rev-parse', 'HEAD') !== rebasedHead
  ) throw new Error('The branch picker could not record the new branch on the existing worktree.')

  const detach = await saveCheckoutMetadata(recorded.result.session, {
    ...recorded.result.session.workspace, branch: null, baseBranch: 'main',
  })
  if (detach.type !== 'sidebarIntent' || detach.result.type !== 'blocked')
    throw new Error('A started task accepted a draft-only branch and base reset.')

  // A conflicting change of base handed to chat must update both linked
  // tasks without moving Git out of its stopped rebase.
  const conflictBase = 'smoke-conflicting-base'
  git(baseCheckout, 'checkout', '-b', conflictBase)
  await writeFile(join(baseCheckout, 'topic.txt'), 'competing base change\n')
  git(baseCheckout, 'add', '--', 'topic.txt')
  git(baseCheckout, 'commit', '-m', 'Create a conflicting base')
  const conflictTarget = {
    taskId: owner.id, branch: newBranch, original: destination, destination: conflictBase,
  }
  const conflict = await runGitSync(
    client, worktree, destination, { kind: 'base', target: conflictTarget },
    storage, branch, () => true,
  )
  const stopped = storage.getItem(branch)
  if (conflict !== null || !stopped || !syncDetails(stopped)?.canMerge)
    throw new Error('The base change did not stop on the conflicting task file.')
  const stoppedHead = git(worktree, 'rev-parse', 'HEAD')
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  const prepare = (prompt: string) => saveResolutionDraft(drafts, owner, prompt)
  saves = 0
  await rejects(
    resolveSyncInChat(interrupted, worktree, storage, branch, stopped, () => true, prepare),
    /interrupted the second task metadata save/,
  )
  const recovery = storage.getItem(branch)
  if (!recovery || !syncDetails(recovery)?.resolvingBase || drafts.drafts[owner.id]?.draft.text)
    throw new Error('Partial metadata updates must keep recovery available before drafting.')
  await resolveSyncInChat(client, worktree, storage, branch, recovery, () => true, prepare, 'zh-CN')
  const draft = (await loadComposerDrafts(client)).sessions?.[owner.id]?.text ?? ''
  drafts.setClient(null)
  const handedOff = await client.request({ type: 'loadTaskState' })
  if (
    storage.getItem(branch) !== null || !draft.includes('此工作区变基到 `' + conflictBase + '`') ||
    !draft.includes('git rebase --continue') || handedOff.type !== 'taskState' ||
    !linked.every((row) => handedOff.sessions.some((task) =>
      task.id === row.id && task.workspace?.kind === 'worktree' &&
      task.workspace.path === worktree && task.workspace.baseBranch === conflictBase
    )) ||
    git(worktree, 'rev-parse', 'HEAD') !== stoppedHead ||
    git(worktree, 'diff', '--name-only', '--diff-filter=U').trim() !== 'topic.txt'
  ) throw new Error('Chat handoff did not preserve the conflict and update both linked tasks.')

  // Land the same divergent branches through the real daemon queue. A merge
  // retry must replace the old rebase job without moving either branch.
  git(worktree, 'rebase', '--abort')
  const baseHead = git(baseCheckout, 'rev-parse', 'HEAD')
  const queue = landingStore(client)
  const submit = (base: string, strategy: 'rebase' | 'merge') =>
    queue.land(owner.id, worktree, base, strategy)
  const pending = () => pendingLandingConflict(
    { getItem: () => null }, observedLanding(client, owner.id, worktree), 'local', worktree, owner.id, undefined, client,
  )
  const result = await submit(conflictBase, 'rebase')
  const observedJob = observedLanding(client, owner.id, worktree)?.job
  if (!observedJob || !await verifyLandingCheckout(client, worktree, observedJob))
    throw new Error('The landing queue used another checkout.')
  const first = pending()
  if (!('conflict' in result) || result.conflict.in_progress !== 'rebase' ||
      !result.conflict.files.includes('topic.txt') || first?.kind !== 'queued')
    throw new Error('The landing rebase did not expose its stopped job and file.')
  await checkLandingQueue(client, first.job, worktree)
  const retry = await mergeLandingInstead(
    client, owner.id, worktree, result.conflict, () => client.connected && pending()?.key === first.key,
    () => {}, (base) => submit(base, 'merge'),
  )
  const second = pending()
  if (!('conflict' in retry) || retry.conflict.in_progress !== 'merge' ||
      !landingResolutionPrompt(retry.conflict).includes('complete the merge') ||
      second?.kind !== 'queued' || first.key === second.key)
    throw new Error('The landing merge retry did not replace the original conflict.')
  await rejects(checkLandingQueue(client, first.job, worktree), /queue changed/)
  await checkLandingQueue(client, second.job, worktree)
  const abort = await client.request({
    type: 'workspace', operation: { type: 'abortSync', cwd: worktree },
  }, owner.id)
  if (abort.type !== 'workspace' || abort.result.type !== 'ack' ||
      git(worktree, 'rev-parse', 'HEAD') !== rebasedHead ||
      git(baseCheckout, 'rev-parse', 'HEAD') !== baseHead || git(worktree, 'status', '--porcelain'))
    throw new Error('Aborting the merge failed to restore the original worktree and base.')

  // Keep the history divergent but remove the conflicting addition. Hold the
  // real rebase until a second connection has resumed the progress receipt.
  git(baseCheckout, 'rm', 'topic.txt')
  git(baseCheckout, 'commit', '-m', 'Remove the competing change')
  const hooks = join(directory, 'landing-hooks')
  await mkdir(hooks)
  const hook = join(hooks, 'pre-rebase')
  await writeFile(hook, `#!/bin/sh
gate=$(dirname "$0")
touch "$gate/started"
for i in $(seq 1 600); do
  test ! -e "$gate/release" || exit 0
  sleep 0.05
done
exit 1
`, { mode: 0o755 })
  git(repository, 'config', 'core.hooksPath', hooks)
  try {
    return await checkLandingReconnect(reconnect, owner.id, peer.id, queued.id, conflictBase, baseCheckout, hooks)
  } finally {
    await writeFile(join(hooks, 'release'), '')
    git(repository, 'config', '--unset', 'core.hooksPath')
  }
}

async function checkLandingReconnect(
  reconnect: () => Promise<WakuClient>,
  ownerId: string,
  peerId: string,
  queuedId: string,
  base: string,
  baseCheckout: string,
  hooks: string,
) {
  const first = await reconnect()
  async function hydrate(client: WakuClient, sessionId: string) {
    const reply = await client.request({ type: 'hydrateSession', sessionId })
    if (reply.type !== 'session' || !reply.session)
      throw new Error('Could not read a landing fixture task.')
    return reply.session
  }
  const task = await hydrate(first, ownerId)
  if (task.workspace?.kind !== 'worktree' || task.workspace.baseBranch !== base)
    throw new Error('The landing fixture lost its worktree or target.')
  const cwd = task.workspace.path
  const entries = new Map<string, string>()
  const storage = {
    getItem: (key: string) => entries.get(key) ?? null,
    setItem: (key: string, value: string) => { entries.set(key, value) },
    removeItem: (key: string) => { entries.delete(key) },
  } as Storage
  const progress = landingProgress(first, task)
  const initial = landTask(first, task, 'local', storage, () => first.connected,
    () => {}, () => {}).then(() => 'finished', () => 'interrupted')
  async function waitFor(condition: () => boolean | Promise<boolean>, failure: string) {
    const deadline = Date.now() + 8000
    while (!await condition()) {
      if (Date.now() >= deadline) throw new Error(failure)
      await Bun.sleep(25)
    }
  }
  async function persisted(sessionId: string, messageId: string, label: string) {
    const task = await hydrate(first, sessionId)
    return task.messages.some(row => row.id === messageId && row.content === label && !row.notice)
  }
  const label = 'Landing onto ' + base + '…'
  await waitFor(() => existsSync(join(hooks, 'started')) && progress.message?.content === label &&
    persisted(ownerId, progress.message.id, label),
    'The running landing did not persist its transcript progress.')
  const id = progress.message!.id
  const queued = await hydrate(first, queuedId)
  if (queued.workspace?.kind !== 'worktree') throw new Error('Missing queued worktree.')
  const queuedPath = queued.workspace.path
  const queuedHead = git(queuedPath, 'rev-parse', 'HEAD')
  const mainHead = git(queuedPath, 'rev-parse', 'main')
  const waiting = landingProgress(first, queued)
  const second = landTask(first, queued, 'local', storage, () => first.connected,
    () => {}, () => {}).then(() => 'finished', () => 'interrupted')
  await waitFor(() => waiting.message?.content === 'Queued · next' &&
    persisted(queuedId, waiting.message.id, 'Queued · next'),
    'The second worktree did not queue behind the gated rebase.')
  const waitingId = waiting.message!.id
  first.disconnect()
  if ((await Promise.all([initial, second])).some(result => result !== 'interrupted'))
    throw new Error('Landing finished before the reconnect fixture.')
  const next = await reconnect()
  const restored = await hydrate(next, ownerId)
  if (!restored.messages.some(row => row.id === id && row.content === label && !row.notice))
    throw new Error('The daemon did not retain the running landing receipt.')
  const resumed = landingProgress(next, restored)
  const stop = resumeLandingProgress(next, restored, 'local', storage, () => next.connected)
  const queuedTask = await hydrate(next, queuedId)
  const pending = landingProgress(next, queuedTask)
  const stopQueued = resumeLandingProgress(next, queuedTask, 'local', storage, () => next.connected)
  const panel = gitLandingQueue(next, cwd, ownerId, 'en', () => [restored, queuedTask])
  const stopPanel = panel.start()
  try {
    await waitFor(() => resumed.message?.id === id && resumed.message.content === label,
      'The replacement connection did not observe the running job.')
    if (resumed.cancel) throw new Error('A running landing offered cancellation.')
    await waitFor(() => pending.message?.id === waitingId && !!pending.cancel,
      'The queued landing did not recover its Cancel action.')
    await waitFor(() => panel.state.total === 2 &&
      panel.state.rows.some(row => row.id === id && !row.cancelable) &&
      panel.state.rows.some(row => row.id === waitingId && row.cancelable),
      'The repository queue did not expose the running and waiting worktrees after reconnect.')
    await panel.cancel(waitingId)
    await waitFor(() => panel.state.total === 1 && panel.state.rows[0]?.id === id,
      'The queue did not retain just the running job after cross-worktree cancellation.')
    await waitFor(() => pending.message?.content === 'Landing canceled' && entries.size === 1,
      'Cancel did not settle only the queued receipt.')
    const canceled = await hydrate(next, queuedId)
    const canceledRows = canceled.messages.filter(row => row.id === waitingId)
    if (canceledRows.length !== 1 || canceledRows[0]?.content !== 'Landing canceled' ||
        canceledRows[0]?.notice || canceled.landed_at != null || resumed.message?.content !== label)
      throw new Error('Canceling one job disturbed the running landing or its own transcript.')
    await writeFile(join(hooks, 'release'), '')
    await waitFor(() => resumed.message?.notice?.type === 'landed' && !entries.size,
      'The reattached landing did not settle its transcript receipts.')
    if (git(queuedPath, 'rev-parse', 'HEAD') !== queuedHead ||
        git(queuedPath, 'rev-parse', 'main') !== mainHead || git(queuedPath, 'status', '--porcelain'))
      throw new Error('The canceled landing changed its worktree or base.')
    const head = git(cwd, 'rev-parse', 'HEAD').trim()
    if (git(baseCheckout, 'rev-parse', 'HEAD').trim() !== head)
      throw new Error('The resumed landing did not fast-forward the intended checkout.')
    async function checkHistory(client: WakuClient) {
      const queued = await hydrate(client, queuedId)
      const status = queued.messages.filter(message => message.id === waitingId)
      if (status.length !== 1 || status[0]?.content !== 'Landing canceled' || status[0]?.notice)
        throw new Error('The canceled task lost its settled landing receipt.')
      for (const sessionId of [ownerId, peerId]) {
        const session = await hydrate(client, sessionId)
        const receipts = session.messages.filter(row => row.id === id || row.notice?.type === 'landed')
        const [row] = receipts
        if (receipts.length !== 1 || !row || (row.id === id) !== (sessionId === ownerId) ||
            row.notice?.type !== 'landed' || row.notice.base !== base || row.notice.commits[0]?.sha !== head ||
            session.landed_at == null)
          throw new Error('Landing did not leave exactly one correct notice and marker per linked task.')
      }
    }
    await waitFor(() => panel.state.total === 0, 'Finished landings stayed in the Git panel.')
    await checkHistory(next)
    return checkHistory
  } finally {
    stopPanel()
    stopQueued?.()
    stop?.()
    next.disconnect()
  }
}

// Exercise the same checkpoint selection as the Last turn control. Both
// paths read the real daemon, with the window capability hidden on the second.
async function checkLastTurnSource(client: WakuClient, task: AgentSession) {
  if (!client.transcriptWindowsAvailable) throw new Error('The preview lacks transcript windows.')
  const expected = task.turns[0]!
  const read = async (windows: boolean) => {
    const requests: string[] = []
    const source = await readLatestReviewTurn({
      transcriptWindowsAvailable: windows,
      request(...args: Parameters<WakuClient['request']>) {
        requests.push(args[0].type)
        return client.request(...args)
      },
    } as WakuClient, task.id)
    const route = windows ? 'readTranscriptWindow' : 'hydrateSession'
    if (requests.length !== 1 || requests[0] !== route ||
        source?.lastTurn.session_id !== task.id || source.lastTurn.turn_id !== expected.id ||
        source.lastTurn.turn_count !== expected.turn_count)
      throw new Error(`Last turn did not select the completed checkpoint via ${route} (${requests.join(', ')}).`)
    return source
  }
  const bounded = await read(true)
  await read(false)
  return bounded
}

async function checkRewind(client: WakuClient, task: AgentSession, cwd: string) {
  // The rewind preflight resolves a provider binary. This fixture has no
  // provider turns, so any attempt to invoke it must fail rather than run Codex.
  const current = await client.request({ type: 'getSettings' })
  if (current.type !== 'settings') throw new Error('Could not load the fixture settings.')
  const configured = await client.request({
    type: 'updateSettings',
    settings: {
      ...current.settings,
      provider_binary_overrides: { ...current.settings.provider_binary_overrides, codex: '/usr/bin/false' },
    },
  })
  if (configured.type !== 'ack') throw new Error('Could not configure the fixture provider.')
  const turn = task.turns[0]!
  const target = {
    taskId: task.id,
    messageId: task.messages[0]!.id,
    turnId: turn.id,
    turnCount: turn.turn_count,
    historyGeneration: task.history_generation ?? 0,
    cwd,
  }
  const captured = await client.request({
    type: 'workspace',
    operation: {
      type: 'captureTurnStart', cwd, session_id: task.id,
      turn_count: target.turnCount, history_generation: target.historyGeneration,
    },
  })
  if (captured.type !== 'workspace' || captured.result.type !== 'ack')
    throw new Error('The daemon did not capture the rewind checkpoint.')
  const file = join(cwd, 'unstaged.txt')
  await writeFile(file, 'unwanted edit\n')
  const checkpoint = await client.request({
    type: 'workspace',
    operation: {
      type: 'captureTurn', cwd, session_id: task.id, turn_count: target.turnCount, untouched: false,
      identity: { turn_id: target.turnId, history_generation: target.historyGeneration },
    },
  })
  if (checkpoint.type !== 'workspace' || checkpoint.result.type !== 'checkpoint' ||
      checkpoint.result.checkpoint.status !== 'ready')
    throw new Error('The daemon did not capture completed turn changes.')
  await writeFile(file, 'later edit\n')
  const window = await client.request({
    type: 'readTranscriptWindow',
    request: { sessionId: task.id, target: { kind: 'latest' }, maxEntries: 8, maxBytes: 4096 },
  })
  const files = window.type === 'transcriptWindow' &&
    window.window.turns.find((entry) => entry.id === turn.id)?.checkpoint?.files
  if (!files || !files.some((entry) => entry.path === 'unstaged.txt' && entry.additions === 1 && entry.deletions === 1))
    throw new Error('The bounded transcript did not carry the completed turn file details.')
  const source = await checkLastTurnSource(client, task)
  const diff = await readWorkspaceReview(client, cwd, source)
  if (!diff.patch.includes('-original\n+unwanted edit\n') || diff.patch.includes('later edit'))
    throw new Error('Reviewing a completed turn did not return its captured diff.')
  const reviewed = await inspectMessageRewind(client, target)
  if (await readFile(file, 'utf8') !== 'later edit\n')
    throw new Error('Rewind inspection changed the workspace.')
  const commitRewind = (review: typeof reviewed) => client.request({
    type: 'rewindSessionToMessageChecked' as const,
    turnCount: target.turnCount,
    turnId: target.turnId,
    tipTurnId: turn.id,
    historyGeneration: target.historyGeneration,
    metadataRevision: review.task.metadata_revision ?? 0,
    provider: review.task.provider,
    cwd: review.cwd,
    message: review.message,
  }, task.id)
  const renamed = await client.request({
    type: 'updateTaskMetadata',
    updates: [{ session_id: task.id, edit: { type: 'rename', title: 'Renamed during rewind review' } }],
  })
  if (renamed.type !== 'taskStateSaved') throw new Error('Could not advance the fixture task revision.')
  await rejects(commitRewind(reviewed), /history or workspace changed/)
  if (await readFile(file, 'utf8') !== 'later edit\n')
    throw new Error('The rejected rewind changed the workspace.')
  const result = await commitRewind(await inspectMessageRewind(client, target))
  if (
    result.type !== 'sessionRewound' || result.session?.id !== task.id ||
    result.session.history_generation !== target.historyGeneration + 1 ||
    result.session.messages.some((message) => message.id === target.messageId) ||
    await readFile(file, 'utf8') !== 'original\n'
  ) throw new Error('The rewind did not restore both the workspace and conversation.')
  await rejects(loadComposerTarget(client, reviewed.task), /history changed/)
}

async function checkRemoteTerminals(
  primary: { client: WakuClient; cwd: string; owner: string },
  peer: { client: WakuClient; cwd: string; owner: string },
) {
  const id = crypto.randomUUID()
  const encoder = new TextEncoder()
  const shells = [primary, peer].map(({ client, cwd, owner }) => {
    const decoder = new TextDecoder()
    let output = ''
    let failure: string | undefined
    const session = new TerminalSession(client, id, owner, cwd, {
      output(bytes) { output += decoder.decode(bytes, { stream: true }) },
      exit() { failure = 'The remote terminal exited early.' },
      error(message) { failure = message },
    })
    return {
      session,
      output: () => output,
      failure: () => failure,
      send: (command: string) => session.write(encoder.encode(command + '\n')),
    }
  })
  const [left, right] = shells
  if (!left || !right) throw new Error('Could not configure both remote shells.')
  async function waitForOutput(shell: typeof left, expected: string) {
    const deadline = Date.now() + 5000
    while (!shell.failure() && !shell.output().includes(expected) && Date.now() < deadline)
      await Bun.sleep(25)
    if (shell.failure() || !shell.output().includes(expected))
      throw new Error(shell.failure() ?? 'The remote shell did not return its expected output.')
  }
  try {
    await Promise.all(shells.map(({ session }) => session.open(80, 24)))
    await Promise.all([
      left.send("printf primary > terminal-owner && printf '\\n%s%s\\n' 'primary-' 'shell'"),
      right.send("printf peer > terminal-owner && printf '\\n%s%s\\n' 'peer-' 'shell'"),
    ])
    await Promise.all([
      waitForOutput(left, '\nprimary-shell\r\n'),
      waitForOutput(right, '\npeer-shell\r\n'),
    ])
    if (
      left.output().includes('\npeer-shell\r\n') ||
      right.output().includes('\nprimary-shell\r\n') ||
      await readFile(join(primary.cwd, 'terminal-owner'), 'utf8') !== 'primary' ||
      await readFile(join(peer.cwd, 'terminal-owner'), 'utf8') !== 'peer'
    ) throw new Error('Matching remote terminal IDs crossed host or directory boundaries.')

    await left.session.close()
    await rejects(
      primary.client.request({ type: 'resizeTerminal', cols: 90, rows: 30 }, id, id),
      /is not running/,
    )
    await right.session.resize(90, 30)
    await right.send("printf '\\n%s%s\\n' 'peer-' 'still-running'; stty size")
    await waitForOutput(right, '\npeer-still-running\r\n30 90\r\n')
  } finally {
    await Promise.allSettled(shells.map(({ session }) => session.close()))
  }
}

async function stageRemoteAttachments(
  client: WakuClient,
  primary: WakuClient,
  task: AgentSession,
  current: () => boolean,
) {
  const store = createComposerDraftStore(client)
  await store.load()
  if (store.status !== 'ready') throw new Error('The remote draft store is unavailable.')
  const original = (await loadComposerDrafts(primary)).sessions?.[task.id]
  store.edit(task, 'Remote attachment draft')
  const text = 'remote attachment text\n'
  const filename = 'remote-note.txt'
  const bytes = Uint8Array.of(0, 0xff, 0x61, 0x0a)
  const files = [
    new File([text], filename, { type: 'text/plain' }),
    new File([bytes], 'remote-binary.bin', { type: 'application/octet-stream' }),
  ]
  if (!(await importComposerAttachments(client, store, task, current, (owner, valid) =>
    importPastedFiles(owner, files, valid),
  ))) throw new Error('The remote attachment import lost its task visit.')
  await store.save(task)

  return async (reconnected: WakuClient) => {
    const draft = (await loadComposerDrafts(reconnected)).sessions?.[task.id]
    const attachments = draft?.attachments ?? []
    if (draft?.text !== 'Remote attachment draft' ||
        attachments.length !== files.length || attachments[0]?.name !== filename ||
        attachments[1]?.name !== files[1]!.name ||
        await readPastedText(reconnected, attachments[0]) !== text)
      throw new Error('The remote draft did not restore its text and uploaded attachments.')
    const binary = attachments[1]
    if (!binary?.blob_reference) throw new Error('The remote binary attachment has no reference.')
    const data = await reconnected.request({
      type: 'readAttachment', reference: binary.blob_reference, path: binary.path,
    })
    if (data.type !== 'blobData' || atob(data.bytes) !== String.fromCharCode(...bytes))
      throw new Error('The remote daemon returned different attachment bytes.')
    if (JSON.stringify((await loadComposerDrafts(primary)).sessions?.[task.id]) !== JSON.stringify(original))
      throw new Error('Remote attachment staging changed the draft on another daemon.')
  }
}

async function checkClosedCommand(client: WakuClient, id: string, owner: string, cwd: string) {
  let exits = 0
  const unexpected = () => { throw new Error('Missing command attempted shell recovery.') }
  const terminal = new TerminalSession(client, id, owner, cwd, {
    output() {},
    exit() { exits++ },
    error: unexpected,
    missingOnRestore: missingShellHandler(client, { commandTerminal: true }, join(cwd, 'gone'), cwd, {
      current: () => true, restore: unexpected, error: unexpected,
    }),
  }, true)
  try {
    await terminal.open(80, 24)
    if (exits !== 1) throw new Error('A closed command was not marked exited during restore.')
  } finally {
    terminal.detach()
  }
}

async function checkRemoteCodeBlock(
  client: WakuClient,
  identity: object,
  owner: string,
  cwd: string,
  reconnect: () => Promise<WakuClient>,
) {
  const command = codeBlockCommand('bash', '[[ -n "$BASH_VERSION" ]] && printf "ran\\n" >> remote-code-block')
  if (!command) throw new Error('Could not prepare the remote code block.')
  const dock = remoteDock(identity, owner, cwd)
  dock.open()
  dock.state.panes[0]!.shell.workingDirectory = join(cwd, 'wrong-working-directory')
  dock.runCommand(command)
  const pane = dock.state.panes.find((item) => item.id === dock.state.selected)
  if (!pane || pane.cwd !== cwd || !pane.command)
    throw new Error('The remote dock did not create a command pane at the task root.')
  let failure: string | undefined
  const events = {
    output() {},
    exit() { failure = 'The remote command terminal exited early.' },
    error(message: string) { failure = message },
  }
  async function waitForFile(path: string) {
    const deadline = Date.now() + 5000
    while (!failure && !existsSync(path) && Date.now() < deadline) await Bun.sleep(25)
    if (failure || !existsSync(path)) throw new Error(failure ?? 'The remote terminal did not write its fixture.')
  }
  const terminal = new TerminalSession(client, pane.id, owner, pane.cwd, events, pane.started, pane.command)
  let active: TerminalSession | undefined = terminal
  try {
    pane.started = true
    await terminal.open(80, 24)
    const marker = join(cwd, 'remote-code-block')
    await waitForFile(marker)
    terminal.detach()
    // The old client is disconnected by reconnect. A close on that client
    // would mask the original failure if acquiring its replacement fails.
    active = undefined
    const replacement = await reconnect()
    if (replacement === client) throw new Error('The remote connection was not replaced.')
    const retained = remoteDock(identity, owner, cwd).state.panes.find((item) => item.id === pane.id)
    if (!retained?.started) throw new Error('The command pane lost its reattachment state.')
    // Rebuild the dock as a fresh app process would. A live pane can retain
    // the script in memory, but its persisted counterpart must only resume.
    const storage = fixtureStorage()
    dock.saveLayout(storage, 'remote')
    const restored = remoteDock({}, owner, cwd)
    restored.restoreLayout(storage, 'remote')
    const tab = restored.state.panes.find(item => item.id === pane.id)
    if (!tab?.started || !tab.commandTerminal || tab.command || tab.commandIcon !== command.icon ||
        tab.title !== command.name)
      throw new Error('The restored remote command lost its display identity or retained a script.')
    const resumed = new TerminalSession(
      replacement, tab.id, owner, tab.cwd, events, tab.started, tab.command,
    )
    active = resumed
    await resumed.open(80, 24)
    await resumed.write(new TextEncoder().encode('touch remote-code-block-resumed\n'))
    await waitForFile(join(cwd, 'remote-code-block-resumed'))
    if (await readFile(marker, 'utf8') !== 'ran\n')
      throw new Error('Reattachment replayed the remote code block.')
    await resumed.close()
    active = undefined
    await checkClosedCommand(replacement, retained.id, owner, retained.cwd)
  } finally {
    await active?.close()
  }
}

async function checkDirectReconnect(project: Project, task: AgentSession) {
  const home = join(data, 'direct-reconnect')
  await mkdir(home)
  const daemon = makeDaemon(home)
  const { registry, holdRefresh, verify } = remoteReconnectProbe(openDirectRemote)
  try {
    const writer = await connect(daemon)
    const { address } = await daemon.start()
    const host = { id: 'direct', name: 'Direct', transport: { kind: 'direct' as const, address, token } }
    const saved = await writer.request({
      type: 'saveTaskState', projects: [project], sessions: [task],
      liveSessionIds: [task.id], sessionTails: [],
    })
    if (saved.type !== 'taskStateSaved') throw new Error('Could not seed the direct remote.')
    registry.setHosts([host])
    registry.start()
    await registry.connect(host.id)
    const original = registry.clientFor(host.id)
    if (!original?.connected) throw new Error('Missing initial direct remote connection.')
    await holdRefresh(host.id)
    original.disconnect()
    const deadline = AbortSignal.timeout(10_000)
    while (!deadline.aborted && !registry.clientFor(host.id)?.connected) await Bun.sleep(25)
    const next = registry.clientFor(host.id)
    if (!next?.connected || next === original) throw new Error('Direct remote failed to reconnect.')
    await verify(host.id, writer, project, task)
    console.log('Direct remote received live task changes after disconnect and delayed callbacks.')
  } finally {
    await registry.stop()
    await daemon.stop()
  }
}

async function checkDirectRemote(address: string, task: AgentSession, project: Project) {
  const peerData = join(data, 'peer')
  await mkdir(peerData)
  const peerDaemon = makeDaemon(peerData)
  const peer = await connect(peerDaemon)
  await setFixtureDrafts(peer, true)
  const peerRepository = join(peerData, 'repository')
  const peerWorktree = join(peerData, 'worktree')
  await createRepository(peerRepository)
  git(peerRepository, 'worktree', 'add', '-b', 'smoke-worktree', peerWorktree)
  const peerProject = { ...project, name: 'Separate remote project', path: peerRepository }
  const peerTask = {
    ...task,
    workspace: {
      kind: 'worktree' as const,
      path: peerWorktree,
      name: 'smoke-worktree',
      branch: 'smoke-worktree',
      baseBranch: 'main',
    },
    title: 'Separate remote task',
    messages: task.messages.map((message) => ({ ...message, content: 'Separate remote transcript' })),
  }
  const seeded = await peer.request({
    type: 'saveTaskState',
    projects: [peerProject],
    liveSessionIds: [peerTask.id],
    sessions: [peerTask],
    sessionTails: [],
  })
  if (seeded.type !== 'taskStateSaved') throw new Error('Could not seed the separate daemon.')
  const remotes = createRemoteDaemons()
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  const primaryHost = { id: 'primary', name: 'Smoke remote', transport: { kind: 'direct' as const, address, token } }
  const peerHost = {
    id: 'peer', name: 'Separate remote',
    transport: { kind: 'direct' as const, address: (await peerDaemon.start()).address, token },
  }
  try {
    remotes.setHosts([primaryHost, peerHost])
    await Promise.all([remotes.connect(primaryHost.id), remotes.connect(peerHost.id)])
    async function select(hostId: string, expected: AgentSession) {
      const identity = remotes.identityFor(hostId)
      const remote = remotes.clientFor(hostId)
      if (!identity || !remote?.taskViewsAvailable || !remote.transcriptWindowsAvailable)
        throw new Error('The direct remote daemon did not negotiate the expected desktop capabilities.')
      const target = { hostId, identity, projectId: expected.project_id, sessionId: expected.id }
      if (!await catalogs.selection.select(target))
        throw new Error('One could not select the fixture through its remote catalog.')
      await checkTranscript(catalogs.selection.transcript, expected)
      return target
    }
    async function checkTranscript(transcript: typeof catalogs.selection.transcript, expected: AgentSession) {
      const deadline = Date.now() + 5000
      while (transcript.loading && Date.now() < deadline) await Bun.sleep(25)
      const saved = transcript.data
      if (
        saved?.kind !== 'window' || saved.window.sessionId !== expected.id ||
        !saved.window.entries.some((entry) =>
          entry.data.kind === 'message' &&
          entry.data.message.id === expected.messages[0]?.id &&
          entry.data.message.content === expected.messages[0]?.content,
        )
      ) throw new Error('One loaded the wrong transcript for a matching remote task ID.')
    }
    const primary = await select(primaryHost.id, task)
    const secondary = await select(peerHost.id, peerTask)
    await catalogs.renameRemoteTask(secondary, 'Renamed on the separate remote')
    const observed = await peer.request({ type: 'hydrateSession', sessionId: task.id })
    const unchanged = await remotes.clientFor(primaryHost.id)?.request({ type: 'hydrateSession', sessionId: task.id })
    if (
      observed.type !== 'session' || observed.session?.title !== 'Renamed on the separate remote' ||
      unchanged?.type !== 'session' || unchanged.session?.title !== task.title
    ) throw new Error('The remote rename did not stay on the selected daemon.')
    const left = await catalogs.connectRemoteTask(primary)
    const right = await catalogs.connectRemoteTask(secondary)
    // Same readonly catalog boundary as RemoteGitPanel. These checks only read the task.
    const remoteTask = right.task as AgentSession
    const target = remoteGitTarget(peerHost.id, remoteTask, [peerProject])
    if (!target || target.cwd !== peerWorktree) throw new Error('Remote Git resolved the wrong checkout.')
    const visit = catalogs.selection.captureVisit(peerHost.id, right.task.id, right.client)
    const primaryHead = git(project.path, 'rev-parse', 'HEAD')
    const primaryStatus = git(project.path, 'status', '--porcelain')
    await checkWorktreeCommit(right.client, peerRepository, {
      client: right.client,
      cwd: target.cwd,
      base: target.base,
      task: remoteTask,
      checkout: JSON.stringify([target.daemon, target.cwd]),
      current: () => {
        const catalog = remotes.state.hosts[peerHost.id]?.catalog
        if (!catalog || !('type' in catalog)) return false
        const live = catalog.sessions.find((row) => row.id === right.task.id)
        return !!live && !!visit() && remotes.identityFor(peerHost.id) === secondary.identity &&
          remoteCheckoutCurrent(target, remoteGitTarget(peerHost.id, live, catalog.projects))
      },
    })
    if (git(project.path, 'rev-parse', 'HEAD') !== primaryHead ||
        git(project.path, 'status', '--porcelain') !== primaryStatus)
      throw new Error('Remote Git review changed the other daemon checkout.')
    await checkRemoteTerminals(
      { client: left.client, cwd: project.path, owner: left.task.id },
      { client: right.client, cwd: peerWorktree, owner: right.task.id },
    )
    const verifyAttachments = await stageRemoteAttachments(right.client, left.client, remoteTask, visit)
    await verifyAttachments(right.client)
    await checkRemoteCodeBlock(right.client, secondary.identity, right.task.id, peerWorktree, async () => {
      const message = peerTask.messages[0]!
      const selection = catalogs.selection
      selection.reveal(message.id, visit)
      const landing = selection.state.landing
      if (!landing) throw new Error('The remote message visit did not start.')
      right.client.disconnect()
      await catalogs.reconnectHost(peerHost.id)
      const replacement = (await catalogs.connectRemoteTask(secondary)).client
      await checkTranscript(selection.landingTranscript, peerTask)
      if (selection.state.landing?.visit !== landing.visit)
        throw new Error('The message visit did not recover on the original remote.')
      selection.consumeLanding(landing.visit)
      await verifyAttachments(replacement)
      return replacement
    })
    if (existsSync(join(project.path, 'remote-code-block')))
      throw new Error('The remote code block wrote to the other daemon workspace.')
    remotes.setHosts([primaryHost])
    if (catalogs.selection.state.sessionId !== null)
      throw new Error('One kept a task selected after removing its remote host.')
    await rejects(catalogs.connectRemoteTask(secondary), /remote host has changed/)
    await catalogs.connectRemoteTask(primary)
  } finally {
    catalogs.dispose()
    await remotes.stop()
    peer.disconnect()
    await peerDaemon.stop()
  }
}

async function checkTerminal(
  client: WakuClient,
  directory = data,
  reconnect?: () => Promise<WakuClient>,
) {
  const repository = join(directory, 'terminal-repo')
  const worktree = join(directory, 'terminal-linked')
  await createRepository(repository)
  git(repository, 'worktree', 'add', '-b', 'terminal-topic', worktree)
  const id = crypto.randomUUID()
  const decoder = new TextDecoder()
  let output = ''
  let failure: string | undefined
  let messages = Promise.resolve()
  let cancelled = false
  let refusedBusyCheckout = false
  let pasteConfirmed = false
  let shell = initialTerminalShell(worktree, false)
  const renderer = (resume: boolean) => new TerminalBridge(client, id, undefined, worktree, {
    pendingMessages: () => messages,
    pasteMode: async () => false,
    pasted: () => { pasteConfirmed = true },
    async write(base64) {
      output += decoder.decode(Buffer.from(base64, 'base64'), { stream: true })
    },
    title() {},
    shellEvent(event) { shell = applyTerminalShellEvent(shell, event) },
    exit() { failure = 'The smoke test terminal exited early.' },
    error(message) {
      if (message.includes('terminal input changed')) cancelled = true
      else if (message.includes('idle shell prompt')) refusedBusyCheckout = true
      else failure = message
    },
  }, resume, undefined, shell)
  let terminal = renderer(false)
  const write = (command: string, epoch = terminal.inputEpoch) =>
    terminal.receive({ type: 'input', data: command + '\n' }, epoch)
  async function waitFor(condition: () => boolean, message: string) {
    const deadline = Date.now() + 5000
    while (!failure && !condition() && Date.now() < deadline) await Bun.sleep(25)
    if (failure || !condition()) throw new Error(failure ?? message)
  }
  try {
    terminal.receive({ type: 'ready', cols: 80, rows: 24 })
    terminal.receive({ type: 'resize', cols: 91, rows: 37 })
    // Keep the expected line out of the PTY's echo of the input command.
    terminal.receive({ type: 'paste', data: "printf '\\n%s%s\\n' 'goddard-' 'terminal-ready'; stty size" })
    terminal.receive({ type: 'input', data: '\r' })
    await waitFor(
      () => /(?:^|\n)goddard-terminal-ready\r?\n37 91\r?\n/.test(output),
      'The terminal did not return the command result and new dimensions.',
    )
    if (!pasteConfirmed) throw new Error('The terminal did not confirm the pasted command.')

    // Keep the provider local to this fixture and exercise the daemon's actual
    // generation path without relying on an installed CLI or sending any data.
    const binary = join(await realpath(directory), 'command-bar-provider')
    await writeFile(binary, [
      '#!/bin/sh',
      'case "$*" in',
      '  *terminal-ready*"Request: write the proof"*) echo "printf generated > command-bar-proof" ;;',
      '  *) exit 1 ;;',
      'esac',
    ].join('\n'), { mode: 0o700 })
    const provider = {
      get connected() { return client.connected },
      async request(...args: Parameters<WakuClient['request']>) {
        const [command] = args
        if (command.type === 'getSettings')
          return { type: 'settings', settings: { provider_binary_overrides: { codex: binary } } }
        if (command.type === 'workspace' && command.operation.type === 'generateTerminalCommand' &&
            command.operation.invocation.binary !== binary)
          throw new Error('The terminal provider escaped the isolated fixture.')
        return client.request(...args)
      },
    } as WakuClient
    const target = terminal.commandTarget(terminal.inputEpoch)
    if (!target) throw new Error('No terminal prompt available for command review.')
    let commandBarClosed = false
    const bar = createTerminalCommand({
      client: provider, task: () => ({ provider: 'codex' } as AgentSession),
      cwd: worktree, shell: 'sh', current: target.current, insert: target.insert,
      context: async () => output, mode: () => target.mode(async () => 'plain'),
      close() { commandBarClosed = true },
    }, 'en')
    bar.state.text = 'write the proof'
    await bar.confirm(true)
    const proof = join(worktree, 'command-bar-proof')
    if (bar.state.text !== 'printf generated > command-bar-proof' || !target.current() || existsSync(proof))
      throw new Error(bar.state.error || 'Terminal command was not held for review.')
    let additions: number | undefined
    const header = watchTaskChangeCounts(client, id, worktree, counts => {
      additions = counts?.additions ?? 0
    })
    try {
      await waitFor(() => additions === 0, 'The clean terminal checkout showed pending edits.')
      bar.state.text = 'printf reviewed > command-bar-proof'
      await bar.confirm(true)
      if (bar.state.error) throw new Error(bar.state.error)
      if (!commandBarClosed) throw new Error('The confirmed command left its review open.')
      await waitFor(() => existsSync(proof), 'Reviewed terminal command did not run.')
      await waitFor(() => additions === 1, 'Terminal completion did not refresh the task change count.')
    } finally {
      header.dispose()
    }
    if (await readFile(proof, 'utf8') !== 'reviewed')
      throw new Error('The terminal ran the wrong version of the command.')

    // Let the real PTY accept the command, then withhold confirmation from
    // the bar. A second Enter must not duplicate a command that already ran.
    const uncertain = terminal.commandTarget(terminal.inputEpoch)
    if (!uncertain) throw new Error('Could not reopen terminal command review.')
    const reviews: TerminalCommandReviews = new Map()
    const lost = createTerminalCommand({
      recovery: { reviews, id },
      client: provider, task: () => ({ provider: 'codex' } as AgentSession),
      cwd: worktree, shell: 'sh', current: uncertain.current,
      context: async () => output, mode: () => uncertain.mode(async () => 'plain'),
      insert: async data => {
        if (!await uncertain.insert(data)) throw new Error('Terminal changed during insertion.')
        return false
      },
      close() { failure = 'An unconfirmed command closed its review.' },
    }, 'en')
    lost.state.text = 'write the proof'
    await lost.confirm(false)
    const append = 'printf once >> command-bar-proof'
    lost.state.text = append
    await lost.confirm(true)
    await lost.confirm(true)
    if (lost.state.phase !== 'unconfirmed' || lost.state.text !== append || !lost.state.error)
      throw new Error('The unconfirmed terminal command was not preserved.')
    lost.dispose()

    write(
      "smoke_terminal=original; touch smoke-waiting; " +
      "while [ ! -f smoke-release ]; do sleep 0.05; done; " +
      "printf '\\n%s%s\\n' 'goddard-' 'offline-output'; touch smoke-finished",
    )
    await waitFor(() => existsSync(join(worktree, 'smoke-waiting')), 'The shell did not reach the reconnect gate.')
    if (await readFile(proof, 'utf8') !== 'reviewedonce')
      throw new Error('The unconfirmed command did not execute exactly once.')
    const beforeDisconnect = terminal.inputEpoch
    client.disconnect()
    const whileDisconnected = terminal.inputEpoch
    await writeFile(join(worktree, 'smoke-release'), '')
    await waitFor(() => existsSync(join(worktree, 'smoke-finished')), 'The shell stopped while disconnected.')
    if (reconnect) {
      terminal.detach()
      const replacement = await reconnect()
      if (replacement === client) throw new Error('SSH did not replace the terminal client.')
      client = replacement
      terminal = renderer(true)
      terminal.receive({ type: 'ready', cols: 91, rows: 37 })
    } else {
      await client.connect()
    }
    const restored = recoverTerminalCommand(reviews, id, 'en', () => {})
    if (!restored || restored.state.text !== append || restored.state.phase !== 'unconfirmed')
      throw new Error('The replacement terminal lost the unconfirmed command.')
    await restored.confirm(true)
    restored.dismiss()
    if (reviews.has(id)) throw new Error('Dismissal retained an unconfirmed command.')
    // Simulate WebKit finishing earlier message reads after reattachment.
    write('smoke_terminal=stale', beforeDisconnect)
    write('smoke_terminal=offline', whileDisconnected)
    write("printf '\\n%s:%s\\n' 'goddard-reconnected' \"$smoke_terminal\"")
    await waitFor(
      () => /\ngoddard-reconnected:original\r?\n/.test(output),
      'The reconnected terminal did not retain the original shell.',
    )
    if (await readFile(proof, 'utf8') !== 'reviewedonce')
      throw new Error('The replacement terminal repeated an unconfirmed command.')
    if ([...output.matchAll(/\ngoddard-offline-output\r?\n/g)].length !== 1)
      throw new Error('The terminal did not recover the disconnected output exactly once.')

    // Decode input that arrived during the mode query only after checkout
    // preparation has completed. Its command must run in the linked tree.
    let release!: () => void
    const delayed = new Promise<void>(resolve => { release = resolve })
    let queried = false
    terminal.navigate('primary', async () => {
      const epoch = terminal.inputEpoch
      messages = delayed.then(() => write('pwd -P > location.tmp && mv location.tmp terminal-location', epoch))
      queried = true
      return 'plain'
    })
    await waitFor(() => queried, 'Checkout navigation did not query the shell mode.')
    release()
    const location = join(worktree, 'terminal-location')
    await waitFor(() => cancelled && existsSync(location), 'Delayed input did not cancel checkout navigation.')
    if ((await readFile(location, 'utf8')).trim() !== await realpath(worktree) ||
        existsSync(join(repository, 'terminal-location')))
      throw new Error('Delayed terminal input ran outside its original worktree.')

    // Drain the begin marker on an intermediate connection. The next
    // renderer must remember the command even when the replay is empty.
    write(
      "printf '\\033]0;goddard-shell:begin\\007'; touch busy-started; " +
      "while [ ! -f busy-release ]; do sleep 0.02; done; " +
      "touch busy-finished; printf '\\033]0;goddard-shell:end:0\\007'",
    )
    await waitFor(() => shell.running && existsSync(join(worktree, 'busy-started')),
      'The terminal did not report the busy command.')
    terminal.detach()
    async function replaceClient() {
      if (reconnect) client = await reconnect()
      else {
        client.disconnect()
        await client.connect()
      }
    }
    await replaceClient()
    const drain = await client.request({ type: 'resizeTerminal', cols: 91, rows: 37 }, id, id)
    if (drain.type !== 'ack') throw new Error('The intermediate terminal claim failed.')
    await replaceClient()
    terminal = renderer(true)
    terminal.receive({ type: 'ready', cols: 91, rows: 37 })
    terminal.navigate('primary', async () => 'plain')
    await waitFor(() => refusedBusyCheckout, 'A replacement renderer allowed a busy checkout switch.')
    await writeFile(join(worktree, 'busy-release'), '')
    await waitFor(() => !shell.running && existsSync(join(worktree, 'busy-finished')),
      'Terminal checkout navigation interrupted the running command.')
  } finally {
    if (client.connected) await terminal.close()
    else terminal.detach()
  }
  await rejects(
    client.request({ type: 'resizeTerminal', cols: 91, rows: 37 }, id, id, { timeoutMs: 5000 }),
    /is not running/,
  )
}

async function checkTerminalExit(
  client: WakuClient,
  directory = data,
  reconnect?: () => Promise<WakuClient>,
) {
  const id = crypto.randomUUID()
  let output = ''
  let exited = false
  let failure: string | undefined
  const renderer = (resume: boolean) => new TerminalBridge(client, id, undefined, directory, {
    async write(base64) {
      // Simulate WebKit still processing the last frame when the shell exits.
      await Bun.sleep(25)
      output += Buffer.from(base64, 'base64').toString()
    },
    title() {},
    exit() {
      exited = true
      if (output.match(/\ngoddard-final-line\r?\n/g)?.length !== 1)
        failure = 'The terminal exited before its final line reached the renderer.'
    },
    error(message) { failure = message },
  }, resume)
  let terminal = renderer(false)
  try {
    terminal.receive({ type: 'ready', cols: 80, rows: 24 })
    if (reconnect) {
      // Prove that the original shell, including its environment, handles
      // input queued while the replacement SSH client claims the PTY.
      terminal.receive({ type: 'input', data: 'marker=goddard-; touch exit-ready\n' })
      const ready = join(directory, 'exit-ready')
      const deadline = Date.now() + 5000
      while (!failure && !existsSync(ready) && Date.now() < deadline) await Bun.sleep(25)
      if (failure || !existsSync(ready)) throw new Error(failure ?? 'SSH shell did not start.')
      terminal.detach()
      client = await reconnect()
      terminal = renderer(true)
      terminal.receive({ type: 'ready', cols: 80, rows: 24 })
    }
    const prefix = reconnect ? '"$marker"' : "'goddard-'"
    terminal.receive({ type: 'input', data: `printf '\\n%s%s\\n' ${prefix} 'final-line'; exit\n` })
    const deadline = Date.now() + 5000
    while (!failure && !exited && Date.now() < deadline) await Bun.sleep(25)
    if (failure || !exited) throw new Error(failure ?? 'The terminal did not report shell exit.')
  } finally {
    if (exited) terminal.detach()
    else await terminal.close()
  }
}

async function checkProjectRemoval(client: WakuClient, repository: string) {
  const project = await addProject(client, repository)
  const linked = join(data, 'script-worktree')
  const other = await addProject(client, linked)
  const stale = { ...prepareNewTask(newTask(project.id), 'Stale project draft'), expectedProjectPath: project.path }
  const { task } = prepareNewTask(newTask(project.id), 'Project removal fixture')
  task.workspace = { kind: 'worktree', path: linked, branch: 'script-fixture', name: 'script-fixture', baseBranch: 'main' }
  const before = await client.request({ type: 'loadTaskState' })
  if (before.type !== 'taskState') throw new Error('Missing project removal catalog.')
  const saved = await client.request({
    type: 'saveTaskState', projects: [], sessions: [task],
    liveSessionIds: [...before.sessions.map(row => row.id), task.id], sessionTails: [],
  })
  if (saved.type !== 'taskStateSaved') throw new Error('Could not seed project removal.')
  const { ids } = await removeCatalogProject({
    client, projectId: project.id, cwd: project.path, current: () => client.connected,
  }, () => {})
  try {
    await activateLocalDraft(client, stale, false, () => {}, () => {
      throw new Error('A removed project was claimed for a new task.')
    })
    throw new Error('A draft in a removed project was allowed to activate.')
  } catch (error) {
    if (!(error instanceof Error) || !error.message.includes('project checkout changed')) throw error
  }
  const after = await client.request({ type: 'loadTaskState' })
  if (!ids.has(task.id) || after.type !== 'taskState' ||
      after.projects.some(row => row.id === project.id) ||
      !after.projects.some(row => row.id === other.id) ||
      after.sessions.some(row => row.id === task.id || row.id === stale.task.id) ||
      !existsSync(join(repository, 'Makefile')) || !existsSync(join(linked, 'Makefile')))
    throw new Error('Project removal did not preserve the neighboring project and both checkouts.')
}

async function checkProjectScriptTerminal(client: WakuClient, repository: string) {
  const linked = join(data, 'script-worktree')
  const makefile = 'smoke:\n\t@pwd -P > script-cwd\n'
  await writeFile(join(repository, 'Makefile'), makefile)
  git(repository, 'add', 'Makefile')
  git(repository, 'commit', '-m', 'Add fixture project script')
  git(repository, 'worktree', 'add', '-b', 'script-fixture', linked)
  const nested = { id: 'nested-fixture', path: join(repository, 'nested-script-project') }
  await mkdir(nested.path)
  if ((await projectScriptLocations(client, nested, undefined, [])).length !== 1)
    throw new Error('A linked checkout missing the project directory was offered for a script.')
  await mkdir(join(linked, 'nested-script-project'))
  if (!(await projectScriptLocations(client, nested, undefined, [])).some(row => row.name === 'script-fixture'))
    throw new Error('The nested project did not become available in the linked checkout.')
  const script = (await discoverProjectScripts(client, repository)).find((row) => row.name === 'smoke')
  const locations = await projectScriptLocations(client, { id: 'script-fixture', path: repository }, undefined, [])
  const location = locations.find((row) => row.name === 'script-fixture')
  if (!script || !location || await realpath(location.path) !== await realpath(linked))
    throw new Error('Could not discover the script and its linked checkout.')
  for (const [command, cwd, other] of [
    [script, location.path, repository],
    ['pwd -P > script-cwd', repository, linked],
  ] as const) {
    const proof = join(cwd, 'script-cwd')
    let failure: string | undefined
    const terminal = new TerminalSession(client, crypto.randomUUID(), undefined, cwd, {
      output() {},
      exit() { failure = 'The script terminal exited before reporting its checkout.' },
      error(message) { failure = message },
    }, false, projectScriptCommand(command))
    try {
      await terminal.open(80, 24)
      const deadline = Date.now() + 5000
      // Redirection creates the file before pwd writes its result.
      let result = ''
      while (!failure && Date.now() < deadline) {
        if (existsSync(proof)) result = await readFile(proof, 'utf8')
        if (result.endsWith('\n')) break
        await Bun.sleep(25)
      }
      if (failure) throw new Error(failure)
      if (!result) throw new Error('The project script did not report its checkout.')
      if (result.trimEnd() !== await realpath(cwd) || existsSync(join(other, 'script-cwd')))
        throw new Error('The project script did not run in the expected checkout.')
    } finally {
      await terminal.close()
    }
    await rm(proof)
  }
}

async function checkSavedSshCommand(source: WakuClient, remote: WakuClient, owner: string, cwd: string) {
  const command = codeBlockCommand('bash', 'pwd -P >> .command-cwd')
  if (!command) throw new Error('Could not prepare a saved command.')
  command.name = 'Remote checkout'
  command.icon = 'git_branch'
  const current = () => source.connected && remote.connected
  await changeCustomCommand(source, command, null, current)
  const dock = remoteDock({}, owner, cwd)
  const proof = join(cwd, '.command-cwd')
  try {
    await launchSavedCommand(source, command, current, saved => dock.runSavedCommand(saved))
    const pane = dock.state.panes[0]
    if (dock.state.visible || !pane?.command || pane.command.icon !== command.icon)
      throw new Error('The saved SSH command did not open in the background.')
    if ((await loadCustomCommands(remote)).some(item => item.id === command.id))
      throw new Error('The desktop command was copied into remote settings.')
    let failure: string | undefined
    const terminal = new TerminalSession(remote, pane.id, owner, pane.cwd, {
      output() {},
      error(message) { failure = message },
      exit() { failure = 'The SSH command exited early.' },
    }, false, pane.command)
    try {
      await terminal.open(80, 24)
      const deadline = Date.now() + 10000
      while (!failure && !existsSync(proof) && Date.now() < deadline) await Bun.sleep(25)
      if (failure || (await readFile(proof, 'utf8')) !== (await realpath(cwd)) + '\n')
        throw new Error(failure ?? 'The saved command ran outside the remote worktree.')
    } finally {
      await terminal.close()
    }
  } finally {
    await rm(proof, { force: true })
    await changeCustomCommand(source, null, command, current)
  }
}

async function checkCommandTerminal(client: WakuClient, owner: string) {
  const id = crypto.randomUUID()
  const cwd = join(data, 'runnable-code')
  await mkdir(cwd)
  const proof = join(cwd, 'command-log')
  const command = codeBlockCommand('bash', '[[ -n "$BASH_VERSION" ]] && printf "ran\\n" >> command-log')
  if (!command) throw new Error('Could not prepare the Bash code block fixture.')
  const current = () => client.connected
  await changeCustomCommand(client, command, null, current)
  const edited = { ...command, name: 'Smoke command', icon: 'command' as const }
  await changeCustomCommand(client, edited, command, current)
  await rejects(changeCustomCommand(client, null, command, current), /changed elsewhere/)
  await rejects(
    changeCustomCommand(client, { ...edited, id: crypto.randomUUID() }, null, current),
    /already uses that name/,
  )
  const savedCommand = (await loadCustomCommands(client)).find((item) => item.id === edited.id)
  if (!savedCommand || savedCommand.name !== edited.name || savedCommand.icon !== edited.icon ||
      savedCommand.script !== edited.script)
    throw new Error('The daemon did not preserve the edited command fields.')
  let error: string | undefined
  const events = {
    output() {},
    exit() { error = 'The command terminal exited early.' },
    error(message: string) { error = message },
  }
  const terminal = new TerminalSession(client, id, owner, cwd, events, false, savedCommand)
  try {
    await terminal.open(80, 24)
    const deadline = Date.now() + 5000
    while (!error && !existsSync(proof) && Date.now() < deadline) await Bun.sleep(25)
    if (error || await readFile(proof, 'utf8') !== 'ran\n')
      throw new Error(error ?? 'The code block did not run in Bash at the expected directory.')
    terminal.detach()
    const storage = fixtureStorage()
    const owners = [{ id: owner }]
    writeTerminalLayout(storage, 'local', {
      terminals: [{
        id, owner, cwd, command: savedCommand, customTitle: edited.name,
        title: 'Terminal', shell: initialTerminalShell(cwd, true), error: null, exited: false,
      }],
      groups: [], selected: id, expanded: true,
    }, owners)
    const [tab] = readTerminalLayout(storage, 'local', owners, () => false).terminals
    if (!tab?.resume || !tab.commandTerminal || tab.command || tab.commandIcon !== edited.icon ||
        tab.customTitle !== edited.name)
      throw new Error('The restored local command lost its display identity or retained a script.')
    const resumed = new TerminalSession(client, tab.id, tab.owner, tab.cwd, events, tab.resume, tab.command)
    try {
      await resumed.open(80, 24)
      await resumed.write(new TextEncoder().encode('touch resumed\n'))
      const deadline = Date.now() + 5000
      while (!error && !existsSync(join(cwd, 'resumed')) && Date.now() < deadline) await Bun.sleep(25)
      if (error || !existsSync(join(cwd, 'resumed')) || await readFile(proof, 'utf8') !== 'ran\n')
        throw new Error(error ?? 'Reattaching did not preserve the shell without replaying the script.')
    } finally {
      await resumed.close()
    }
    await checkClosedCommand(client, id, owner, cwd)
  } finally {
    await terminal.close()
    await changeCustomCommand(client, null, savedCommand, current)
  }
}

const searchPhrase = '😀search-boundary'
const searchFixture = 'x'.repeat(65535) + searchPhrase.repeat(601)

async function checkRetainedSearch(client: WakuClient, task: AgentSession) {
  const request = { sessionId: task.id, query: searchPhrase }
  const first = await client.request({ type: 'findTranscript', request })
  if (first.type !== 'transcriptFind') throw new Error('Expected a transcript search response.')
  if (first.result.matches.length !== 200 || first.result.matches[0]?.offset !== 65535 ||
      first.result.complete || !first.result.cursor)
    throw new Error(
      `Expected 200 retained hits starting at byte 65535 with a cursor, got ${first.result.matches.length} at ${first.result.matches[0]?.offset}.`,
    )
  const found = await findRetainedTranscript(client, task.id, searchPhrase, () => true)
  if (!found?.complete || found.matches.length !== 601)
    throw new Error('Retained search did not resume beyond the first 500 occurrences.')
  const match = found.matches[600]!
  if (match.offset !== 65535 + 600 * new TextEncoder().encode(searchPhrase).length)
    throw new Error('The last occurrence had the wrong UTF-8 offset.')
  const store = createTranscriptStore()
  await store.open(client, task.id, match)
  const data = store.data
  if (store.error || data?.kind !== 'window' || !data.window.entries.some(({ data }) =>
    data.kind === 'message' && data.message.id === match.entryId && data.message.content === searchFixture,
  )) throw new Error('Opening a retained search result did not load through the selected phrase.')
}

async function checkParkedTranscript(client: WakuClient, task: AgentSession) {
  const store = createTranscriptStore()
  const recent = task.messages.at(-1)!
  const older = task.messages[0]!
  let around: string | undefined
  let missing = false
  async function restore(entryId: string) {
    around = undefined
    missing = false
    await store.openParked(client, task.id, { kind: 'row', key: '', entryId, viewOffset: -18 },
      (id) => { around = id },
      () => { missing = true },
    )
    const data = store.data
    if (data?.kind !== 'window' || data.window.entries.length > 64 || store.error)
      throw new Error('Parked transcript did not load a bounded window.')
    return data.window
  }
  const latest = await restore(recent.id)
  if (around || missing || !latest.hasMoreBefore ||
      !latest.entries.some((entry) => entry.data.kind === 'message' && entry.data.message.id === recent.id))
    throw new Error('The recent anchor did not retain the latest transcript window.')
  const historical = await restore(older.id)
  if (around !== older.id || missing || store.targetMessage !== older.id ||
      !historical.entries.some((entry) => entry.data.kind === 'message' && entry.data.message.id === older.id))
    throw new Error('The older anchor did not restore its historical transcript window.')
  await restore(crypto.randomUUID())
  if (!missing || store.targetMessage !== null || store.loading)
    throw new Error('A deleted anchor did not finish falling back to the latest transcript.')
}

function simulateMissingIndexedCheckpoint(task: AgentSession) {
  // The fixture daemon is stopped. Keep session_details intact and undo only
  // the migration marker and the indexed field that earlier builds omitted.
  const db = new Database(join(data, 'app.db'), { create: false })
  try {
    return db.transaction(() => {
      const repairedMigration = db.run("DELETE FROM migrations WHERE tag = '0043_repair_indexed_checkpoints'")
      const removedCheckpoint = db.run(
        "UPDATE transcript_turns SET data = json_remove(data, '$.checkpoint') WHERE session_id = ?",
        [task.id],
      )
      const head = db.query<{ revision: number }, [string]>(
        'SELECT revision FROM transcript_heads WHERE session_id = ?',
      ).get(task.id)
      if (repairedMigration.changes !== 1 || removedCheckpoint.changes !== 1 || !head)
        throw new Error('Could not prepare the pre-repair checkpoint fixture.')
      return head.revision
    })()
  } finally {
    db.close()
  }
}

async function checkRepairedCheckpoint(client: WakuClient, task: AgentSession, revision: number) {
  const window = await client.request({
    type: 'readTranscriptWindow',
    request: { sessionId: task.id, target: { kind: 'latest' }, maxEntries: 8, maxBytes: 4096 },
  })
  const turn = task.turns[0]!
  const indexed = window.type === 'transcriptWindow' &&
    window.window.turns.find((entry) => entry.id === turn.id)
  if (window.type !== 'transcriptWindow' || window.window.revision !== revision ||
      !indexed || indexed.checkpoint?.git_ref !== turn.checkpoint?.git_ref ||
      indexed.checkpoint?.files[0]?.path !== 'unstaged.txt')
    throw new Error('The bundled daemon did not preserve the repaired checkpoint and revision.')
  await checkLastTurnSource(client, task)
  console.log('Last turn selected the repaired checkpoint by bounded read and legacy hydration.')
}

const legacyTaskDraft = 'Unsent GPUI follow-up\nKeep the café example.'
const legacyProjectDraft = 'Unsent GPUI new task'
const interruptedDraft = legacyTaskDraft + '\nSaved before interruption.'
const recoveredTaskDraft = interruptedDraft + '\nRecovered in GPUI.'
const updatedTaskDraft = recoveredTaskDraft + '\nEdited in One.'

// Preserve per-server grants without enabling the proxy, running an external
// program or contacting a service in the disposable upgrade store.
const upgradeServers: McpServerSetting[] = [
  {
    id: 'local-fixture', name: 'Local tools', providers: ['codex'],
    transport: 'stdio', command: '/usr/bin/false', args: ['--folder', 'Two words'],
    env: { FIXTURE_MODE: 'offline' },
  },
  {
    id: 'remote-fixture', name: 'Remote tools', providers: ['claude'],
    transport: 'http', url: 'https://fixture.invalid/mcp',
    headers: { 'X-Fixture': 'offline' },
  },
]

async function seedUpgradeServers(client: WakuClient) {
  const current = await client.request({ type: 'getSettings' })
  if (current.type !== 'settings') throw new Error('Could not read the GPUI integration settings.')
  const saved = await client.request({
    type: 'updateSettings',
    settings: { ...current.settings, integrations_enabled: false, mcp_servers: upgradeServers },
  })
  if (saved.type !== 'ack') throw new Error('Could not configure the GPUI integration fixture.')
}

async function checkUpgradeSettings(client: WakuClient, task: AgentSession, expected: string) {
  const current = await client.request({ type: 'getSettings' })
  if (current.type !== 'settings' || current.settings.integrations_enabled !== false ||
      !isDeepStrictEqual(current.settings.mcp_servers, upgradeServers))
    throw new Error('The integration opt-in, MCP servers or provider grants changed across the daemon switch.')
  const result = await loadTaskDrafts(client)
  if (!result.enabled) throw new Error('The composer drafts setting did not survive the daemon switch.')
  if (result.drafts.get(task.id)?.text !== expected ||
      result.drafts.get('new:' + task.project_id)?.text !== legacyProjectDraft)
    throw new Error('The task or new-task draft changed across the daemon switch.')
}

// A partially staged file has three distinct versions. A clean checkout
// or a comparison against HEAD alone cannot detect an index reset.
async function seedUpgradeWorktree(repository: string, task: AgentSession) {
  const path = join(data, 'upgrade-worktree')
  const branch = 'upgrade-topic'
  git(repository, 'worktree', 'add', '-b', branch, path)
  task.workspace = { kind: 'worktree', path, name: 'upgrade-worktree', branch, baseBranch: 'main', borrowed: true }
  await writeFile(join(path, 'staged.txt'), 'reviewed before upgrade\n')
  git(path, 'add', '--', 'staged.txt')
  await writeFile(join(path, 'staged.txt'), 'still editing\n')
  await writeFile(join(path, 'notes.txt'), 'untracked notes\n')
}

async function checkLegacyTask(client: WakuClient, legacy: ReturnType<typeof prepareNewTask>) {
  const hydrated = await client.request({ type: 'hydrateSession', sessionId: legacy.task.id })
  if (hydrated.type !== 'session' || hydrated.session?.project_id !== legacy.task.project_id ||
      !hydrated.session.messages.some((message) =>
        message.id === legacy.messageId && message.content === 'Task saved by the GPUI daemon'))
    throw new Error('The legacy task or its saved message did not survive the daemon switch.')
  const workspace = hydrated.session.workspace
  const cwd = join(data, 'upgrade-worktree')
  if (workspace?.kind !== 'worktree' || workspace.path !== cwd || workspace.adoptedBy ||
      !workspace.borrowed || workspace.branch !== 'upgrade-topic' || workspace.baseBranch !== 'main')
    throw new Error('The borrowed worktree lost its task binding during the daemon switch.')
  const { reviewed } = await loadCommitReview({
    client, cwd, base: workspace.baseBranch, task: hydrated.session, checkout: cwd,
    current: () => client.connected,
  })
  if (reviewed.branch !== workspace.branch ||
      reviewed.staged.map(file => file.path).join() !== 'staged.txt' ||
      !reviewed.unstaged.some(file => file.path === 'staged.txt') ||
      !reviewed.unstaged.some(file => file.path === 'notes.txt') ||
      git(cwd, 'show', 'HEAD:staged.txt') !== 'original\n' ||
      git(cwd, 'show', ':staged.txt') !== 'reviewed before upgrade\n' ||
      await readFile(join(cwd, 'staged.txt'), 'utf8') !== 'still editing\n' ||
      await readFile(join(cwd, 'notes.txt'), 'utf8') !== 'untracked notes\n')
    throw new Error('The upgraded worktree lost the staged, working or untracked changes.')
}

// Keep expectations independent of both daemon snapshots. A rollback can
// restore the right draft while silently dropping or duplicating queued work.
function upgradeQueue(task: AgentSession) {
  const seed: QueuedMessage = {
    id: crypto.randomUUID(), content: 'Queued by GPUI', source: 'user',
    created_at: Math.floor(Date.now() / 1000) - 1,
  }
  const discard = { ...seed, id: crypto.randomUUID(), content: 'Remove in One' }
  task.queued_messages = [seed, discard]
  const expected = task.queued_messages.map(({ id, content }) => ({ id, content }))
  return async (client: WakuClient, action?: 'append' | 'remove') => {
    const queue = createFollowUpStore(() => {}, async () => {}, async () => {})
    queue.setClient(client)
    try {
      await queue.refresh(task.id)
      const messages = queue.queues[task.id] ?? []
      if (messages.length !== expected.length || expected.some(({ id, content }, index) => {
        const message = messages[index]
        return message?.id !== id || message.content !== content
      })) throw new Error('The saved follow-up queue changed across a daemon switch.')
      if (action === 'remove') {
        // GPUI releases before setDesktopQueuedPrompt save the hydrated session.
        const view = await client.request({ type: 'hydrateSession', sessionId: task.id })
        if (view.type !== 'session' || !view.session) throw new Error('Missing rollback task.')
        const session = view.session
        session.queued_messages = session.queued_messages?.filter(row => row.id !== seed.id)
        const saved = await client.request({
          type: 'saveTaskState', projects: [], liveSessionIds: [task.id], sessions: [session], sessionTails: [],
        })
        if (saved.type !== 'taskStateSaved') throw new Error('Could not save the rollback queue.')
        expected.shift()
      } else if (action) {
        const content = 'Queued by One\nKeep café intact.'
        expected.push({ id: await queue.enqueue(task, content), content })
        // Exercise removal of an old client-owned row beside a durable one.
        await queue.remove(task.id, discard.id)
        expected.splice(1, 1)
      }
    } finally {
      queue.setClient(null)
    }
  }
}

// Simulate losing the first preview process after its first acknowledged
// draft edit. Keep the client attached and give the daemon no shutdown hook.
async function checkInterruptedUpgrade(
  previousExecutable: string,
  legacy: ReturnType<typeof prepareNewTask>,
  checkQueue: ReturnType<typeof upgradeQueue>,
) {
  let child: ReturnType<typeof spawnDaemon> | undefined
  const preview = makeDaemon(data, executable, process => { child = process })
  const client = await connect(preview)
  await checkLegacyTask(client, legacy)
  await checkUpgradeSettings(client, legacy.task, legacyTaskDraft)
  await checkQueue(client, 'append')
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  drafts.edit(legacy.task, interruptedDraft)
  if (!await closeRequests().ask(null, drafts.flushDirty) || drafts.drafts[legacy.task.id]?.dirty)
    throw new Error('Quit did not finish the last task draft save.')
  if (!child || !children.has(child)) throw new Error('The preview exited before interruption.')
  child.kill('SIGKILL')
  await child.exited
  if (child.signalCode !== 'SIGKILL') throw new Error('The preview was not interrupted.')
  client.disconnect()

  // Only one daemon may own the fixture. Reopen with the old writer first.
  const rollback = makeDaemon(data, previousExecutable)
  const previous = await connect(rollback)
  await checkLegacyTask(previous, legacy)
  await checkUpgradeSettings(previous, legacy.task, interruptedDraft)
  await checkQueue(previous, 'remove')
  await saveTaskDraft(previous, legacy.task, { text: recoveredTaskDraft })
  await checkUpgradeSettings(previous, legacy.task, recoveredTaskDraft)
  previous.disconnect()
  await rollback.stop()
  console.log('The GPUI daemon recovered and edited the acknowledged draft after an interrupted preview upgrade.')
}

async function checkMixedDormancy(client: WakuClient, tasks: AgentSession[]) {
  let generation = 0
  const context: ArchiveContext = {
    client, clientId: crypto.randomUUID(), generation: () => ++generation,
    current: () => client.connected, confirm: async () => false,
  }
  const dormant = (task: AgentSession) => sidebarTaskDormant(task, Math.floor(Date.now() / 1000), null)
  async function readSelection() {
    const state = await client.request({ type: 'loadTaskState' })
    if (state.type !== 'taskState') throw new Error('Missing Dormant catalog.')
    return tasks.map(task => {
      const row = state.sessions.find(item => item.id === task.id)
      if (!row || row.archived_at != null) throw new Error('Dormant action lost a task.')
      return row
    })
  }
  await sweepTask(context, tasks[0]!, null)
  const mixed = await readSelection()
  const menu = sidebarDormancyTargets(mixed, dormant, archivableTask)
  if (menu.restore.length !== 1 || menu.restore[0] !== mixed[0] ||
      menu.sweep.length !== 1 || menu.sweep[0] !== mixed[1])
    throw new Error('Incorrect mixed selection actions.')
  for (const task of menu.sweep) await sweepTask(context, task, null)
  const swept = await readSelection()
  if (!swept.every(dormant) || swept[0]!.metadata_revision !== mixed[0]!.metadata_revision)
    throw new Error('Move to Dormant changed the wrong tasks.')
  for (const task of menu.restore) await restoreDormantWorkspace(context, task, null)
  const restored = await readSelection()
  if (dormant(restored[0]!) || !dormant(restored[1]!) ||
      restored[1]!.metadata_revision !== swept[1]!.metadata_revision)
    throw new Error('Restore changed a task outside its original selection.')
  console.log('Mixed Dormant actions preserved the other task and its revision.')
}

async function checkRemoteArchiveBatch(client: WakuClient, project: Project, address: string) {
  const tasks = ['First archive', 'Second archive'].map(title => {
    const { task } = prepareNewTask(newTask(project.id), title)
    task.title = title
    task.status = 'idle'
    task.turns = task.turns.map(turn => ({ ...turn, status: 'completed' }))
    return task
  })
  const ids = tasks.map(task => task.id)
  const saved = await client.request({
    type: 'saveTaskState', projects: [project], sessions: tasks, liveSessionIds: ids, sessionTails: [],
  })
  if (saved.type !== 'taskStateSaved') throw new Error('Could not seed the remote archive batch.')
  const remotes = createRemoteDaemons()
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  const host = { id: 'archive', name: 'Archive remote', transport: { kind: 'direct' as const, address, token } }
  const batch = createArchiveBatch()
  const report = (message: string) => { throw new Error(message) }
  try {
    remotes.setHosts([host])
    await remotes.connect(host.id)
    for (const id of ids) {
      const row = catalogs.remoteSidebarTasks().find(row => row.task.id === id)
      if (!row) throw new Error('Missing remote task before archive.')
      const owner = catalogs.archives.forTask(row.target)
      const receipt = await owner(row.task as AgentSession, false, async () => false, () => true, report)
      if (!receipt) throw new Error('Remote archive returned no receipt.')
      batch.record([receipt], owner, batch.receipts)
    }
    const pending = remainingArchiveReceipts(batch.receipts, batch.remoteOwner?.sessions())
    if (pending.length !== ids.length || pending.some((task, index) => task.id !== ids[index]) ||
        catalogs.remoteSidebarTasks().some(row => ids.includes(row.task.id)))
      throw new Error('Remote archive did not retain both receipts in order.')
    const source = pending[0]!
    const identity = remotes.identityFor(host.id)!
    const remote = remotes.clientFor(host.id)
    if (!remote) throw new Error('Missing remote source client.')
    const inspection = remoteManagedInspection(remotes, {
      hostId: host.id, name: host.name, identity, client: remote, rows: [], chats: managedChats(remote),
    }, source.id)
    if (!inspection?.inspection || !await catalogs.selection.select(inspection))
      throw new Error('Could not inspect the archived Counsel source.')
    const { transcript, live } = catalogs.selection
    const deadline = Date.now() + 5000
    while (transcript.loading && Date.now() < deadline) await Bun.sleep(25)
    const data = transcript.data
    if (live.taskId || data?.kind !== 'window' || data.window.sessionId !== source.id ||
        !data.window.entries.some(entry => entry.data.kind === 'message' &&
          entry.data.message.id === tasks[0]!.messages[0]!.id))
      throw new Error('Inspection did not open the saved transcript without a runtime.')
    const reader = catalogs.selection.inspection
    if (!reader?.client || reader.identity !== identity || reader.client !== remotes.clientFor(host.id))
      throw new Error('Inspection search is not bound to its original remote client.')
    const message = tasks[0]!.messages[0]!.id
    catalogs.selection.reveal(message, catalogs.selection.captureVisit(host.id, source.id, reader.client))
    const landing = catalogs.selection.landingTranscript
    while (landing.loading && Date.now() < deadline) await Bun.sleep(25)
    if (landing.data?.kind !== 'window' || landing.data.window.sessionId !== source.id ||
        !landing.data.window.entries.some(entry => entry.data.kind === 'message' && entry.data.message.id === message))
      throw new Error('Inspection could not navigate to a saved message.')
    const history = createDesktopNavigationHistory()
    function recordInspection() {
      const { inspection, state } = catalogs.selection
      if (!inspection || !state.sessionId || !state.hostId) throw new Error('Missing remote inspection.')
      history.visit({
        kind: 'remote', id: state.sessionId, hostId: state.hostId, identity: inspection.identity,
        inspection: { projectId: inspection.projectId, ...inspection.receipt },
      })
    }
    recordInspection()
    if (!await catalogs.selection.select(remoteTaskVisit(host.id, identity, pending[1]!, 'inspect')))
      throw new Error('Could not inspect a second archived task.')
    recordInspection()
    for (const direction of [-1, 1] as const) {
      const entry = history.begin(direction, item => item.kind === 'remote' && !!catalogs.remoteHistoryTarget(item))
      const target = entry?.kind === 'remote' ? catalogs.remoteHistoryTarget(entry) : null
      if (!target?.inspection || !await catalogs.selection.select(target))
        throw new Error('History failed to revisit the archived transcript.')
      const until = Date.now() + 5000
      while (transcript.loading && Date.now() < until) await Bun.sleep(25)
      if (live.taskId || transcript.data?.kind !== 'window' ||
          transcript.data.window.sessionId !== ids[direction === -1 ? 0 : 1])
        throw new Error('History activated a runtime or opened the wrong transcript.')
      recordInspection()
    }
    console.log('Back and Forward revisited both remote archived transcripts.')
    const inspected = await client.request({ type: 'loadTaskState' })
    const unchanged = inspected.type === 'taskState' && inspected.sessions.find(row => row.id === source.id)
    if (!unchanged || unchanged.archived_at !== source.archived_at ||
        unchanged.metadata_revision !== source.metadata_revision || catalogs.remoteTaskDirectory(inspection))
      throw new Error('Inspecting an archived task changed its receipt or exposed a working directory.')
    console.log('Archived remote source opened without activating or restoring the task.')
    for (const receipt of pending) {
      const owner = batch.remoteFor(receipt)
      if (!owner) throw new Error('Lost the remote task restore callback.')
      const restored = await owner(receipt, true, async () => false, () => true, report)
      if (!restored || restored.id !== receipt.id || restored.archived_at != null ||
          restored.metadata_revision !== (receipt.metadata_revision ?? 0) + 1)
        throw new Error('Remote Undo did not restore the expected task exactly once.')
      batch.forget([restored], owner.identity)
    }
    const state = await client.request({ type: 'loadTaskState' })
    if (catalogs.selection.state.sessionId || batch.receipts.length || state.type !== 'taskState' ||
        ids.some(id => state.sessions.filter(task => task.id === id && task.archived_at == null).length !== 1 ||
          catalogs.remoteSidebarTasks().filter(row => row.task.id === id).length !== 1))
      throw new Error('Remote Undo did not restore both tasks to the catalog and sidebar.')
    console.log('Remote archive batch restored both tasks exactly once.')
    await checkMixedDormancy(client, ids.map(id => state.sessions.find(task => task.id === id)!))
  } finally {
    catalogs.dispose()
    await remotes.stop()
  }
}

async function checkArchivedSettings(client: WakuClient, project: Project) {
  const { task, messageId } = prepareNewTask(newTask(project.id), 'Archived transcript needle')
  task.title = 'Fixture'
  task.status = 'idle'
  task.turns = task.turns.map(turn => ({ ...turn, status: 'completed' }))
  const saved = await client.request({
    type: 'saveTaskState', projects: [project], sessions: [task], liveSessionIds: [task.id], sessionTails: [],
  })
  if (saved.type !== 'taskStateSaved') throw new Error('Could not seed archived settings.')
  let generation = 0
  const context: ArchiveContext = {
    client, clientId: crypto.randomUUID(), generation: () => ++generation,
    current: () => client.connected, confirm: async () => false,
  }
  async function catalog() {
    const state = await client.request({ type: 'loadTaskState' })
    if (state.type !== 'taskState') throw new Error('No archive catalog.')
    return state.sessions
  }
  const initial = (await catalog()).find(row => row.id === task.id)
  if (!initial || !await archiveTask(context, initial)) throw new Error('Could not archive the settings task.')
  const tasks = await catalog()
  const { rows } = archivedCatalog([{ client, tasks, current: context.current, selected: () => null }], () => project.name)
  const row = rows.find(item => item.task.id === task.id)
  const { hits } = await searchArchive(rows, 'needle')
  if (!row || hits.get(row.key)?.message_id !== messageId)
    throw new Error('Archive search did not recover the saved transcript.')
  const inspection = localInspectionFor(row.task)
  if (!inspection) throw new Error('No archived local source receipt.')
  const store = createTranscriptStore()
  try {
    await store.open(client, inspection.id, messageId)
    const saved = store.data
    if (saved?.kind !== 'window' || saved.window.sessionId !== inspection.id ||
        !saved.window.entries.some(entry => entry.data.kind === 'message' && entry.data.message.id === messageId) ||
        !(await catalog()).some(task => matchesInspection(task, inspection)))
      throw new Error('Local archive inspection lost the requested message or changed the receipt.')
  } finally {
    store.clear()
  }
  const restored = await undoTaskArchive(context, row.task)
  if (matchesInspection(restored, inspection)) throw new Error('The old inspection survived restore.')
  await rejects(removeArchivedTask(context, row.task), /changed elsewhere/)
  const archived = await archiveTask(context, restored)
  if (!archived) throw new Error('Could not archive the recovered settings task.')
  const current = await catalog()
  if (current.some(task => matchesInspection(task, inspection))) throw new Error('An inspection followed a later archive.')
  console.log('Local archive inspection preserved its message and expired after restore.')
  const sources = () => [{ ...row.source, tasks: current }]
  await rejects(resolvePaletteArchive(row, sources), /changed/)
  const [choice] = unarchiveResults('Fixture', current, [project], new Map())
  if (!choice || choice.id !== task.id) throw new Error('Palette lost the rearchived task.')
  const target = await resolvePaletteArchive(choice, sources)
  const fromPalette = await undoTaskArchive(context, target.task)
  const final = await archiveTask(context, fromPalette)
  if (!final) throw new Error('Could not rearchive the palette task.')
  await removeArchivedTask(context, final)
  if ((await catalog()).some(item => item.id === task.id))
    throw new Error('Removed task remained in the archive.')
  console.log('Bundled daemon passed archived transcript search, Settings and palette restore, stale receipt rejection and removal.')
}

async function checkSshPrompts(directory: string, reconnect: () => Promise<WakuClient>) {
  const queueDirectory = join(directory, 'stopped-queue')
  await mkdir(queueDirectory)
  const queueRepository = join(queueDirectory, 'project')
  await createRepository(queueRepository)
  const verifyQueue = await checkStoppedQueue(
    await reconnect(), queueDirectory, queueRepository, fixtureStorage(), reconnect,
  )
  await verifyQueue(await reconnect())
  console.log('SSH reconnect recovered a selected follow-up and steer after lost replies without replay.')
  const firstRepository = join(directory, 'first-prompt')
  await createRepository(firstRepository)
  await checkRemoteFirstPrompt(
    await reconnect(), directory, firstRepository, fixtureStorage(), reconnect,
  )
}

async function checkSshSuite(local: WakuClient, task: AgentSession, project: Project) {
  for (const release of ['missing', 'valid', 'bad-checksum'] as const)
    await checkSshRemote(resolve(bundle), task, project, release, async (client, directory, reconnect, openSibling) => {
      client = await checkSshCommitDisconnect(client, directory, reconnect, task.id, project.id)
      await checkProjectSwitch(client, directory)
      await checkNestedProject(client, join(directory, 'nested-review'), false)
      const repository = join(directory, 'git-review')
      const worktree = join(directory, 'git-review-worktree')
      await createRepository(repository)
      git(repository, 'worktree', 'add', '-b', 'smoke-worktree', worktree)
      await checkWorktreeCommit(client, repository, {
        client, cwd: worktree, base: 'main', task: null, checkout: worktree,
        current: () => client.connected,
      })

      const rewindBranch = 'smoke-rewind'
      const rewindCheckout = join(directory, 'rewind-worktree')
      git(repository, 'worktree', 'add', '-b', rewindBranch, rewindCheckout, 'main')
      const rewindProject = { ...project, id: crypto.randomUUID(), path: repository }
      const { task: prepared } = prepareNewTask(newTask(rewindProject.id), 'Rewind over SSH')
      const rewindTask: AgentSession = {
        ...prepared,
        status: 'idle',
        messages: [...prepared.messages, {
          id: crypto.randomUUID(),
          turn_id: prepared.turns[0]!.id,
          role: 'assistant',
          content: searchFixture,
          created_at: project.created_at + 1,
          streaming: false,
        }],
        turns: prepared.turns.map((turn) => ({ ...turn, status: 'completed' })),
        workspace: {
          kind: 'worktree', path: rewindCheckout, name: rewindBranch,
          branch: rewindBranch, baseBranch: 'main',
        },
      }
      const seeded = await client.request({
        type: 'saveTaskState', projects: [rewindProject], sessions: [rewindTask],
        liveSessionIds: [rewindTask.id], sessionTails: [],
      })
      if (seeded.type !== 'taskStateSaved')
        throw new Error('Could not seed the SSH rewind task.')
      await checkSavedSshCommand(local, client, rewindTask.id, rewindCheckout)
      console.log('Saved desktop command ran in the SSH worktree without changing remote settings.')
      const siblingHead = git(worktree, 'rev-parse', 'HEAD')
      await checkRetainedSearch(client, rewindTask)
      await checkRewind(client, rewindTask, rewindCheckout)
      const afterRewind = await client.request({
        type: 'findTranscript',
        request: { sessionId: rewindTask.id, query: searchPhrase },
      })
      if (afterRewind.type !== 'transcriptFind' || !afterRewind.result.complete ||
          !afterRewind.result.indexComplete || afterRewind.result.matches.length)
        throw new Error('SSH search did not confirm removal of the rewound reply.')
      if (git(worktree, 'rev-parse', 'HEAD') !== siblingHead || git(worktree, 'status', '--porcelain'))
        throw new Error('SSH rewind changed the sibling worktree.')

      const verifyForkAndRewind = await checkResponseFork(client, rewindProject, directory, git, reconnect)
      const verifyRecovery = await verifyForkAndRewind(await reconnect())
      const recovered = await reconnect()
      await verifyRecovery(recovered)
      await checkRemoteCodeBlock(recovered, {}, rewindTask.id, rewindCheckout, reconnect)
      await checkTerminal(await reconnect(), directory, reconnect)
      await checkInterruptedTerminalReplay(await reconnect(), directory)
      await checkTerminalExit(await reconnect(), directory, reconnect)
      await checkBaseChange(await reconnect(), repository, rewindProject, rewindTask, reconnect, directory)
      const attentionDirectory = join(directory, 'attention')
      await mkdir(attentionDirectory)
      const attentionCheckout = join(attentionDirectory, 'project')
      await createRepository(attentionCheckout)
      await checkAttention(await reconnect(), attentionDirectory, attentionCheckout, reconnect, openSibling)
      await checkSshPrompts(directory, reconnect)
    })
  console.log('Bundled daemon passed packaged SSH release download, checksum rejection, upload fallback, askpass, project drafts, approvals, required input and first prompt recovery across reconnect, linked worktree Git review, archive restoration with and without edits, landing reconnect and cancellation, retained search before and after rewind, lost response fork reply recovery, provider rewind and draft restoration, command and interactive terminal reattachment, delayed checkout input, and cleanup checks.')
}

async function checkProjectSwitch(client: WakuClient, directory: string) {
  const root = join(directory, 'switch-source')
  const checkout = join(directory, 'switch-target')
  await createRepository(root)
  const browser = createProjectBrowser(client)
  const stop = browser.listen()
  let to: Project | undefined
  try {
    await browser.browse(checkout)
    if (!browser.state.error || browser.state.directory)
      throw new Error('A missing checkout left a selectable directory.')
    git(root, 'worktree', 'add', '-b', 'switch-target', checkout)
    await browser.browse(browser.state.entered)
    to = await browser.open((path, active) => addProject(client, path, false, active))
  } finally {
    stop()
  }
  if (!to || to.path !== await realpath(checkout))
    throw new Error('Retrying the directory picker did not register the resolved checkout.')
  const from = await addProject(client, root)
  const { task } = prepareNewTask(newTask(from.id), 'Move this transcript')
  task.status = 'idle'
  task.workspace = { kind: 'local' }
  task.turns = task.turns.map(turn => ({ ...turn, status: 'completed' }))
  await client.request({
    type: 'saveTaskState', projects: [], sessions: [task], sessionTails: [], liveSessionIds: [task.id],
  })
  const load = async () => {
    const reply = await client.request({ type: 'hydrateSession', sessionId: task.id })
    if (reply.type !== 'session' || !reply.session) throw new Error('Missing project switch task.')
    return reply.session
  }
  const original = await load()
  const current = () => client.connected
  let saves = 0
  let refreshes = 0
  const interrupted = {
    get connected() { return client.connected },
    async request(...args: Parameters<WakuClient['request']>) {
      const reply = await client.request(...args)
      if (args[0].type === 'saveTaskState' && reply.type === 'taskStateSaved') {
        saves++
        throw new Error('Dropped task move reply.')
      }
      return reply
    },
  } as WakuClient
  const source = {
    client: interrupted, projects: [from, to], sessions: [original], current,
    refresh() { refreshes++ },
  }
  const target = { source, project: to, label: to.name, key: to.id, recent: 0 }
  const result = await switchTaskProject(interrupted, original, target, false, current)
  const moved = await load()
  const notices = moved.messages.filter(message =>
    message.notice?.type === 'status' && message.notice.kind === 'projectSwitched')
  if (result !== 'moved' || saves !== 1 || refreshes !== 1 || moved.project_id !== to.id ||
      moved.workspace_move?.to !== to.path || notices.length !== 1 ||
      moved.messages[0]?.id !== original.messages[0]?.id)
    throw new Error('Lost move reply did not preserve a single project switch and transcript.')
  console.log('Recovered one task move between checkouts with its original transcript after reply loss.')
}

async function checkProjectlessRegistration() {
  const home = join(data, 'projectless-home')
  await mkdir(home)
  const daemon = makeDaemon(home)
  const client = await connect(daemon)
  const request = client.request.bind(client)
  let creates = 0
  let writes = 0
  client.request = async (...args) => {
    const command = args[0]
    if (command.type === 'workspace' && command.operation.type === 'createProjectlessWorkspace')
      creates++
    const response = await request(...args)
    if (command.type === 'saveTaskState' && response.type === 'taskStateSaved') {
      writes++
      throw new Error('Dropped project registration reply.')
    }
    return response
  }
  const project = await createProjectlessProject(client, () => client.connected)
  if (!project || creates !== 1 || writes !== 1)
    throw new Error('Projectless recovery must create and register exactly once.')
  await setFixtureDrafts(client, true)
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  const target = composerDraftTarget({ id: crypto.randomUUID() }, project.id)
  for (const prompt of ['First link', 'Second link']) {
    const previous = drafts.drafts[target.id]?.draft.text ?? ''
    drafts.edit(target, appendDeepLinkPrompt(previous, prompt))
    await drafts.save(target)
  }
  drafts.setClient(null)
  client.disconnect()
  await daemon.stop()
  const replacement = makeDaemon(home)
  const restarted = await connect(replacement)
  const state = await restarted.request({ type: 'loadTaskState' })
  if (state.type !== 'taskState' || !isProjectlessPath(project.path, state.projectlessRoot) ||
      state.projects.filter(row => row.path === project.path).length !== 1 ||
      !state.projects.some(row => row.id === project.id && row.path === project.path))
    throw new Error('The recovered projectless workspace did not survive restart.')
  const restored = await loadComposerDrafts(restarted)
  if (restored.new_sessions?.[project.id]?.text !== 'First link\n\nSecond link')
    throw new Error('The recovered projectless draft lost or duplicated linked prompts.')
  restarted.disconnect()
  await replacement.stop()
  console.log('One projectless registration and both linked prompts survived reply loss and restart.')
}

async function runSmoke() {
  const repository = join(data, 'repository')
  await createRepository(repository)
  const project: Project = {
    id: crypto.randomUUID(),
    name: 'Smoke workspace',
    path: repository,
    created_at: Math.floor(Date.now() / 1000),
    temporary: false,
    starred: false,
    submissions_enabled: false,
  }
  if (rewindOnly) {
    const first = makeDaemon()
    const client = await connect(first)
    const forked = await checkResponseFork(client, await addProject(client, repository), data, git)
    client.disconnect()
    await first.stop()

    const second = makeDaemon()
    const observer = await connect(second)
    const recovered = await forked(observer)
    observer.disconnect()
    await second.stop()

    const third = makeDaemon()
    const reader = await connect(third)
    await recovered(reader)
    reader.disconnect()
    await third.stop()
    console.log('Bundled daemon passed fork, provider rewind, checkout mismatch and draft recovery across restarts.')
    return
  }
  if (moveOnly || !focused) {
    const app = process.env.GODDARD_ONE_SMOKE_ROLLBACK_APP
    for (const scenario of ['project-switch', 'accepted', 'uncertain']) {
      const home = join(data, scenario)
      await mkdir(home)
      const checkout = join(home, 'repository')
      await createRepository(checkout)
      let owner: ReturnType<typeof makeDaemon> | undefined
      const switchDaemon = async (previous = false) => {
        await owner?.stop()
        const legacyApp = previous && app
        owner = makeDaemon(home, legacyApp ? join(resolve(legacyApp), 'Contents/MacOS/Goddard') : executable)
        const client = await connect(owner, !legacyApp)
        // Match the One desktop's initial compact subscription before loading task state.
        if (!legacyApp && client.taskViewsAvailable) {
          const response = await client.request({
            type: 'setTaskView', detail: false, generation: 1, payloads: { kind: 'compact' },
          })
          if (response.type !== 'ack') throw new Error('Could not start the One task view.')
        }
        return client
      }
      try {
        if (scenario === 'project-switch') {
          const destination = join(home, 'destination')
          await createRepository(destination)
          await checkProjectSwitchRestart(home, checkout, destination, switchDaemon, () => connect(owner!))
        } else {
          const initial = await switchDaemon(true)
          await checkMovedPrompts(home, checkout, initial, switchDaemon, scenario === 'uncertain', !!app)
        }
      } finally {
        await owner?.stop()
      }
      console.log('Moved task survived daemon switches:', scenario)
    }
    if (moveOnly && process.env.GODDARD_ONE_SMOKE_SSH === '1') {
      const { task } = prepareNewTask(newTask(project.id), 'SSH move fixture')
      task.status = 'idle'
      task.turns = task.turns.map(turn => ({ ...turn, status: 'completed' }))
      await checkSshRemote(resolve(bundle), task, project, 'valid', async (client, directory, reconnect) => {
        const checkout = join(directory, 'move-source')
        await createRepository(checkout)
        await checkMovedPrompts(directory, checkout, client, () => reconnect('restart'), true, false)
      })
      console.log('OpenSSH preserved branch, base and pending move notice across remote daemon restarts.')
    }
    if (moveOnly) return
  }
  if (remoteOnly || !focused) {
    const { task } = prepareNewTask(newTask(project.id), 'Reconnect smoke fixture')
    task.status = 'idle'
    task.turns = task.turns.map(turn => ({ ...turn, status: 'completed' }))
    await checkDirectReconnect(project, task)
    if (remoteOnly) {
      if (process.env.GODDARD_ONE_SMOKE_SSH === '1')
        await checkSshRemote(resolve(bundle), task, project, 'missing')
      return
    }
  }
  if (sshOnly) {
    const { task } = prepareNewTask(newTask(project.id), 'SSH smoke fixture')
    task.status = 'idle'
    task.turns = task.turns.map(turn => ({ ...turn, status: 'completed' }))
    const daemon = makeDaemon()
    const local = await connect(daemon)
    try {
      await checkSshSuite(local, task, project)
    } finally {
      local.disconnect()
      await daemon.stop()
    }
    return
  }
  if (automationsOnly || !focused) {
    const home = join(data, 'automations-home')
    await mkdir(home)
    const daemon = makeDaemon(home)
    try {
      await checkAutomations(daemon, home)
    } finally {
      await daemon.stop()
    }
    if (automationsOnly) {
      if (process.env.GODDARD_ONE_SMOKE_SSH === '1') {
        const { task } = prepareNewTask(newTask(project.id), 'SSH automation fixture')
        task.status = 'idle'
        task.turns = task.turns.map(turn => ({ ...turn, status: 'completed' }))
        await checkSshRemote(resolve(bundle), task, project, 'missing')
      }
      return
    }
  }
  if (projectsOnly || !focused) {
    const home = join(data, 'project-switch-home')
    await mkdir(home)
    const daemon = makeDaemon(home)
    const client = await connect(daemon)
    await checkProjectSwitch(client, home)
    client.disconnect()
    await daemon.stop()
  }
  if (projectlessOnly || projectsOnly || !focused) {
    await checkProjectlessRegistration()
    if (projectlessOnly || projectsOnly) return
  }
  if (archiveOnly || !focused) {
    const home = join(data, 'archive-settings-home')
    await mkdir(home)
    const daemon = makeDaemon(home)
    const client = await connect(daemon)
    await checkArchivedSettings(client, project)
    await checkRemoteArchiveBatch(client, project, (await daemon.start()).address)
    client.disconnect()
    await daemon.stop()
    if (archiveOnly) return
  }
  if (integrationsOnly || !focused) {
    const home = join(data, 'integration-home')
    await mkdir(home)
    const daemon = makeDaemon(home)
    const client = await connect(daemon)
    await checkIntegrations(client, home)
    client.disconnect()
    await daemon.stop()
    if (integrationsOnly) return
  }
  if (terminalOnly) {
    const daemon = makeDaemon()
    const client = await connect(daemon)
    await checkTerminal(client)
    await checkCommandTerminal(client, crypto.randomUUID())
    let link = await connect(daemon)
    try {
      await checkRemoteCodeBlock(link, {}, crypto.randomUUID(), data, async () => {
        link.disconnect()
        link = await connect(daemon)
        return link
      })
    } finally {
      link.disconnect()
    }
    await checkInterruptedTerminalReplay(client, data)
    await checkTerminalExit(client)
    await checkProjectScriptTerminal(client, repository)
    await checkProjectRemoval(client, repository)
    client.disconnect()
    await daemon.stop()
    console.log('Bundled daemon passed terminal resize, interrupted and oversized replay, reconnect, checkout, close, final output, custom command editing and execution, local and remote command layout restore, project scripts and catalog removal checks.')
    return
  }
  if (gitOnly || !focused) {
    await checkExpiredLanding(project)
    console.log('Recovered an expired landing after admission reply loss and daemon restart without resubmitting.')
  }
  if (gitOnly) {
    const support = join(data, 'inherited-home', 'Library/Application Support')
    for (const suffix of ['', ' Debug']) {
      const legacy = join(support, 'Waku' + suffix)
      await mkdir(legacy, { recursive: true })
      await writeFile(join(legacy, 'settings.json'), '{}')
    }
    const daemon = makeDaemon()
    const client = await connect(daemon)
    if (['Goddard', 'Goddard Debug'].some((name) => existsSync(join(support, name))))
      throw new Error('Preview startup migrated data inside the inherited home.')
    await checkNestedProject(client, join(data, 'nested-review'), true)
    // The daemon stores opaque Finder bytes. Use synthetic data so the
    // headless check never opens a sheet or grants filesystem access.
    const path = join(data, 'Selected project')
    await mkdir(path)
    const bookmark = [0, 1, 127, 128, 255]
    const selected = await pickProjectFolder(
      client, 'project', async () => ({ path, bookmark }), () => client.connected,
    )
    const reopened = await pickProjectFolder(
      client, 'task', async () => ({ path }), () => client.connected,
    )
    if (!selected || !reopened || selected.id !== reopened.id || reopened.temporary ||
        JSON.stringify(reopened.bookmark) !== JSON.stringify(bookmark))
      throw new Error('The daemon did not preserve the registered project and Finder bookmark.')
    // Verify the binary wire format without loading a real image or a renderer.
    const probe = 'binary-probe.png'
    await writeFile(join(data, probe), Uint8Array.of(0, 255, 128))
    const binary = await readFileImage(client, data, { root: data, path: probe, source: 'worktree' })
    if (binary.source !== 'data:image/png;base64,AP+A')
      throw new Error('The binary workspace read did not preserve the original bytes.')
    await checkLostBaseSync(daemon, client)
    await checkWorktreePreferences(client)
    await checkDraftCheckoutCleanup(client)
    await checkProjectRelocation(client)
    await checkGithubFileLinks(client)
    await checkPagedHistory(client)
    await checkFirstCommit(client)
    await checkWorktreeCommit(client, repository)
    await checkLandingFollowUp(client, project)
    await checkArchiveRestoration(client, project, data)
    client.disconnect()
    await daemon.stop()
    if (process.env.GODDARD_ONE_SMOKE_SSH === '1') {
      const { task } = prepareNewTask(newTask(project.id), 'SSH commit fixture')
      task.status = 'idle'
      task.turns = task.turns.map(turn => ({ ...turn, status: 'completed' }))
      await checkSshRemote(resolve(bundle), task, project, 'valid', async (link, directory, reconnect) => {
        await checkSshCommitDisconnect(link, directory, reconnect, task.id, project.id)
      })
    }
    console.log('Bundled daemon passed binary workspace reads, tracked GitHub files, paged HEAD and base history, first commits, missing history, isolated worktree review, commit, rejected push recovery, sync, landing, base push and archive restoration checks.')
    return
  }
  if (!promptOnly) {
    const directory = join(data, 'attention')
    await mkdir(directory)
    const checkout = join(directory, 'project')
    await createRepository(checkout)
    const daemon = makeDaemon(directory)
    let client = await connect(daemon, true)
    await checkAttention(client, directory, checkout, async () => {
      client.disconnect()
      client = await connect(daemon, true)
      return client
    }, async () => {
      const sibling = await connect(daemon, true)
      return { client: sibling, async close() { sibling.disconnect() } }
    })
    client.disconnect()
    await daemon.stop()
    console.log('Bundled daemon restored pending approvals and provider questions across reconnect.')
    if (attentionOnly) return
  }
  // The synthetic provider returns a fixed thread ID. Give each task a
  // separate daemon so two live runtimes never claim the same thread.
  for (const workspace of ['local', 'newWorktree', 'replacement', 'stopped', 'recovery'] as const) {
    if (recoveryOnly && workspace !== 'recovery') continue
    const promptData = join(data, 'first-prompt-' + workspace)
    await mkdir(promptData)
    const promptRepository = join(promptData, 'project')
    await createRepository(promptRepository)
    const promptDaemon = makeDaemon(promptData)
    const promptClient = await connect(promptDaemon)
    let verifyPrompt: (reader: WakuClient) => Promise<void>
    let success: string
    if (workspace === 'recovery') {
      verifyPrompt = await checkWorkspaceRecovery(promptClient, promptData, promptRepository, git)
      success = 'Restored the missing checkout and delivered its queued prompt once across daemon restart.'
    } else if (workspace === 'replacement') {
      verifyPrompt = await checkRewindPrompt(promptClient, promptData, promptRepository, fixtureStorage(), git)
      success = 'Bundled daemon recovered one accepted rewind replacement after reply loss and restart.'
    } else if (workspace === 'stopped') {
      verifyPrompt = await checkStoppedQueue(promptClient, promptData, promptRepository, fixtureStorage())
      success = 'Bundled daemon sent a selected legacy follow-up after Stop, steered that turn and kept the first prompt parked across restart.'
    } else {
      verifyPrompt = await checkFirstPrompt(promptClient, promptData, promptRepository, fixtureStorage(), workspace)
      success = `Bundled daemon verified ${workspace} first prompt recovery across restart with a lost reply.`
    }
    promptClient.disconnect()
    await promptDaemon.stop()
    const recoveredDaemon = makeDaemon(promptData)
    const recoveredClient = await connect(recoveredDaemon)
    await verifyPrompt(recoveredClient)
    recoveredClient.disconnect()
    await recoveredDaemon.stop()
    console.log(success)
  }
  if (recoveryOnly) return
  if (promptOnly) {
    if (process.env.GODDARD_ONE_SMOKE_SSH === '1') {
      const { task } = prepareNewTask(newTask(project.id), 'SSH prompt fixture')
      task.status = 'idle'
      task.turns = task.turns.map(turn => ({ ...turn, status: 'completed' }))
      await checkSshRemote(resolve(bundle), task, project, 'valid', async (_, directory, reconnect) => {
        await checkSshPrompts(directory, reconnect)
      })
    }
    return
  }
  const rollbackApp = process.env.GODDARD_ONE_SMOKE_ROLLBACK_APP
  const previousExecutable = rollbackApp && join(resolve(rollbackApp), 'Contents/MacOS/Goddard')
  const legacy = previousExecutable
    ? prepareNewTask(newTask(project.id), 'Task saved by the GPUI daemon')
    : null
  const checkQueue = legacy && upgradeQueue(legacy.task)
  if (previousExecutable && legacy && checkQueue) {
    // Failed tasks retain follow-ups without dispatching them to a provider.
    legacy.task.status = 'failed'
    legacy.task.turns = legacy.task.turns.map((turn) => ({
      ...turn, status: 'completed', completed_at: project.created_at,
    }))
    await seedUpgradeWorktree(repository, legacy.task)
    const previousDaemon = makeDaemon(data, previousExecutable)
    const previous = await connect(previousDaemon)
    const saved = await previous.request({
      type: 'saveTaskState',
      projects: [project],
      liveSessionIds: [legacy.task.id],
      sessions: [legacy.task],
      sessionTails: [],
    })
    if (saved.type !== 'taskStateSaved' || !saved.sessions.some((row) => row.id === legacy.task.id))
      throw new Error('The GPUI daemon did not save the upgrade fixture.')
    await checkLegacyTask(previous, legacy)
    await checkQueue(previous)
    await seedUpgradeServers(previous)
    await setFixtureDrafts(previous, true)
    await saveTaskDraft(previous, legacy.task, { text: legacyTaskDraft })
    await saveTaskDraft(previous, { id: 'new:' + project.id, draftProjectId: project.id }, {
      text: legacyProjectDraft,
    })
    await checkUpgradeSettings(previous, legacy.task, legacyTaskDraft)
    previous.disconnect()
    await previousDaemon.stop()
    await checkInterruptedUpgrade(previousExecutable, legacy, checkQueue)
  }

  const daemon = makeDaemon()
  const first = await connect(daemon)
  const whistle = await first.request({ type: 'getWhistleStatus' })
  if (whistle.type !== 'whistleStatus' || !whistle.available || whistle.downloaded)
    throw new Error('Expected a bundled Whistle engine and an empty model directory in the preview fixture.')
  await checkComputerUse(bundle, data)
  if (legacy && checkQueue) {
    await checkQueue(first)
    await checkUpgradeSettings(first, legacy.task, recoveredTaskDraft)
    await saveTaskDraft(first, legacy.task, { text: updatedTaskDraft })
  } else await setFixtureDrafts(first, true)
  const catalog = await first.request({ type: 'loadTaskState' }, undefined, undefined, { timeoutMs: 5000 })
  if (catalog.type !== 'taskState' || (!legacy && catalog.sessions.length))
    throw new Error('The bundled daemon did not return the expected initial workspace.')
  const sibling = join(data, 'unregistered-project')
  await createRepository(sibling)
  const directories = await discoverTaskDirectories(first, [repository])
  if (!directories.includes(sibling) && !directories.includes(await realpath(sibling)))
    throw new Error('The bundled daemon did not discover the unregistered project folder.')
  if (legacy) {
    await checkLegacyTask(first, legacy)
    console.log('The One daemon read the task and message saved by the GPUI daemon.')
  }
  const { task, messageId } = prepareNewTask(newTask(project.id), 'Smoke test message')
  // A failed task can hold a follow-up without trying to start a provider.
  task.status = 'failed'
  task.turns = task.turns.map((turn) => ({
    ...turn, status: 'completed', completed_at: project.created_at,
  }))
  const temporary = prepareNewTask(
    { ...newTask(project.id), incognito: true },
    'Temporary smoke test message',
  ).task
  temporary.status = 'failed'
  temporary.turns = temporary.turns.map((turn) => ({
    ...turn, status: 'completed', completed_at: project.created_at,
  }))
  const parkedTask = prepareNewTask(newTask(project.id), 'Beginning of a parked transcript').task
  parkedTask.status = 'idle'
  parkedTask.turns = parkedTask.turns.map((turn) => ({
    ...turn, status: 'completed', completed_at: project.created_at,
    checkpoint: {
      turn_count: turn.turn_count,
      git_ref: 'refs/waku/legacy-checkpoint-smoke',
      status: 'ready',
      files: [{ path: 'unstaged.txt', additions: 1, deletions: 1 }],
      additions: 1,
      deletions: 1,
      created_at: project.created_at,
    },
  }))
  parkedTask.messages.push(...Array.from({ length: 100 }, (_, index) => ({
    id: crypto.randomUUID(),
    turn_id: parkedTask.turns[0]!.id,
    role: 'assistant' as const,
    content: index === 1 ? searchFixture : `Saved response ${index + 1}`,
    created_at: project.created_at + index + 1,
    streaming: false,
  })))
  const saved = await first.request({
    type: 'saveTaskState',
    projects: [...catalog.projects.filter((row) => row.id !== project.id), project],
    liveSessionIds: [...catalog.sessions.map((row) => row.id), task.id, temporary.id, parkedTask.id],
    sessions: [task, temporary, parkedTask],
    sessionTails: [],
  })
  if (saved.type !== 'taskStateSaved' || !saved.sessions.some((entry) => entry.id === task.id))
    throw new Error('The bundled daemon did not save the test task.')
  const pasted = '🧪'.repeat(16_385) + '\n'
  const large = classifyComposerPaste('🧪'.repeat(16_385) + '\r\n')
  if (large.kind !== 'attachment' || classifyComposerPaste('a'.repeat(65_535) + '\r\n').kind !== 'collapsed')
    throw new Error('Pasted text did not use the expected UTF-8 size boundary.')
  const attachment = await importPastedText(first, large.text, large.bytes, () => first.connected)
  await saveTaskDraft(first, task, { text: 'Smoke test draft', attachments: [attachment] })
  const settingsClient = await connect(daemon)
  try {
    const original = await daemonSwitch('subagents_enabled', first)
    await daemonSwitch('subagents_enabled', settingsClient, !original)
    if (await daemonSwitch('subagents_enabled', first) !== !original)
      throw new Error('The subagents setting did not reach the other client.')
    await checkComputerSettings(settingsClient, first)
    await checkDisabledDraft(first, settingsClient, task)
    if (await daemonSwitch('subagents_enabled', first) !== !original)
      throw new Error('Changing draft persistence overwrote the subagents setting.')
    await daemonSwitch('subagents_enabled', settingsClient, original)
  } finally {
    settingsClient.disconnect()
  }
  const queue = createFollowUpStore(() => {}, async () => {}, async () => {})
  queue.setClient(first)
  const queuedId = await queue.enqueue(task, 'Unsent smoke test follow-up')
  const privateId = await queue.enqueue(temporary, 'Unsent temporary smoke test follow-up')
  const privateView = await first.request({ type: 'hydrateSession', sessionId: temporary.id })
  if (
    !queue.queues[temporary.id]?.some((message) => message.id === privateId && !message.durable) ||
    privateView.type !== 'session' || !privateView.session ||
    privateView.session.queued_messages?.some((message) => message.id === privateId)
  ) throw new Error('One did not keep the temporary follow-up in its own memory.')
  await queue.refresh(task.id)
  const savedQueue = queue.queues[task.id] as readonly QueuedMessage[] | undefined
  const pendingFollowUp = savedQueue?.find((message) => message.id === queuedId)
  if (!pendingFollowUp) throw new Error('The daemon did not save the follow-up.')
  queue.setClient(null)
  first.disconnect()
  await daemon.stop()
  const checkpointRevision = simulateMissingIndexedCheckpoint(parkedTask) + 1
  const restarted = makeDaemon()
  const second = await connect(restarted)
  if (legacy) await checkUpgradeSettings(second, legacy.task, updatedTaskDraft)
  await checkRepairedCheckpoint(second, parkedTask, checkpointRevision)
  await checkParkedTranscript(second, parkedTask)
  await checkRetainedSearch(second, parkedTask)
  const restored = await second.request({ type: 'loadTaskState' })
  const hydrated = await second.request({ type: 'hydrateSession', sessionId: task.id })
  const drafts = await loadComposerDrafts(second)
  const restoredAttachment = drafts.sessions?.[task.id]?.attachments?.[0]
  if (
    !restoredAttachment || restoredAttachment.blob_reference !== attachment.blob_reference ||
    restoredAttachment?.pasted_text_preview !== '🧪'.repeat(200) + '…' ||
    await readPastedText(second, restoredAttachment) !== pasted
  ) throw new Error('The pasted text attachment did not survive restart intact.')
  if (
    restored.type !== 'taskState' ||
    restored.sessions.some((entry) => entry.id === temporary.id) ||
    !restored.projects.some((entry) => entry.id === project.id && entry.path === project.path) ||
    !restored.sessions.some((entry) => entry.id === task.id && entry.project_id === project.id) ||
    hydrated.type !== 'session' ||
    !hydrated.session?.messages.some(
      (message) => message.id === messageId && message.content === 'Smoke test message',
    ) ||
    drafts.sessions?.[task.id]?.text !== 'Smoke test draft'
  ) throw new Error('The bundled daemon did not restore the project, task, transcript, and draft.')
  const restoredQueue = createFollowUpStore(() => {}, async () => {}, async () => {})
  restoredQueue.setClient(second)
  await restoredQueue.refresh(task.id)
  if (!restoredQueue.queues[task.id]?.some(
    (message) => message.id === queuedId && message.durable && message.content === 'Unsent smoke test follow-up',
  )) throw new Error('The saved follow-up did not survive daemon restart.')
  if (!await restoredQueue.checkUncertainSave(task.id, pendingFollowUp))
    throw new Error('Queue recovery missed the saved message after restart.')
  await restoredQueue.remove(task.id, queuedId)
  if (await restoredQueue.checkUncertainSave(task.id, pendingFollowUp))
    throw new Error('Queue recovery treated a removed follow-up as saved.')
  const removed = await second.request({ type: 'hydrateSession', sessionId: task.id })
  if (removed.type !== 'session' || !removed.session ||
    removed.session.queued_messages?.some((message) => message.id === queuedId))
    throw new Error('The bundled daemon did not remove the queued follow-up.')
  restoredQueue.setClient(null)
  const { address } = await restarted.start()
  await checkDirectRemote(address, task, project)
  if (process.env.GODDARD_ONE_SMOKE_SSH === '1') await checkSshSuite(second, task, project)
  await checkPagedHistory(second)
  await checkNestedProject(second, join(data, 'nested-review'), true)
  await checkFirstCommit(second)
  await checkWorktreeCommit(second, repository)
  const checkLandingHistory = await checkBaseChange(
    second, repository, project, task, () => connect(restarted), data,
  )
  await checkRewind(second, task, repository)
  const verifyForkAndRewind = await checkResponseFork(second, project, data, git)
  const templateDirectory = join(data, '.config/goddard/commands')
  await mkdir(templateDirectory, { recursive: true })
  await writeFile(join(templateDirectory, 'smoke-user-prompt.md'), 'Inspect $ARGUMENTS')
  const templates = await discoverTaskCommands(second, task, repository)
  if (!templates.some((template) =>
    template.name === 'smoke-user-prompt' && template.scope === 'User' &&
    template.template === 'Inspect $ARGUMENTS',
  )) throw new Error('The bundled daemon did not discover the desktop prompt template format.')
  await checkTerminal(second)
  await checkInterruptedTerminalReplay(second, data)
  await checkTerminalExit(second)
  await checkCommandTerminal(second, task.id)
  await checkProjectScriptTerminal(second, sibling)
  second.disconnect()
  await restarted.stop()
  const afterRewind = makeDaemon()
  const third = await connect(afterRewind)
  await checkRepairedCheckpoint(third, parkedTask, checkpointRevision)
  const verifyRecovery = await verifyForkAndRewind(third)
  console.log('Bundled daemon preserved the response fork receipt, checkpoint and provider history across restart, then recovered a rejected rewind and an unsent edit.')
  await checkLandingHistory(third)
  const rewound = await third.request({ type: 'hydrateSession', sessionId: task.id })
  if (
    rewound.type !== 'session' || rewound.session?.id !== task.id ||
    rewound.session.history_generation !== (task.history_generation ?? 0) + 1 ||
    rewound.session.turns.length || rewound.session.messages.some((message) => message.id === messageId)
  ) throw new Error('The rewind did not survive daemon restart.')
  const beforeMove = await third.request({ type: 'loadTaskState' })
  const toMove = beforeMove.type === 'taskState' &&
    beforeMove.sessions.find((row) => row.id === parkedTask.id)
  if (!toMove) throw new Error('Could not find the idle task for the worktree move.')
  const untracked = 'move-worktree-fixture.txt'
  await writeFile(join(repository, untracked), 'unsaved fixture work\n')
  await moveTaskToWorktree(third, toMove, repository, () => third.connected)
  const moved = await third.request({ type: 'hydrateSession', sessionId: parkedTask.id })
  if (moved.type !== 'session' || moved.session?.workspace?.kind !== 'worktree' ||
      moved.session.workspace_moved_from !== repository ||
      await readFile(join(moved.session.workspace.path, untracked), 'utf8') !== 'unsaved fixture work\n' ||
      await readFile(join(repository, untracked), 'utf8') !== 'unsaved fixture work\n')
    throw new Error('The worktree move did not preserve the untracked file and task origin.')
  const delivered: string[] = []
  const providerFixture = {
    get connected() { return third.connected },
    async request(...args: Parameters<WakuClient['request']>) {
      const [command] = args
      // Keep the real daemon's persistence and workspace RPCs while simulating
      // provider acknowledgement. This fixture starts no model session.
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: crypto.randomUUID() }
      if (command.type === 'promptWithConfiguration') {
        delivered.push(command.prompt)
        return { type: 'ack' }
      }
      return third.request(...args)
    },
  } as unknown as WakuClient
  await sendPrompt(providerFixture, moved.session, 'Continue in this worktree', async () => {})
  const consumed = await third.request({ type: 'hydrateSession', sessionId: parkedTask.id })
  if (consumed.type !== 'session' || !consumed.session || consumed.session.workspace_moved_from)
    throw new Error('The daemon did not persist acknowledgement of the workspace move notice.')
  await sendPrompt(providerFixture, consumed.session, 'Next prompt', async () => {})
  if (!delivered[0]?.includes(`moved to ${moved.session.workspace.path}`) || delivered[1] !== 'Next prompt')
    throw new Error('The provider-facing move notice was missing or repeated.')
  const reclaimCheckout = join(data, 'reclaim-worktree')
  git(project.path, 'worktree', 'add', '-b', 'reclaim-fixture', reclaimCheckout)
  await checkReclaimSpace(third, project.id, reclaimCheckout, data)
  third.disconnect()
  await afterRewind.stop()
  if (previousExecutable && legacy && checkQueue) {
    const rollback = makeDaemon(data, previousExecutable)
    const previous = await connect(rollback)
    await checkLegacyTask(previous, legacy)
    await checkQueue(previous)
    await checkLandingHistory(previous)
    await verifyRecovery(previous)
    await checkUpgradeSettings(previous, legacy.task, updatedTaskDraft)
    const catalog = await previous.request({ type: 'loadTaskState' })
    const parked = await previous.request({ type: 'hydrateSession', sessionId: parkedTask.id })
    if (catalog.type !== 'taskState' ||
        !catalog.projects.some((row) => row.id === project.id && row.path === repository) ||
        !catalog.sessions.some((row) => row.id === task.id) ||
        parked.type !== 'session' || parked.session?.id !== parkedTask.id ||
        !parked.session.messages.some((message) => message.content === 'Saved response 100'))
      throw new Error('The GPUI daemon could not read the workspace after preview rollback.')
    // Rollback must allow continued work. A read-only check can miss an
    // older writer replacing newer drafts or discarding recovery metadata.
    const rollbackDraft = updatedTaskDraft + '\nEdited after rolling back to GPUI.'
    await saveTaskDraft(previous, legacy.task, { text: rollbackDraft })
    await checkUpgradeSettings(previous, legacy.task, rollbackDraft)
    previous.disconnect()
    await rollback.stop()
    const upgradedAgain = makeDaemon()
    const reopened = await connect(upgradedAgain)
    if (!reopened.checkedRewindAvailable || !reopened.responseForkReceiptsAvailable)
      throw new Error('The preview daemon did not negotiate recovery after rollback.')
    await checkLegacyTask(reopened, legacy)
    console.log('The borrowed worktree retained its task binding, partial staging and untracked notes through interruption, rollback and reopening.')
    await checkQueue(reopened)
    console.log('The follow-up queue preserved order through interruption and retained only the surviving prompt after rollback.')
    await checkUpgradeSettings(reopened, legacy.task, rollbackDraft)
    await checkLandingHistory(reopened)
    await verifyRecovery(reopened)
    reopened.disconnect()
    await upgradedAgain.stop()
    console.log('The preview daemon recovered the GPUI rollback edit, attached rewind draft, landing history and fork receipt after reopening the store.')
    console.log('The GPUI daemon read the upgraded project, tasks, recovered rewind draft and fork history, landing history, parked transcript, disabled MCP servers and provider grants, draft setting, edited task draft and untouched new-task draft.')
  }
  // Keep the follow-up's task catalog separate from upgrade and rollback fixtures.
  const followUpData = join(data, 'follow-up-daemon')
  await mkdir(followUpData)
  const followUpDaemon = makeDaemon(followUpData)
  const followUpClient = await connect(followUpDaemon)
  await checkLostBaseSync(followUpDaemon, followUpClient)
  await checkLandingFollowUp(followUpClient, project)
  followUpClient.disconnect()
  await followUpDaemon.stop()
  console.log('Bundled daemon passed rejected commit-and-push recovery, landing, base push and archive follow-ups.')
  console.log('Bundled daemon passed restart, legacy checkpoint repair, parked transcript restoration, follow-up queue, direct remote, remote attachments and code-block reattachment, local and remote worktree Git and transcript commit review, archive restoration with and without edits, landing reconnect and cancellation, rewind, and terminal checks.')
}

try {
  await runSmoke()
} finally {
  for (const client of clients) client.disconnect()
  await Promise.all([...children].map(async (child) => {
    if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL')
    await child.exited
  }))
  await rm(data, { recursive: true, force: true })
}

import type { AgentHistorySearchHit, BossIdentity } from '@waku/client'
import { SenderAvatar } from './message-source'
import { employeeJobIcon } from './boss-goals'
import { employeeResult, scheduleEmployeeSearch } from './palette-employee-search'
import { useFileShortcutHints } from './desktop-shortcuts.macos'
import { backupProjects } from './merge-submit-backup'
import { BackupPicker } from './merge-submit-backup-picker'
import { NSWorkspace } from 'one/macos/AppKit'
import { appearanceIcons } from './appearance-icons'
import { InboxIcon } from './github-inbox-icons'
import { GithubIssueDialog } from './github-issue-dialog'
import { IssueProjectRequired, issueTemplates, issueTemplateLink, type IssueForm, type IssueTarget, type CreatedIssue } from './github-new-issue'
import type { WorkspaceCommand } from './workspace-keyboard-picker'
import type { TaskIdentifier } from './task-identifiers'
import { GitActionIcon } from './git-action-icon'
import { abbreviateHomePath } from './home-path'
import type { SyncProject } from './palette-sync'
import { WorktreeBrowser, type WorktreeNavigation } from './worktree-browser'
import { useBriefingCommand } from './briefing-controls'
import { DesktopLanguage, desktopText } from './desktop-language'
import type { ProjectName } from './project-display-names'
import { paletteLineJump } from './palette-file'
import { recentPromptLabel } from './recent-prompts'
import { discoverTaskCommands, expandCommandTemplate } from './command-submission'
import { commandIcons } from './command-icons'
import { commandDetail, commandLabel, loadCustomCommands } from './custom-commands'
import { draftCommands } from './palette-save'
import { SyncPicker, type SyncPickerContext } from './palette-sync-picker'
import { usePaletteShortcuts } from './use-palette-shortcuts'
import {
  compactContext,
  reservedCompact,
  hasCompactPath,
  type CompactTarget,
} from './compact-context'
import { GitCommitDialog } from './git-commit-dialog'
import { watchBasePicker, type BasePickerChoices } from './git-base-picker'
import type { PaletteGit } from './palette-git'
import {
  type CommandSection,
  paletteFiltersOnly,
  orderPaletteResults,
  literalPaletteMatch,
  paletteTaskAllowed,
  paletteTaskMatch,
  paletteTaskTitle,
} from './palette-task-search'
import { paletteSettings, type PaletteSettings } from './palette-settings'
import { unarchiveResults, undoArchiveDetail, type PaletteArchive } from './palette-unarchive'
import { paletteProjectIds, paletteSearchJobs, searchPaletteMessages } from './palette-message-search'
import type { RemotePaletteTask } from './remote-palette'
import type { AgentSession, ComposerDraft, CustomCommand, Project, SlashCommand, SessionMessageMatch, WakuClient } from '@waku/client'
import { fuzzyScore } from '@waku/client/fuzzy-search'
import { parseSessionMessageSearch } from '@waku/client/session-search'
import { Input } from 'one/ui'
import { useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { sidebarTaskTimestamp } from './sidebar-tasks'
import type { TerminalActions } from './terminal-checkout'
import { workspaceShortcutHint, type terminalShortcuts } from './terminal-shortcuts'
import { terminalPaletteCommands } from './terminal-palette-commands'
import styles from './command-palette.style'

type Entry = {
  employee?: AgentHistorySearchHit
  section?: CommandSection
  commandIcon?: keyof typeof commandIcons
  id: string
  label: string
  detail?: string
  rank: number
  recency: number
  content?: boolean
  relevance?: number
  exact?: boolean
  inSidebar?: boolean
  run: () => void
}

/** The task and project commands of the desktop command palette. */
export function CommandPalette({
  startSync,
  sync,
  compact,
  rush,
  git,
  worktreeGit,
  tasks,
  remoteTasks,
  onSelectRemote,
  projects,
  allProjects,
  projectName,
  sidebarTaskIds,
  client,
  focusedProject,
  terminalActions,
  terminalBindings,
  onSplitTerminal,
  onClose,
  onSelectTask,
  onFocusProject,
  employeeDays,
  employees,
  inspectEmployee,
  onUnarchive,
  undoArchive,
  onNextUnread,
  onMarkAllRead,
  onNewTask,
  onNewIncognitoTask,
  onNewTaskIn,
  onNewIncognitoTaskIn,
  worktrees,
  sameWorktree,
  branchCommand,
  workspaceCommand,
  onMoveToWorktree,
  onToggleSidebar,
  rightPanel,
  onOpenProject,
  onRemoveProject,
  projectOrder,
  onRunProjectScript,
  scriptPickerOpen,
  onResumeProvider,
  onReclaim,
  onNewTerminalIn,
  onRunCustomCommand,
  onNewCustomCommand,
  onInsertPrompt,
  onSavePrompt,
  doubleCheck,
  onRevealPrompts,
  recentPrompts,
  onRestoreRecentPrompt,
  onAddRemoteHost,
  settings,
  issues,
  onViewDrafts,
  onGoToAutomations,
  onGoToProjects,
  onGoToInbox,
  identifiers,
  onCopyIdentifier,
  onToggleUsage,
  modelCommand,
  onChooseModel,
}: {
  startSync: boolean
  sync: SyncPickerContext
  tasks: readonly AgentSession[]
  remoteTasks: ReadonlyMap<string, RemotePaletteTask>
  onSelectRemote: (target: RemotePaletteTask['target'], messageId?: string) => void
  compact: CompactTarget | null
  rush?: { enabled: boolean; toggle: () => void }
  git?: PaletteGit | null
  worktreeGit: PaletteGit | null
  projects: readonly Project[]
  allProjects: readonly Project[]
  projectName: ProjectName
  sidebarTaskIds: ReadonlySet<string>
  client: WakuClient | null
  focusedProject: string | null
  terminalActions?: TerminalActions
  terminalBindings?: ReturnType<typeof terminalShortcuts>
  onSplitTerminal: (down: boolean) => void
  onClose: () => void
  onSelectTask: (id: string, messageId?: string) => void
  onFocusProject: (id: string | null) => void
  employeeDays: number
  employees: Record<string, { identity: BossIdentity }>
  inspectEmployee(taskId: string, messageId: string): void
  onUnarchive: (row: PaletteArchive) => void
  undoArchive?: { receipts: readonly AgentSession[]; run: () => void }
  onNextUnread?: () => void
  onMarkAllRead?: () => void
  onNewTask: () => void
  onNewIncognitoTask?: () => void
  onNewTaskIn?: () => void
  onNewIncognitoTaskIn?: () => void
  worktrees: WorktreeNavigation
  sameWorktree?: { name: string; open(): void; openIncognito?(): void }
  branchCommand: WorkspaceCommand | null
  workspaceCommand: WorkspaceCommand | null
  onMoveToWorktree?: () => void
  onToggleSidebar: () => void
  rightPanel?: { open: boolean; toggle: () => void }
  onOpenProject?: () => void
  onRemoveProject(project: SyncProject): void
  projectOrder(selected?: string): Map<string, number>
  onRunProjectScript?: () => void
  scriptPickerOpen: boolean
  onResumeProvider?: () => void
  onReclaim?: () => void
  onNewTerminalIn?: () => void
  onRunCustomCommand?: (command: CustomCommand) => void
  onNewCustomCommand?: () => void
  onInsertPrompt?: (target: CompactTarget, text: string) => void
  doubleCheck?: { hint?: string; run: () => void }
  onSavePrompt?: () => void
  onRevealPrompts?: () => void
  recentPrompts?: readonly ComposerDraft[]
  onRestoreRecentPrompt?: (draft: ComposerDraft) => void
  onAddRemoteHost?: () => void
  settings?: PaletteSettings
  issues?: {
    infer(): IssueTarget | undefined
    choices(): IssueTarget[]
    created(item: CreatedIssue): void
    notify(message: string): void
  }
  onViewDrafts?: () => void
  onGoToAutomations?: () => void
  onGoToProjects?: () => void
  onGoToInbox?: () => void
  identifiers?: readonly TaskIdentifier[]
  onCopyIdentifier(item: TaskIdentifier): void
  onToggleUsage?: () => void
  modelCommand: { hint?: string } | null
  onChooseModel: () => void
}) {
  const fileHints = useFileShortcutHints()
  const [openedAt] = useState(() => performance.now())
  const input = useRef<HTMLInputElement>(null)
  const rows = useRef<Array<HTMLButtonElement | null>>([])
  const compactScope = compact
    ? JSON.stringify([compact.task.id, compact.task.provider, compact.cwd])
    : null
  const [paletteCommands, setPaletteCommands] = useState<{
    scope: string
    client: WakuClient
    commands: SlashCommand[]
  } | null>(null)
  useEffect(() => {
    if (!compact || !compactScope) return
    let active = true
    void discoverTaskCommands(compact.client, compact.task, compact.cwd)
      .then((commands) => {
        if (active && compact.current())
          setPaletteCommands({ scope: compactScope, client: compact.client, commands })
      })
      .catch(() => {})
    return () => { active = false }
  }, [compactScope, compact?.client])
  const taskCommands = paletteCommands?.scope === compactScope &&
    paletteCommands?.client === compact?.client ? paletteCommands?.commands : undefined
  const [commit, setCommit] = useState<PaletteGit['commit']>(null)
  const [query, setQuery] = useState('')
  const briefing = useBriefingCommand()
  const locale = useContext(DesktopLanguage)
  // Keep the exact host and checkout shown when entering either project list.
  const [backup, setBackup] = useState<SyncProject[]>()
  const [removals, setRemovals] = useState<SyncProject[]>([])
  const [mode, setMode] = useState<'main' | 'remove' | 'focus' | 'employees' | 'unarchive' | 'base' | 'recent-prompts' | 'issue-project' | 'issue-template'>('main')
  const [picker, setPicker] = useState<{
    command: PaletteGit
    choices?: BasePickerChoices
    error?: string
  } | null>(null)
  useLayoutEffect(() => {
    if (mode !== 'base' || !picker) return
    const command = picker.command
    function invalidate() {
      setPicker(null)
      setMode('main')
      setQuery('')
      setSelected(0)
      setSelectedId(null)
    }
    if (!worktreeGit?.canChange || command.id !== worktreeGit.id || command.client !== worktreeGit.client)
      return invalidate()
    return watchBasePicker(
      command,
      (choices) => setPicker({ command, choices }),
      (error) => setPicker({ command, error }),
      invalidate,
    )
  }, [mode, picker?.command, worktreeGit?.canChange, worktreeGit?.id, worktreeGit?.client])
  const [selected, setSelected] = useState(0)
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [issueTarget, setIssueTarget] = useState<IssueTarget>()
  const [templates, setTemplates] = useState<Awaited<ReturnType<typeof issueTemplates>>>()
  const [issueForm, setIssueForm] = useState<IssueForm>()
  function startIssue(target?: IssueTarget) {
    setQuery('')
    setSelected(0)
    setSelectedId(null)
    setTemplates(undefined)
    setIssueTarget(target)
    setMode(target ? 'issue-template' : 'issue-project')
  }
  useEffect(() => {
    if (mode !== 'issue-template' || !issueTarget || !issues) return
    let active = true
    void issueTemplates(issueTarget, locale, () => active).then(result => {
      if (!active || !result) return
      if (result.entries.length) setTemplates(result)
      else setIssueForm(result.form)
    }, cause => {
      if (!active) return
      if (cause instanceof IssueProjectRequired) {
        startIssue()
        return
      }
      onClose()
      issues.notify(cause instanceof Error ? cause.message : desktopText(locale, 'github.unavailable'))
    })
    return () => { active = false }
  }, [mode, issueTarget])
  const [transcript, setTranscript] = useState<{
    key: string
    matches: SessionMessageMatch[]
    anchor?: string
  }>()
  const selection = useRef<{ key: string; id?: string } | null>(null)
  const [messageError, setSearchError] = useState<string | null>(null)
  const [messagePending, setSearching] = useState(false)
  const employeeMode = mode === 'employees'
  const employeeQuery = employeeMode ? query.trim() : ''
  const employeeRequest = useMemo(
    () => employeeMode && client && employeeDays > 0
      ? { owner: client, days: employeeDays, query: employeeQuery, locale }
      : null,
    [employeeMode, client, employeeDays, employeeQuery, locale],
  )
  const [employeePage, setEmployeePage] = useState<{
    request: NonNullable<typeof employeeRequest>
    hits: AgentHistorySearchHit[]
    error?: string
  }>()
  const page = employeePage && employeePage.request.owner === client && employeePage.request.days === employeeDays
    ? employeePage : undefined
  const searching = employeeMode ? page?.request !== employeeRequest : messagePending
  const searchError = employeeMode
    ? !searching && page?.error ? desktopText(locale, 'command_palette.employee_search_unavailable') + ' — ' + page.error : null
    : messageError
  useEffect(() => {
    if (!employeeRequest) {
      setEmployeePage(undefined)
      if (employeeMode) {
        setMode('main')
        setQuery('')
        setSelected(0)
        setSelectedId(null)
      }
      return
    }
    const { owner, query, days, locale } = employeeRequest
    return scheduleEmployeeSearch(owner, query, days, locale, (hits, error) => {
      setEmployeePage({ request: employeeRequest, hits, error })
      setSelected(0)
      setSelectedId(null)
    })
  }, [employeeMode, employeeRequest])
  const parsed = useMemo(() => parseSessionMessageSearch(query), [query])
  const filtersOnly = paletteFiltersOnly(parsed)
  const normalizedNeedle = parsed.text.trim().toLowerCase()
  const titleTasks = useMemo(
    () => [...tasks, ...Array.from(remoteTasks.values(), row => row.task)],
    [tasks, remoteTasks],
  )
  const candidates = useMemo(() => {
    if (mode !== 'main' || parsed.limit === 0 || (!filtersOnly && !normalizedNeedle)) return []
    const ids = paletteProjectIds(parsed.projects, allProjects, remoteTasks, projectName)
    return titleTasks.filter(task => paletteTaskAllowed(task, parsed, ids, focusedProject))
  }, [mode, parsed, filtersOnly, normalizedNeedle, allProjects, remoteTasks, projectName, titleTasks, focusedProject])
  const titleMatches = useMemo(
    () => normalizedNeedle
      ? candidates.filter(task => literalPaletteMatch(normalizedNeedle, paletteTaskTitle(task)))
      : [],
    [normalizedNeedle, candidates],
  )
  function syncContext() {
    const recent = new Map<string, number>()
    for (const task of titleTasks)
      recent.set(
        task.project_id,
        Math.max(recent.get(task.project_id) ?? 0, sidebarTaskTimestamp(task)),
      )
    return {
      ...sync,
      scope: git?.syncScope,
      projects: sync.projects.map((project) => ({
        ...project,
        selected: project.projectId === sync.selectedProject,
        recent: recent.get(project.projectId),
      })),
    }
  }
  const [browseWorktrees, setBrowseWorktrees] = useState(false)
  const [syncPicker, setSyncPicker] = useState<SyncPickerContext | null>(() =>
    startSync ? syncContext() : null,
  )
  const searchTranscript =
    !scriptPickerOpen && !browseWorktrees && !syncPicker && !backup && !!normalizedNeedle && !titleMatches.length
  const jobs = paletteSearchJobs(
    client,
    searchTranscript ? candidates : [],
    remoteTasks,
    sidebarTaskIds,
  )
  const searchKey = JSON.stringify([query.trim(), jobs.key])
  const currentTranscript = transcript?.key === searchKey ? transcript : undefined
  useEffect(() => {
    let active = true
    setTranscript(undefined)
    setSearchError(null)
    if (!jobs.groups.size) {
      setSearching(false)
      if (jobs.offline) setSearchError('Some transcript search hosts are disconnected.')
      return
    }
    setSearching(true)
    const timer = setTimeout(() => {
      void searchPaletteMessages(jobs, query.trim(), parsed, (batch) => {
        if (!active || !batch.length || selection.current?.key !== searchKey) return
        const anchor = selection.current.id
        setTranscript(previous => ({
          key: searchKey,
          matches: previous?.key === searchKey ? [...previous.matches, ...batch] : batch,
          anchor,
        }))
      }).then((failed) => {
        if (!active) return
        if (failed) setSearchError('Could not search all task messages.')
        setSearching(false)
      })
    }, 90)
    return () => {
      active = false
      clearTimeout(timer)
    }
  }, [searchKey])
  const enableCustomCommands = Boolean(client?.connected && onRunCustomCommand)
  const [commands, setCommands] = useState<{ client: WakuClient; items: CustomCommand[] }>()
  useEffect(() => {
    if (!client || !enableCustomCommands) return
    let active = true
    void loadCustomCommands(client).then((items) => {
      if (active) setCommands({ client, items })
    }).catch(() => {})
    return () => { active = false }
  }, [client, enableCustomCommands])
  const results = useMemo<Entry[]>(() => {
    const entries: Entry[] = []
    const add = (
      id: string,
      label: string,
      detail: string | undefined,
      recency: number,
      run: () => void,
      keywords?: string,
      section?: CommandSection,
      commandIcon?: keyof typeof commandIcons,
    ) => {
      if (mode === 'main' && filtersOnly) return
      const needle = mode === 'main' ? parsed.text : query
      const rank = fuzzyScore(needle, label) ?? (keywords ? fuzzyScore(needle, keywords) : null)
      if (rank != null) entries.push({ id, label, detail, rank, recency, run, section, commandIcon })
    }
    if (mode === 'issue-project' || mode === 'issue-template') {
      if (mode === 'issue-project') {
        issues?.choices().forEach((target, index) => {
          const project = target.project
          if (project) add('issue-project-' + project.key, project.name || project.path,
            abbreviateHomePath(project.path, project.remote ? null : sync.home), -index,
            () => startIssue(target), project.path, undefined, 'folder')
        })
      } else if (templates) {
        const { form } = templates
        if (templates.blank) add('issue-blank', desktopText(locale, 'command_palette.blank_issue'),
          undefined, 1, () => setIssueForm(form), desktopText(locale, 'command_palette.blank_issue_search'), undefined, 'file')
        templates.entries.forEach((template, index) => {
          const web = template.kind !== 'markdown'
          const detail = [template.about, web && desktopText(locale, 'command_palette.opens_on_web')].filter(Boolean).join(' · ')
          add((web ? 'issue-web-' : 'issue-template-') + index, template.name, detail, -index, () => {
            if (!web) return setIssueForm({ ...form, template })
            const url = issueTemplateLink(form.repo, template)
            onClose()
            if (url && form.target.current()) NSWorkspace.shared.open(url)
            else issues?.notify(desktopText(locale, 'github.unavailable'))
          }, [template.name, template.about, template.filename].join(' '), undefined, web ? undefined : 'file')
        })
      }
      return entries.sort((a, b) => b.rank - a.rank || b.recency - a.recency)
    }
    if (mode === 'recent-prompts') {
      const needle = query.trim().toLowerCase()
      return (recentPrompts ?? []).flatMap((draft, index) => {
        const label = recentPromptLabel(draft)
        return label.toLowerCase().includes(needle) ? [{
          id: 'recent-prompt-' + index,
          label,
          rank: 0,
          recency: -index,
          run: () => {
            onClose()
            onRestoreRecentPrompt?.(draft)
          },
        }] : []
      })
    }
    if (mode === 'remove') {
      for (const project of removals) {
        const detail = [
          abbreviateHomePath(project.cwd, project.remote ? null : sync.home),
          project.host,
          project.selected && desktopText(locale, 'command_palette.current'),
        ].filter(Boolean).join(' · ')
        add(project.id, project.name, detail, project.recent ?? 0, () => {
          onClose()
          onRemoveProject(project)
        }, [project.name, project.cwd, project.host, 'project remove delete'].join(' '))
      }
      return entries.sort((a, b) => b.rank - a.rank || b.recency - a.recency)
    }
    if (mode === 'employees') {
      // Keep the last page while typing. The daemon already ranked these hits.
      return (page?.hits ?? []).map(hit => ({
        ...employeeResult(hit, locale),
        run: () => {
          onClose()
          inspectEmployee(hit.taskId, hit.messageId)
        },
      }))
    }
    if (mode === 'unarchive') {
      return unarchiveResults(query, titleTasks, allProjects, remoteTasks, projectName).map((row) => ({
        ...row,
        run: () => {
          onClose()
          onUnarchive(row)
        },
      }))
    }
    if (mode === 'base') {
      const choices = picker?.choices
      if (choices && picker.command.id === worktreeGit?.id && picker.command.client === worktreeGit.client)
        choices.names.forEach((name, index) =>
          add('base:' + name, name, name === worktreeGit.base ? desktopText(locale, 'command_palette.current_base') : undefined, -index, () => {
            if (choices.choose(name)) onClose()
          }),
        )
    } else if (mode === 'focus') {
      for (const project of projects)
        add(project.id, projectName(project.id) ?? project.name, project.path, 0, () => {
          onFocusProject(project.id)
          onClose()
        })
    } else {
      if (
        compact &&
        (reservedCompact(compact.task) ||
          hasCompactPath(taskCommands ?? []))
      )
        add(
          'compact-context',
          'Compact context',
          undefined,
          0,
          () => {
            onClose()
            void compactContext(compact).catch((cause) => {
              if (compact.current())
                compact.notify(
                  cause instanceof Error ? cause.message : 'Could not compact context.',
                )
            })
          },
          'compact compress context window tokens reduce shrink summarize',
        )
      if (rush)
        add(
          'toggle-rush',
          desktopText(locale, rush.enabled
            ? 'command_palette.stop_rushing_current_task'
            : 'command_palette.rush_current_task'),
          undefined,
          0,
          () => {
            onClose()
            rush.toggle()
          },
          'rush current task fast priority attention stop disable',
        )
      const goToLine = paletteLineJump()
      if (goToLine)
        add('go-to-line', 'Go to Line', 'Ctrl+G', 0, () => {
          onClose()
          goToLine()
        }, 'editor jump line column file')
      const drafts = draftCommands()
      if (drafts) {
        add(
          'create-draft',
          desktopText(locale, 'command_palette.create_draft'),
          undefined,
          0,
          () => {
            onClose()
            drafts.create()
          },
          'create save draft park stash composer message text',
        )
      }
      if (onViewDrafts || drafts) {
        add(
          'view-drafts',
          desktopText(locale, 'command_palette.view_drafts'),
          undefined,
          0,
          () => {
            onClose()
            if (onViewDrafts) onViewDrafts()
            else drafts?.view()
          },
          'view open drafts list page saved hidden',
        )
      }
      if (git?.commit)
        add(
          'git-commit',
          'Git: Commit…',
          git.cwd,
          0,
          () => {
            setQuery('')
            setCommit(git.commit)
          },
          'git commit changes message staged',
        )
      if (git || sync.projects.length)
        add(
          'sync-branch',
          desktopText(locale, 'command_palette.sync_branch'),
          workspaceShortcutHint(terminalBindings, 'sync-branch') ?? workspaceShortcutHint(terminalBindings, 'save'),
          0,
          () => setSyncPicker(syncContext()),
          'sync branch pull rebase merge upstream tracking checkout update git',
        )
      if (git)
        for (const [action, label, keywords] of git.commands) {
          add(
            'git-' + action,
            label,
            git.cwd,
            0,
            () => {
              onClose()
              void git.run(action)
            },
            keywords,
          )
        }
      if (worktreeGit?.land)
        add(
          'land-changes',
          worktreeGit.acknowledgeLanding ? 'Review landing conflict…' : desktopText(locale, 'command_palette.land_changes'),
          worktreeGit.base ? '→ ' + worktreeGit.base : undefined,
          0,
          () => {
            onClose()
            void worktreeGit.land?.run()
          },
          'land changes commits onto base branch rebase merge integrate fast-forward worktree git', undefined, 'git_merge',
        )
      if (worktreeGit?.acknowledgeLanding)
        add(
          'landing-resolved',
          'I resolved the landing',
          worktreeGit.cwd,
          0,
          () => {
            onClose()
            void worktreeGit.acknowledgeLanding?.()
          },
          'git landing conflict resolved dismiss',
        )
      if (worktreeGit?.base)
        add(
          'rebase-worktree',
          desktopText(locale, 'command_palette.rebase_worktree'),
          desktopText(locale, 'command_palette.based_on', { base: worktreeGit.base }),
          0,
          () => {
            onClose()
            void worktreeGit.rebaseCurrent()
          },
          'rebase worktree onto base branch replay commits git', undefined, 'git_branch',
        )
      if (worktreeGit?.canChange)
        add(
          'change-base',
          desktopText(locale, 'command_palette.change_base_branch'),
          worktreeGit.base ? desktopText(locale, 'command_palette.based_on', { base: worktreeGit.base }) : undefined,
          0,
          () => {
            setMode('base')
            setPicker({ command: worktreeGit })
            setQuery('')
            setSelected(0)
            setSelectedId(null)
          },
          'change base branch rebase onto worktree git history', undefined, 'git_branch',
        )
      add('new-task', desktopText(locale, 'command_palette.new_task'), undefined, 0, () => {
        onClose()
        onNewTask()
      })
      if (onNewIncognitoTask)
        add('new-incognito-task', desktopText(locale, 'command_palette.new_incognito_task'), undefined, 0, () => {
          onClose()
          onNewIncognitoTask()
        }, 'incognito temporary chat private off the record')
      if (onNewTaskIn)
        add('new-task-in', desktopText(locale, 'command_palette.new_task_in'), fileHints.newTaskIn, 0, () => {
          onClose()
          onNewTaskIn()
        }, 'project folder directory')
      if (onNewIncognitoTaskIn)
        add('new-incognito-task-in', desktopText(locale, 'command_palette.new_incognito_task_in'), undefined, 0, () => {
          onClose()
          onNewIncognitoTaskIn()
        }, 'incognito temporary chat project folder directory')
      add('search-worktrees', desktopText(locale, 'command_palette.search_worktrees'), undefined, 0, () => {
        setSelectedId('search-worktrees')
        setBrowseWorktrees(true)
      }, 'search find browse worktrees branches checkout task')
      if (sameWorktree) {
        add('new-task-in-same-worktree', desktopText(locale, 'command_palette.new_task_in_same_worktree'), '#' + sameWorktree.name, 0, () => {
          onClose()
          sameWorktree.open()
        }, 'session chat current shared checkout branch')
        const openIncognito = sameWorktree.openIncognito
        if (openIncognito)
          add('new-incognito-task-in-same-worktree', desktopText(locale, 'command_palette.new_incognito_task_in_same_worktree'), '#' + sameWorktree.name, 0, () => {
            onClose()
            openIncognito()
          }, 'incognito temporary session chat private ephemeral shared checkout branch')
      }
      if (modelCommand)
        add('choose-model', desktopText(locale, 'command_palette.choose_model'), modelCommand.hint, 0, () => {
          onChooseModel()
          onClose()
        }, 'choose change select model provider agent', undefined, 'bot')
      if (branchCommand)
        add('toggle-branch-picker', desktopText(locale, 'menu.toggle_branch_picker'), branchCommand.hint, 0, () => {
          onClose()
          branchCommand.open()
        }, 'switch branch checkout create base worktree')
      if (workspaceCommand)
        add('toggle-workspace', desktopText(locale, 'menu.toggle_workspace'), workspaceCommand.hint, 0, () => {
          onClose()
          workspaceCommand.open()
        }, 'toggle switch workspace worktree local checkout draft')
      if (onMoveToWorktree)
        add('move-to-worktree', 'Move to worktree', undefined, 0, () => {
          onClose()
          onMoveToWorktree()
        }, 'transfer workspace checkout task')
      add('toggle-sidebar', 'Toggle sidebar', workspaceShortcutHint(terminalBindings, 'sidebar'), 0, () => {
        onClose()
        onToggleSidebar()
      }, 'show hide workspace navigation sidebar')
      if (rightPanel)
        add('toggle-right-panel', rightPanel.open ? 'Hide right panel' : 'Show right panel', workspaceShortcutHint(terminalBindings, 'right'), 0, () => {
          onClose()
          rightPanel.toggle()
        }, 'toggle show hide right panel files diff review changes')
      if (onOpenProject)
        add('open-project', 'Open project…', fileHints.newProject, 0, () => {
          onClose()
          onOpenProject()
        }, 'add project directory folder')
      if (sync.projects.some(project => !project.temporary))
        add('configure-backup', desktopText(locale, 'command_palette.configure_backup'), undefined, 0,
          () => setBackup(backupProjects(sync.projects, projectOrder(sync.selectedProject))),
          'git remote push backup merge submit project qa branch', undefined, 'git_branch')
      if (sync.projects.length)
        add('remove-project', desktopText(locale, 'command_palette.remove_project'), undefined, 0, () => {
          const order = projectOrder(sync.selectedProject)
          const choices = [...sync.projects].sort((a, b) =>
            (order.get(a.projectId) ?? order.size) - (order.get(b.projectId) ?? order.size) ||
              (b.createdAt ?? 0) - (a.createdAt ?? 0),
          ).map((project, index) => ({
            ...project, selected: project.projectId === sync.selectedProject, recent: -index,
          }))
          setRemovals(choices)
          setMode('remove')
          setQuery('')
          setSelected(0)
          setSelectedId(choices.find((row) => row.selected)?.id ?? null)
        }, 'remove delete project workspace repository repo folder')
      if (onRunProjectScript)
        add('run-project-script', desktopText(locale, 'command_palette.run_script'), workspaceShortcutHint(terminalBindings, 'run-script'), 0, () => {
          setSelectedId('run-project-script')
          onRunProjectScript()
        }, 'package make just terminal')
      if (onResumeProvider)
        add('resume-provider-conversation', 'Resume…', undefined, 0, () => {
          onClose()
          onResumeProvider()
        }, 'continue restore import external terminal cli provider session')
      if (onReclaim)
        add('reclaim-space', 'Reclaim space', undefined, 0, () => {
          onClose()
          onReclaim()
        }, 'disk build artifacts dependencies scratch')
      if (onNewTerminalIn)
        add(
          'new-terminal-in',
          desktopText(locale, 'command_palette.new_terminal_in'),
          undefined,
          0,
          () => {
            onClose()
            onNewTerminalIn()
          },
          'new terminal in project directory shell console floating',
        )
      if (onSavePrompt)
        add('save-prompt-template', 'Save as prompt template…', undefined, 0, () => {
          onClose()
          onSavePrompt()
        }, 'save create reusable prompt template draft', 'prompts')
      if (recentPrompts?.length && onRestoreRecentPrompt)
        add('recent-prompts', 'Restore recent prompt…', undefined, 0, () => {
          setMode('recent-prompts')
          setQuery('')
          setSelected(0)
          setSelectedId(null)
        }, 'restore recently sent prompt history composer', 'prompts')
      if (doubleCheck)
        add('double-check', desktopText(locale, 'shortcuts.double_check'), doubleCheck.hint, 0, () => {
          onClose()
          doubleCheck.run()
        }, 'challenge critique debate second opinion double check agent', 'prompts')
      if (onRevealPrompts)
        add('open-prompts-folder', 'Open prompts folder', undefined, 0, () => {
          onClose()
          onRevealPrompts()
        }, 'open reveal prompts templates folder', 'prompts')
      if (compact && onInsertPrompt && taskCommands)
        for (const command of taskCommands) {
          if (command.template == null) continue
          const detail = [command.scope, command.description, command.argument_hint].filter(Boolean).join(' · ')
          const text = command.argument_hint != null
            ? '/' + command.name + ' '
            : expandCommandTemplate(command.template, '')
          add(
            'prompt-template-' + command.scope + ':' + command.name,
            '/' + command.name,
            detail,
            0,
            () => {
              onClose()
              onInsertPrompt(compact, text)
            },
            command.description + ' saved prompt template',
            'prompts',
          )
        }
      if (onNewCustomCommand)
        add(
          'new-custom-command',
          desktopText(locale, 'command_palette.new_custom_command'),
          undefined,
          0,
          () => {
            onClose()
            onNewCustomCommand()
          },
          'new create custom command terminal shell script settings',
          'custom',
          'plus',
        )
      if (commands && commands.client === client && onRunCustomCommand)
        for (const command of commands.items) {
          add(
            'custom-command-' + command.id,
            commandLabel(command),
            commandDetail(command.script),
            0,
            () => {
              onClose()
              onRunCustomCommand(command)
            },
            command.script + ' ' + (command.shell ?? '') + ' custom command terminal shell run script',
            'custom',
            command.icon,
          )
        }
      for (const item of identifiers ?? []) {
        add('copy-id:' + item.id, desktopText(locale, item.command), undefined, 0, () => {
          onClose()
          onCopyIdentifier(item)
        }, item.keywords)
      }
      if (onToggleUsage)
        add('toggle-usage', desktopText(locale, 'menu.toggle_usage_panel'), fileHints.usage, 0, () => {
          onToggleUsage()
          onClose()
        }, 'toggle usage limits rate quota panel', undefined, 'command')
      if (issues)
        add('new-github-issue', desktopText(locale, 'command_palette.new_github_issue'), undefined, 0,
          () => startIssue(issues.infer()), 'new create file github issue bug report ticket template')
      if (onGoToAutomations)
        add('go-to-automations', desktopText(locale, 'command_palette.go_to_automations'), workspaceShortcutHint(terminalBindings, 'toggleAutomations'), 0,
          () => {
            onClose()
            onGoToAutomations()
          }, 'go to automations scheduled tasks runs')
      if (onGoToProjects)
        add(
          'go-to-projects',
          desktopText(locale, 'command_palette.go_to_projects'),
          workspaceShortcutHint(terminalBindings, 'toggleProjects'),
          0,
          () => {
            onClose()
            onGoToProjects()
          },
          'go to projects github issues pull requests',
        )
      if (onGoToInbox)
        add(
          'go-to-inbox',
          'Go to Inbox',
          workspaceShortcutHint(terminalBindings, 'inbox'),
          0,
          () => {
            onClose()
            onGoToInbox()
          },
          'go to inbox notifications github review queue',
        )
      if (settings && !filtersOnly) {
        for (const row of paletteSettings(locale, settings, !!normalizedNeedle)) {
          const hint = row.page === 'general' && !row.query
            ? workspaceShortcutHint(terminalBindings, 'settings')
            : undefined
          add(
            row.id,
            row.label,
            row.group ?? hint,
            0,
            () => {
              onClose()
              settings.open({ page: row.page, query: row.query })
            },
            row.keywords,
            row.page === 'friends' ? undefined : 'settings',
          )
        }
      }
      if (onAddRemoteHost)
        add(
          'add-remote-host',
          'Add Remote Host…',
          undefined,
          0,
          () => {
            onClose()
            onAddRemoteHost()
          },
          'add remote host daemon ssh server connection',
        )
      if (undoArchive)
        add(
          'undo-archive',
          desktopText(locale, 'command_palette.undo_archive'),
          undoArchiveDetail(undoArchive.receipts, locale),
          0,
          () => {
            onClose()
            undoArchive.run()
          },
          'undo last archive restore unarchive task session bring back',
          undefined, 'archive',
        )
      if (onNextUnread)
        add(
          'next-unread',
          desktopText(locale, 'command_palette.go_to_next_unread_completion'),
          fileHints.nextUnread,
          0,
          () => {
            onClose()
            onNextUnread()
          },
          'go to next unseen unread blocked waiting completed finished failed turn task session jump navigate',
        )
      if (briefing)
        add(
          'voice-briefing',
          desktopText(locale, briefing.pending ? 'command_palette.cancel_voice_briefing' : 'command_palette.generate_voice_briefing'),
          undefined,
          0,
          () => {
            onClose()
            void briefing.controller.requestLatest(briefing.id)
          },
          'voice briefing summary audio speak headphones last reply turn',
        )
      if (onMarkAllRead)
        add(
          'mark-all-read',
          'Mark all tasks as read',
          undefined,
          0,
          () => {
            onClose()
            onMarkAllRead()
          },
          'mark all tasks sessions read seen clear unseen unread completions dots inbox zero dismiss',
        )
      for (const item of terminalPaletteCommands(locale, terminalBindings, terminalActions, onSplitTerminal))
        add(item.id, item.label, item.hint, 0, () => {
          onClose()
          item.run()
        }, item.keywords)
      if (employeeDays > 0 && client) add(
        'search-employee-chats',
        desktopText(locale, 'command_palette.search_employee_chats'),
        undefined,
        0,
        () => {
          setMode('employees')
          setQuery('')
          setSelected(0)
          setSelectedId(null)
        },
        'search employee chats history find messages conversations archived recent',
        undefined, 'bot',
      )
      add(
        'unarchive',
        desktopText(locale, 'command_palette.unarchive'),
        undefined,
        0,
        () => {
          setMode('unarchive')
          setQuery('')
          setSelected(0)
          setSelectedId(null)
        },
        'unarchive restore archived chats tasks sessions conversations',
        undefined, 'archive',
      )
      add('focus-project', 'Focus project…', undefined, 0, () => {
        setMode('focus')
        setQuery('')
        setSelected(0)
        setSelectedId(null)
      })
      if (focusedProject)
        add('unfocus-project', 'Unfocus project', undefined, 0, () => {
          onFocusProject(null)
          onClose()
        })
      const byProject = new Map(allProjects.map(project => [project.id, project]))
      const matchedTasks = new Set(currentTranscript?.matches.map(hit => hit.session_id))
      for (const task of titleMatches.length ? titleMatches : candidates) {
        if (matchedTasks.has(task.id)) continue
        const remote = remoteTasks.get(task.id)
        const project = byProject.get(task.project_id)
        const { label, detail, rank } = paletteTaskMatch(
          parsed.text, task, project, remote, projectName, titleMatches.length > 0,
        )
        if (rank != null)
          entries.push({
            id: `task:${task.id}`,
            label,
            detail: [task.archived_at != null ? 'Archived' : null, detail].filter(Boolean).join(' · '),
            rank,
            exact: label.trim().toLowerCase() === normalizedNeedle,
            inSidebar: sidebarTaskIds.has(task.id),
            recency: sidebarTaskTimestamp(task),
            run: () => {
              if (remote) onSelectRemote(remote.target)
              else onSelectTask(task.id)
              onClose()
            },
          })
      }
    }
    if (currentTranscript && !titleMatches.length) {
      const byId = new Map(candidates.map(task => [task.id, task]))
      for (const match of currentTranscript.matches) {
        const task = byId.get(match.session_id)
        if (!task) continue
        const remote = remoteTasks.get(task.id)
        const title = paletteTaskTitle(task)
        entries.push({
          id: `task:${task.id}`,
          content: true,
          label: title,
          detail: `${remote ? remote.detail + ' · ' : ''}${task.archived_at != null ? 'Archived · ' : ''}${match.source === 'user' ? 'You' : 'Agent'}: ${match.snippet}`,
          relevance: match.relevance ?? 0,
          rank: fuzzyScore(parsed.text, match.snippet) ?? 0,
          inSidebar: sidebarTaskIds.has(task.id),
          recency: match.session_updated_at ?? sidebarTaskTimestamp(task),
          run: () => {
            if (remote) onSelectRemote(remote.target, match.message_id)
            else onSelectTask(task.id, match.message_id)
            onClose()
          },
        })
      }
    }
    if (mode !== 'main')
      return entries.sort((a, b) => b.rank - a.rank || b.recency - a.recency).slice(0, 60)
    return orderPaletteResults(entries, normalizedNeedle, parsed.limit, currentTranscript?.anchor)
  }, [
    query,
    compact,
    rush,
    compactScope,
    fileHints,
    taskCommands,
    git,
    worktreeGit,
    sync,
    picker,
    mode,
    locale,
    currentTranscript,
    candidates,
    titleTasks,
    filtersOnly,
    tasks,
    remoteTasks,
    onSelectRemote,
    projects,
    allProjects,
    projectName,
    sidebarTaskIds,
    titleMatches,
    normalizedNeedle,
    parsed,
    focusedProject,
    terminalActions,
    terminalBindings,
    onSplitTerminal,
    onClose,
    onSelectTask,
    onFocusProject,
    page,
    employeeDays,
    inspectEmployee,
    onUnarchive,
    undoArchive,
    onNextUnread,
    briefing,
    onMarkAllRead,
    onNewTask,
    onNewIncognitoTask,
    onNewTaskIn,
    onNewIncognitoTaskIn,
    sameWorktree,
    branchCommand,
    workspaceCommand,
    onMoveToWorktree,
    onToggleSidebar,
    rightPanel,
    onOpenProject,
    onRemoveProject,
    projectOrder,
    removals,
    onRunProjectScript,
    onResumeProvider,
    onReclaim,
    onNewTerminalIn,
    onRunCustomCommand,
    onNewCustomCommand,
    onInsertPrompt,
    onSavePrompt,
    doubleCheck,
    onRevealPrompts,
    recentPrompts,
    onRestoreRecentPrompt,
    commands,
    onAddRemoteHost,
    settings,
    issues,
    templates,
    onViewDrafts,
    onGoToAutomations,
    onGoToProjects,
    onGoToInbox,
    identifiers,
    onCopyIdentifier,
    onToggleUsage,
    modelCommand,
    onChooseModel,
  ])
  const prompt = mode === 'base'
    ? worktreeGit?.base
      ? desktopText(locale, 'command_palette.rebase_base_placeholder', { base: worktreeGit.base })
      : desktopText(locale, 'command_palette.rebase_base_placeholder_unknown')
    : desktopText(locale, ({
        main: 'command_palette.placeholder',
        'issue-project': 'command_palette.issue_project_placeholder',
        'issue-template': 'command_palette.issue_template_placeholder',
        remove: 'command_palette.remove_project_placeholder',
        focus: 'command_palette.focus_project_placeholder',
        employees: 'command_palette.employee_search_placeholder',
        unarchive: 'command_palette.unarchive_placeholder',
        'recent-prompts': 'recent_prompts.menu_header',
      } as const)[mode])
  const preferred = selectedId ?? currentTranscript?.anchor
  const matchedIndex =
    preferred == null ? -1 : results.findIndex((entry) => entry.id === preferred)
  const index =
    matchedIndex >= 0
      ? matchedIndex
      : preferred
        ? 0
        : Math.min(selected, Math.max(0, results.length - 1))
  useEffect(() => {
    input.current?.focus()
  }, [mode, syncPicker, backup, browseWorktrees, scriptPickerOpen])
  const highlighted = results[index]?.id
  const keys = usePaletteShortcuts('CommandPalette', mode === 'base' ? picker : mode, highlighted, searchKey)
  useLayoutEffect(() => keys.current?.reset(), [syncPicker, backup, browseWorktrees, scriptPickerOpen, commit, issueForm])
  // Snapshot the actual highlight (including the default first result) when
  // a batch arrives. Arrow keys alone should never reorder existing rows.
  useLayoutEffect(() => {
    selection.current = { key: searchKey, id: highlighted }
  }, [searchKey, highlighted])
  useEffect(() => {
    if (highlighted) rows.current[index]?.scrollIntoView({ block: 'nearest' })
  }, [index, highlighted])
  if (scriptPickerOpen) return null
  if (browseWorktrees) return (
    <WorktreeBrowser
      projects={sync.projects}
      home={sync.home}
      tasks={titleTasks}
      navigation={worktrees}
      focused={focusedProject}
      back={() => setBrowseWorktrees(false)}
      close={onClose}
      open={(task) => {
        const remote = remoteTasks.get(task.id)
        if (remote) onSelectRemote(remote.target)
        else onSelectTask(task.id)
      }}
    />
  )
  if (backup)
    return <BackupPicker projects={backup} home={sync.home} notify={sync.notify} close={onClose}
      back={() => setBackup(undefined)} />
  if (syncPicker)
    return (
      <SyncPicker
        context={syncPicker}
        close={onClose}
        back={startSync ? onClose : () => setSyncPicker(null)}
      />
    )
  if (issueForm && issues)
    return <GithubIssueDialog form={issueForm} close={onClose} created={issues.created} notify={issues.notify} />
  if (commit) return <GitCommitDialog context={commit} onClose={onClose} />
  return (
    <div className={styles.overlay} onClick={onClose}>
      <section
        role="dialog"
        aria-modal="true"
        aria-label={desktopText(locale, 'a11y.command_palette')}
        className={styles.dialog}
        onClick={(event) => event.stopPropagation()}
        onKeyDown={(event) => {
          const action = keys.current?.match(
            event,
            event.nativeEvent.isComposing,
            index,
            results.length,
            performance.now() - openedAt,
          )
          if (action == null) return
          event.preventDefault()
          event.stopPropagation()
          if (action === 'dismiss') {
            if (mode === 'issue-template') startIssue()
            else if (mode !== 'main') {
              setMode('main')
              setQuery('')
              setSelected(0)
              setSelectedId(null)
            } else onClose()
          } else if (typeof action === 'number') {
            setSelected(action)
            setSelectedId(results[action]?.id ?? null)
          } else if (action === 'sync' && (git || sync.projects.length)) {
            setSyncPicker(syncContext())
          } else if (action === 'confirm') results[index]?.run()
        }}
      >
        <Input
          ref={input}
          autoFocus
          className={styles.input}
          aria-label={prompt}
          aria-controls="command-results"
          aria-activedescendant={highlighted ? 'command-result-' + index : undefined}
          placeholder={mode === 'recent-prompts' ? prompt + '…' : prompt}
          value={query}
          onValueChange={(value) => {
            setQuery(value)
            setSelected(0)
            setSelectedId(null)
          }}
        />
        <div
          id="command-results"
          role="listbox"
          aria-label={employeeMode ? desktopText(locale, 'command_palette.employee_chats') : prompt}
          className={styles.list}
        >
          {results.map((entry, position) => (
            <button
              type="button"
              role="option"
              id={'command-result-' + position}
              tabIndex={-1}
              aria-selected={index === position}
              className={styles.row}
              key={entry.id}
              ref={(element) => {
                rows.current[position] = element
              }}
              onMouseEnter={() => {
                setSelected(position)
                setSelectedId(entry.id)
              }}
              onClick={entry.run}
            >
              {entry.employee ? (
                <span className={styles.removal}>
                  {employees[entry.employee.taskId]?.identity
                    ? <SenderAvatar identity={employees[entry.employee.taskId].identity} sidebar />
                    : commandIcons.bot(16)}
                  {entry.label}
                  {entry.employee.jobTitle && (
                    <span className={styles.employeeJob}>
                      {commandIcons[employeeJobIcon(entry.employee.jobTitle)](12)}
                      <span className={styles.detail}>{entry.employee.jobTitle}</span>
                    </span>
                  )}
                </span>
              ) : entry.id === 'double-check' ? (
                <span className={styles.removal}>{appearanceIcons.employeeChat(14)}{entry.label}</span>
              ) : entry.id === 'go-to-automations' ? (
                <span className={styles.removal}>{appearanceIcons.automations(14)}{entry.label}</span>
              ) : entry.commandIcon && commandIcons[entry.commandIcon] ? (
                <span className={styles.removal}>{commandIcons[entry.commandIcon](14)}{entry.label}</span>
              ) : entry.id === 'new-github-issue' || entry.id.startsWith('issue-web-') ? (
                <span className={styles.removal}>
                  {entry.id === 'new-github-issue' ? appearanceIcons.dirty(14) : <InboxIcon name="external" />}
                  {entry.label}
                </span>
              ) : entry.id.startsWith('copy-id:') ? (
                <span className={styles.removal}><GitActionIcon name="copy" size={14} />{entry.label}</span>
              ) : mode === 'remove' || entry.id === 'remove-project' ? (
                <span className={styles.removal}>
                  <svg aria-hidden="true" width="14" height="14" viewBox="0 0 24 24" fill="none"
                    stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                    <path d="M3 6h18M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2M5 6l1 14a1 1 0 0 0 1 1h10a1 1 0 0 0 1-1l1-14M10 10v7m4-7v7" />
                  </svg>
                  {entry.label}
                </span>
              ) : <span>{entry.label}</span>}
              {entry.detail && <span className={styles.detail}>{entry.detail}</span>}
              {entry.employee?.excerpt && <span className={styles.detail}>{entry.employee.excerpt}</span>}
            </button>
          ))}
          {searching && (
            <div className={styles.empty} role="status">
              {desktopText(locale, employeeMode ? 'command_palette.searching_employee_chats' : 'find.searching')}
            </div>
          )}
          {searchError && (
            <div className={styles.empty} role="alert">
              {searchError}
            </div>
          )}
          {!results.length && !searching && !searchError && (
            <div className={styles.empty}>
              {employeeMode ? (
                <>
                  {commandIcons.bot(16)}
                  <div>{desktopText(locale, 'command_palette.no_employee_chats')}</div>
                  <div>{desktopText(locale, 'command_palette.no_employee_chats_hint', { days: employeeDays })}</div>
                </>
              ) : mode === 'issue-template' && !templates ? desktopText(locale, 'command_palette.loading_issue_templates')
                : mode === 'issue-project' && !query ? desktopText(locale, 'command_palette.no_issue_projects_hint')
                : mode === 'base'
                ? (picker?.error ??
                  desktopText(locale, picker?.choices ? 'command_palette.no_branches' : 'command_palette.loading_branches'))
                : desktopText(locale, 'command_palette.no_results')}
            </div>
          )}
        </div>
      </section>
    </div>
  )
}

import { bossOptions, bossRows, saveSearchDays, saveBossStyle, type BossEdit } from './boss-settings'
import { GitSettingsPage, type GitContext } from './git-settings-page'
import { GuidedReadingSliders } from './guided-reading-sliders'
import { guidedReading, saveGuidedReading, type Dial } from './guided-reading'
import { SettingNavigation, SettingTitle } from './setting-title'
import { providerHeaders, settingJump, cycleSettings, settingsPageOrder, matchSources, settingSource, rankedSettings, type MatchSource } from './settings-search'
import { HistoryButtons } from './history-buttons'
import { desktopTaskNavigation } from './desktop-shortcuts.macos'
import { nextUnreadShortcut, taskNavigationMatcher } from './task-navigation-shortcuts'
import { type SettingsHistory, moveSettings, removeSettingsPage, startSettings, visitSettings } from './settings-history'
import type { SettingsVisit, SettingsPage } from './palette-settings'
import { InferenceSettingsCard } from './inference-settings-card'
import type { CodingTerminals } from './coding-terminal'
import { CodingProvidersCard } from './coding-providers-card'
import { codingValues, matchingCoding, saveCodingProvider, type CodingEdit, type CodingValues } from './coding-providers'
import { inferenceDraft, inferenceValues, matchingInference, saveInference, type InferenceEdit, type InferenceValues } from './inference-settings'
import { suggestions } from './suggestion-settings'
import { suggestedPrompts } from './suggested-prompts'
import { useJevUsage, jevSections } from './jev-tabs'
import { JevSettingsPage } from './jev-settings-page'
import { jevValues, jevMatches, saveJev, type JevEdit, type JevValues } from './jev-settings'
import type { RoutingMode } from './routing-defaults'
import { AccessIcon } from './workspace-keyboard-picker'
import { useSnapshot } from 'onyxia/valtio'
import { sidebarSettings, type DisplayPreferences } from './display-preferences'
import { commandIcons } from './command-icons'
import { fontFamilies, saveFamily } from './font-families'
import { FontPicker } from './font-picker.macos'
import { markdownPreview, setMarkdownPreview } from './markdown-preview-preference'
import { MicrophoneMenu } from './microphone-menu.macos'
import { AppearanceMenu } from './appearance-menu'
import { appearanceIcons } from './appearance-icons'
import { appearanceRows, desktopTheme, saveTheme, type AppearanceField } from './appearance-settings'
import { desktopFonts, setDesktopFontSize } from './desktop-font-store'
import { saveTerminalPreference, terminalPreferences, terminalSettingsRows, type TerminalEdit } from './terminal-settings'
import { VoiceBriefingTuning } from './voice-briefing-tuning'
import type { VoiceBriefingSettings } from './voice-briefing-settings'
import { NotificationSettingsGroup } from './notification-settings-group'
import { notificationCards, type NotificationEdit } from './notification-settings'
import type { TaskNotificationPreferences } from './task-notification-observer'
import { workspaceSettings, workspaceModes, syncBranchNames, type WorkspaceEdit } from './workspace-settings'
import type { WorkspacePreferences } from './workspace-picker'
import type { ComposerDictation } from './composer-dictation'
import { MicrophoneIcon } from './dictation-chip'
import { DesktopLanguage, desktopText } from './desktop-language'
import { generalGitCards } from './general-git-settings'
import { ProcessInfo } from 'one/macos/Foundation'
import { BuildCard } from './build-card'
import { buildLabel, debugBuildRows, type ListenerMode } from './daemon-settings'
import { ListenerSettings, useListenerDraft } from './listener-settings'
import type { ManagedListener } from './managed-listener-core'
import { ComputerSettingsPage, useComputerPermissions } from './computer-settings-page'
import { computerValues, editComputerSettings, computerResults, type ComputerEdit } from './computer-settings'
import { CommandIcon, CommandSettingsPage, useCommandSettings } from './custom-commands-page'
import { ArchivedSettingsPage, type ArchivedSettings } from './archived-settings-page'
import { GitActionIcon } from './git-action-icon'
import { IntegrationSettingsPage } from './integration-settings-page'
import type { DaemonSettings, ProviderKind, WakuClient } from '@waku/client'
import { AlertDialog, Input } from 'one/ui'
import { Fragment, type ReactNode, useContext, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { RemoteHostSettings, type WorkspaceCatalogs } from './remote-host-settings'
import { SyncAlerts } from './friend-message-provider'
import { matchesSyncAlert,type ResolveSyncAlert } from './friend-sync-alerts'
import { friendsExperiment as friendCard } from './friend-settings'
import { usePairingSettings } from './pairing-settings'
import type { ShareProject } from './friend-sharing'
import { FriendSettingsPage, useFriendSettings } from './friend-settings-page'
import { reviewBranchCard, reviewBranchWriter, matchesExperiment, daemonResults, daemonSwitch, experimentsAcknowledged, gitExperiments, sessionExperiments, switchCard, type DaemonSwitch } from './daemon-settings'
import { gitCard, githubIcon, type GitPreference, type GitPreferences } from './git-experiments'
import { readMacDesktopState } from './legacy-terminal-state.macos'
import styles from './daemon-settings-page.style'

const appBuild = buildLabel(
  ProcessInfo.processInfo.environment.GODDARD_ONE_DEBUG_VERSION ?? null,
  ProcessInfo.processInfo.environment.GODDARD_ONE_DEBUG_COMMIT,
)

const warningKey = 'goddard.one.experiments-warning.v1'

type SwitchValues = Record<DaemonSwitch, boolean> & {
  reviewBranch: string
  employeeSearchDays: number
  coding: CodingValues
  inference: InferenceValues
  jev: JevValues
  computer: ReturnType<typeof computerValues>
  owner: WakuClient | null
}

function useDaemonSwitches(client: WakuClient | null, onDisabled: (disabled: CodingValues['disabled']) => void) {
  const [values, setValues] = useState<SwitchValues | null>(null)
  const [pending, setPending] = useState(false)
  const [failed, setFailed] = useState<DaemonSwitch | 'load' | 'boss' | 'computer' | 'jev' | 'coding' | 'inference' | null>(null)
  const [inferenceRevision, setInferenceRevision] = useState(0)
  const generation = useRef(0)
  const broadcasts = useRef(0)
  const busy = useRef(false)
  const writingBranch = useRef(false)
  const writer = useMemo(() => client && reviewBranchWriter(client), [client])
  const [branchDraft, setBranchDraft] = useState<string | null>(null)
  const [branchFailed, setBranchFailed] = useState(false)
  async function changeBranch(text: string) {
    if (!writer || values?.owner !== client || (busy.current && !writingBranch.current)) return
    const request = ++generation.current
    busy.current = true
    setPending(true)
    writingBranch.current = true
    setBranchDraft(text)
    setBranchFailed(false)
    try {
      const reviewBranch = await writer(text)
      if (generation.current === request) {
        setValues(previous => previous && { ...previous, reviewBranch })
        setBranchDraft(null)
      }
    } catch {
      if (generation.current === request) setBranchFailed(true)
    } finally {
      if (generation.current === request) {
        writingBranch.current = false
        busy.current = false
        setPending(false)
      }
    }
  }
  async function update(field?: DaemonSwitch | ComputerEdit | JevEdit | InferenceEdit | CodingEdit | BossEdit) {
    if (!client || busy.current) return
    const request = ++generation.current
    const revision = broadcasts.current
    const current = () => generation.current === request && broadcasts.current === revision
    busy.current = true
    setPending(true)
    setFailed(null)
    try {
      if (typeof field === 'object') {
        if (values?.owner !== client) return
        if ('employeeSearchDays' in field) {
          const settings = await saveSearchDays(client, values.employeeSearchDays, field, current)
          if (current()) publish(settings)
          return
        }
        if ('coding' in field) {
          const settings = await saveCodingProvider(client, values.coding, field, current)
          if (current()) publish(settings)
          if ('enabled' in field && !field.enabled)
            onDisabled(settings.disabled_providers)
          return
        }
        if ('draft' in field) {
          await saveInference(client, values.inference, field, current)
          if (generation.current !== request) return
          setInferenceRevision(version => version + 1)
          if (!current()) return
          const refreshed = await client.request({ type: 'getSettings' })
          if (refreshed.type !== 'settings') throw new Error('Could not refresh inference providers.')
          if (current()) publish(refreshed.settings)
          return
        }
        if ('backend' in field || 'tier' in field || 'promptRule' in field) {
          const jev = await saveJev(client, values.jev, field, current)
          if (current()) setValues(previous => previous && { ...previous, jev })
          return generation.current === request
        }
        const settings = await editComputerSettings(client, field, current)
        if (current()) publish(settings)
        return generation.current === request
      } else if (field && values) {
        const enabled = await daemonSwitch(field, client, !values[field], current)
        if (current()) setValues((previous) => previous && {
          ...previous,
          [field]: enabled,
          ...(field === 'computer_use_experiment_enabled'
            ? { computer: { ...previous.computer, enabled: false } } : {}),
        })
      } else {
        const response = await client.request({ type: 'getSettings' })
        if (response.type !== 'settings') throw new Error('Daemon settings unavailable.')
        if (current()) publish(response.settings)
      }
    } catch {
      if (generation.current === request && typeof field === 'object' && 'draft' in field)
        setFailed('inference')
      else if (current())
        setFailed(typeof field === 'object' ? ('employeeSearchDays' in field ? 'boss' : 'coding' in field ? 'coding' : 'backend' in field || 'tier' in field || 'promptRule' in field ? 'jev' : 'computer') : field ?? 'load')
    } finally {
      if (generation.current === request) {
        busy.current = false
        setPending(false)
      }
    }
  }
  function publish(settings: DaemonSettings) {
    setValues({
      owner: client,
      reviewBranch: settings.qa_branch,
      employeeSearchDays: settings.employee_chat_search_days,
      boss_experiment_enabled: settings.boss_experiment_enabled,
      counsel_experiment_enabled: settings.counsel_experiment_enabled,
      coding: codingValues(settings),
      inference: inferenceValues(settings),
      jev: jevValues(settings),
      computer: computerValues(settings),
      integrations_enabled: settings.integrations_enabled === true,
      computer_use_experiment_enabled: settings.computer_use_experiment_enabled === true,
      keep_awake: settings.keep_awake,
      subagents_enabled: settings.subagents_enabled,
      wireframes_experiment_enabled: settings.wireframes_experiment_enabled ?? false,
      composer_drafts_experiment_enabled: settings.composer_drafts_experiment_enabled,
    })
    setFailed(null)
  }
  useEffect(() => {
    setValues(null)
    setBranchDraft(null)
    setBranchFailed(false)
    setPending(false)
    setFailed(null)
    const unsubscribe = client?.subscribeSettings((settings) => {
      broadcasts.current++
      publish(settings)
    })
    void update()
    return () => {
      unsubscribe?.()
      writingBranch.current = false
      busy.current = false
      generation.current++
    }
  }, [client])
  return { branchDraft, branchFailed, changeBranch, writingBranch: writingBranch.current, inferenceRevision, values: values?.owner === client ? values : null, pending, failed, update }
}

function SettingsSwitch({ switches, field }: {
  switches: ReturnType<typeof useDaemonSwitches>
  field: DaemonSwitch
}) {
  const { label, description, icon } = switchCard(field, useContext(DesktopLanguage))
  const { values, pending, failed, update } = switches
  const enabled = values?.[field]
  return (
    <SwitchCard
      label={label}
      description={description}
      icon={icon === 'brain' || icon === 'compass' ? appearanceIcons[icon](16) : icon}
      enabled={enabled}
      pending={pending}
      toggle={() => void update(field)}
      retry={failed === 'load' || failed === field ? () => void update() : undefined}
    />
  )
}

function PasteTriggers({ label, value, change }: {
  label: string
  value: string
  change(value: string): void
}) {
  // Keep trailing spaces while typing a phrase. The saved marker is trimmed.
  const [draft, setDraft] = useState<string | null>(null)
  return (
    <Input
      aria-label={label}
      className={styles.pasteTriggers}
      value={draft ?? value}
      onValueChange={text => {
        setDraft(text)
        change(text.trim())
      }}
      onBlur={() => setDraft(null)}
    />
  )
}

function SwitchCard({
  label,
  description,
  icon,
  enabled,
  pending,
  toggle,
  retry,
  error,
  options,
  narrow,
  control,
  afterControl,
  tuning,
  children,
}: {
  tuning?: React.ReactNode
  afterControl?: React.ReactNode
  control?: React.ReactNode
  children?: React.ReactNode
  narrow?: boolean
  options?: string[]
  label: string
  description: string
  icon: string | React.ReactElement
  enabled?: boolean
  pending?: boolean
  toggle?(): void
  retry?: () => void
  error?: string
}) {
  const heading = (
    <section className={tuning ? styles.experimentHeading : styles.card}>
      {typeof icon !== 'string' ? icon : (
        <svg
          width="16"
          height="16"
          viewBox="0 0 24 24"
          stroke="currentColor"
          strokeWidth="2"
          fill="none"
          aria-hidden="true"
        >
          <path d={icon} />
        </svg>
      )}
      <div className={styles.info}>
        <h2 className={styles.label}>
          <SettingTitle>{label}</SettingTitle>
        </h2>
        <div className={styles.description}>{description}</div>
        {children}
        {retry && (
          <button type="button" className={styles.retry} onClick={retry}>
            {error ?? 'Could not load daemon settings. Retry'}
          </button>
        )}
      </div>
      {control ??
        (options ? (
          <select
            aria-label={label}
            value={enabled ? '1' : '0'}
            className={narrow ? styles.strategy : styles.resolution}
            onChange={(event) => {
              if ((event.target.value === '1') !== enabled) toggle?.()
            }}
          >
            {options.map((option, index) => (
              <option key={index} value={String(index)}>
                {option}
              </option>
            ))}
          </select>
        ) : (
          <button
            type="button"
            role="switch"
            aria-label={label}
            aria-checked={!!enabled}
            disabled={pending || enabled === undefined}
            className={enabled ? styles.on : styles.off}
            onClick={toggle}
          >
            <span className={styles.thumb} />
          </button>
        ))}
      {afterControl}
    </section>
  )
  return tuning ? <section className={styles.tunedExperiment}>{heading}{tuning}</section> : heading
}

export function DaemonSettingsPage({
  archive,
  previewTaskId,
  resolveAlert,
  projects,
  friendsEnabled,
  changeFriends,
  dictation,
  voiceBriefing,
  changeVoiceBriefing,
  dictationPreferences,
  changeDictation,
  automationsEnabled,
  changeAutomations,
  selectedProvider,
  providerTerminals,
  onDisabled,
  preferencesOwner,
  notificationPreferences,
  changeNotificationPreference,
  displayPreferences,
  changeDisplayPreference,
  workspacePreferences,
  changeWorkspacePreference,
  gitContext,
  gitPreferences,
  changeGitPreference,
  historyMove,
  initial,
  rememberPage,
  leave,
  routingMode,
  changeRoutingMode,
  localFiles,
  openFriendChat,
  catalogs,
  bossHost,
  client,
  external,
  listener,
  exposure,
  close,
}: {
  resolveAlert: ResolveSyncAlert
  archive: ArchivedSettings
  projects: readonly ShareProject[]
  friendsEnabled: boolean
  changeFriends(enabled: boolean): boolean
  dictation: ComposerDictation
  voiceBriefing: VoiceBriefingSettings
  changeVoiceBriefing(next: VoiceBriefingSettings): boolean
  dictationPreferences: { dictationExperiment: boolean; dictationEnabled: boolean } | null
  changeDictation(field: 'dictationExperiment' | 'dictationEnabled', enabled: boolean): boolean
  automationsEnabled: boolean
  changeAutomations(enabled: boolean): boolean
  selectedProvider?: ProviderKind
  providerTerminals: CodingTerminals
  onDisabled(disabled: CodingValues['disabled']): void
  preferencesOwner: string
  notificationPreferences: TaskNotificationPreferences
  changeNotificationPreference(edit: NotificationEdit): boolean
  displayPreferences: DisplayPreferences
  changeDisplayPreference(field: keyof DisplayPreferences, value: string): void
  workspacePreferences: WorkspacePreferences
  changeWorkspacePreference(edit: WorkspaceEdit): boolean
  gitContext: GitContext
  gitPreferences: GitPreferences
  changeGitPreference(field: GitPreference, enabled: boolean): boolean
  historyMove: React.Ref<(direction: -1 | 1) => void>
  initial: SettingsVisit & { history?: SettingsHistory }
  rememberPage(page: SettingsPage): void
  leave(history: SettingsHistory): void
  routingMode: RoutingMode
  changeRoutingMode(mode: RoutingMode): boolean
  localFiles: boolean
  openFriendChat(id: string): Promise<boolean>
  bossHost: { client: WakuClient | null; style?: string; refresh?: () => void }
  catalogs: WorkspaceCatalogs
  previewTaskId?: string
  client: WakuClient | null
  external: boolean
  listener: ManagedListener | null
  exposure: ListenerMode | null
  close(): void
}) {
  const [query, setQuery] = useState((initial.page === 'experiments' || initial.page === 'boss') ? '' : initial.query ?? '')
  const [history, setHistory] = useState(() => initial.history ?? startSettings(initial.page))
  const page = history.current.page
  useEffect(() => rememberPage(page), [page, rememberPage])
  const content = useRef<HTMLDivElement>(null)
  const beforeSearch = useRef(0)
  const [nextUnreadHint, setNextUnreadHint] = useState<string>()
  const keys = useRef<ReturnType<typeof taskNavigationMatcher> | null>(null)
  useEffect(() => {
    const profile = desktopTaskNavigation()
    keys.current = taskNavigationMatcher(profile)
    setNextUnreadHint(nextUnreadShortcut(profile))
  }, [])
  const jump = useRef<ReturnType<typeof settingJump> | null>(null)
  function visit(next: SettingsPage, destination?: string) {
    jump.current = destination ? settingJump(next, destination) : null
    const offset = query.trim() ? beforeSearch.current : content.current?.scrollTop ?? 0
    setHistory(previous => visitSettings(previous, next, offset))
    setQuery('')
  }
  useImperativeHandle(historyMove, () => move)
  function move(direction: -1 | 1) {
    const target = query.trim() ? null : moveSettings(
      history, direction === -1 ? 'back' : 'forward', content.current?.scrollTop ?? 0,
    )
    if (target) setHistory(target)
    else if (direction === -1) {
      leave({ ...history, current: { page, offset: content.current?.scrollTop ?? 0 } })
    }
  }
  const [acknowledged, setAcknowledged] = useState(false)
  useEffect(() => {
    try {
      const saved = localStorage.getItem(warningKey)
      const accepted = experimentsAcknowledged(saved, saved === '1' ? null : readMacDesktopState())
      setAcknowledged(accepted)
      if (accepted && (initial.page === 'experiments' || initial.page === 'boss') && initial.query) setQuery(initial.query)
    } catch {
      // Unreadable preferences must leave the warning in place.
    }
  }, [])
  function acceptWarning() {
    setAcknowledged(true)
    try {
      localStorage.setItem(warningKey, '1')
    } catch {
      // Show the warning again on the next visit.
    }
  }
  const locale = useContext(DesktopLanguage)
  const sessionGroup = desktopText(locale, 'experiments.group_sessions')
  const reviewGroup = desktopText(locale, 'experiments.group_git')
  const surfaceGroup = desktopText(locale, 'experiments.group_surfaces')
  const friendsExperiment = friendCard(locale)
  const experimentWarning = (
    <section className={styles.warning}>
      <h2 className={styles.warningTitle}>
        <svg
          width="16"
          height="16"
          viewBox="0 0 24 24"
          stroke="currentColor"
          strokeWidth="2"
          fill="none"
          aria-hidden="true"
        >
          <path d="M10.3 3.9 2 18.2A2 2 0 0 0 3.7 21h16.6a2 2 0 0 0 1.7-2.8L13.7 3.9a2 2 0 0 0-3.4 0ZM12 9v4m0 3v1" />
        </svg>
        {desktopText(locale, 'experiments.gate_title')}
      </h2>
      {desktopText(locale, 'experiments.gate_body')}
      <button type="button" className={styles.confirm} onClick={acceptWarning}>
        {desktopText(locale, 'experiments.gate_confirm')}
      </button>
    </section>
  )
  const draft = useListenerDraft(listener)
  const builds = debugBuildRows(
    query,
    appBuild,
    buildLabel(client?.version ?? null, client?.commit),
  )
  const daemon = daemonResults(query, external, listener ? exposure ?? 'off' : null, builds)
  const visible = daemon.some(group => group.visible)
  const switches = useDaemonSwitches(client, onDisabled)
  const staged = useMemo(() => inferenceDraft(), [client])
  useEffect(() => () => staged.clear(), [staged])
  const sessionCards = sessionExperiments(query, acknowledged, locale)
  const branchCard = reviewBranchCard(locale)
  const branchInput = useRef<HTMLInputElement>(null)
  const branchVisible = acknowledged && matchesExperiment(query, reviewGroup, branchCard, locale)
  const branchText = switches.branchDraft ?? switches.values?.reviewBranch ?? ''
  const gitCards = gitExperiments(query, acknowledged, locale)
  const [failedGitPreference, setFailedGitPreference] = useState<GitPreference | null>(null)
  const [friendsFailed, setFriendsFailed] = useState(false)
  const toggleFriends = () => setFriendsFailed(!changeFriends(!friendsEnabled))
  const model = useSnapshot(dictation.state)
  const dictationCard = {
    label: desktopText(locale, 'settings.composer_dictation'),
    description: desktopText(locale, 'settings.composer_dictation_description'),
    icon: <MicrophoneIcon size={16} />,
  }
  const [dictationFailed, setDictationFailed] = useState<string | null>(null)
  const toggleDictation = (field: 'dictationExperiment' | 'dictationEnabled') => {
    if (dictationPreferences)
      setDictationFailed(changeDictation(field, !dictationPreferences[field]) ? null : field)
  }
  const voiceCard = {
    label: desktopText(locale, 'experiments.voice_briefing_title'),
    description: desktopText(locale, 'experiments.voice_briefing_description'),
    icon: appearanceIcons.volume(16),
  }
  const [failedVoice, setFailedVoice] = useState<VoiceBriefingSettings | null>(null)
  function saveVoice(next: VoiceBriefingSettings) {
    setFailedVoice(changeVoiceBriefing(next) ? null : next)
  }
  const voiceMatch = acknowledged && matchesExperiment(query, sessionGroup, voiceCard, locale)
  const experimentMatch = dictationPreferences && acknowledged &&
    matchesExperiment(query, sessionGroup, dictationCard, locale)
  const dictationSearch = [desktopText(locale, 'settings.general'), desktopText(locale, 'settings.group_sessions'),
    dictationCard.label, dictationCard.description].join(' ').toLowerCase()
  const dictationMatch = dictationPreferences?.dictationExperiment &&
    query.trim().toLowerCase().split(/\s+/).every(term => dictationSearch.includes(term))
  const automationExperiment = {
    label: desktopText(locale, 'experiments.automations_title'),
    description: desktopText(locale, 'experiments.automations_description'),
  }
  const [automationFailed, setAutomationFailed] = useState(false)
  const toggleAutomations = () => setAutomationFailed(!changeAutomations(!automationsEnabled))
  const automationCard = acknowledged && matchesExperiment(query, sessionGroup, automationExperiment, locale)
  const friendsCard = acknowledged && matchesExperiment(query, surfaceGroup, friendsExperiment, locale)
  const pairing = usePairingSettings(friendsEnabled ? client : null, query)
  const alerts = useContext(SyncAlerts)
  const friends = useFriendSettings(
    friendsEnabled && (page === 'friends' || query.trim()) ? client : null, query,
  )
  const friendsVisible = friendsEnabled && (pairing.visible || Object.values(friends.rows).some(Boolean) ||
    'sync alerts'.includes(query.trim().toLowerCase()) || alerts.some(alert => matchesSyncAlert(alert, query)))
  const experimentsVisible = voiceMatch || !!experimentMatch || branchVisible || automationCard || friendsCard || !query.trim() || sessionCards.length > 0 || gitCards.length > 0
  const computer = switches.values?.computer_use_experiment_enabled ? switches.values.computer : null
  const computerGroups = computer ? computerResults(query, !external) : []
  const computerVisible = computerGroups.length > 0
  const general = desktopText(locale, 'settings.general')
  const generalCards = generalGitCards(locale, query)
  const workspace = workspaceSettings(locale, query)
  const syncInput = useRef<HTMLInputElement>(null)
  const [syncText, setSyncText] = useState(() => workspacePreferences.syncBranches.join(', '))
  const [failedWorkspace, setFailedWorkspace] = useState<
    Partial<Record<keyof WorkspacePreferences, WorkspaceEdit>>
  >({})
  function applyWorkspace(edit: WorkspaceEdit) {
    const field = Object.keys(edit)[0]!
    const saved = changeWorkspacePreference(edit)
    setFailedWorkspace((previous) => ({ ...previous, [field]: saved ? undefined : edit }))
  }
  function retryWorkspace(edit?: WorkspaceEdit) {
    return edit ? () => applyWorkspace(edit) : undefined
  }
  const gitVisible = !!workspace.base || !!workspace.sync || generalCards.length > 0
  const voiceGroup = desktopText(locale, 'settings.group_voice')
  function generalCard(label: string, description: string, group = '') {
    const search = [desktopText(locale, 'settings.general'), group, label, description].join(' ').toLowerCase()
    return query.trim().toLowerCase().split(/\s+/).every(term => search.includes(term))
      ? { label, description } : null
  }
  const localCard = !external && generalCard(
    desktopText(locale, 'settings.local_by_default'),
    desktopText(locale, 'settings.local_by_default_description'),
  )
  const micCard = generalCard(
    desktopText(locale, 'settings.microphone'),
    desktopText(locale, 'settings.microphone_description'),
    voiceGroup,
  )
  const notifications = notificationCards(locale, query, notificationPreferences.completionSoundEnabled)
  const terminal = useSnapshot(terminalPreferences)
  const fonts = useSnapshot(desktopFonts)
  const families = useSnapshot(fontFamilies)
  const markdown = useSnapshot(markdownPreview)
  const { terminalFontSize } = fonts
  const { saved: theme } = useSnapshot(desktopTheme)
  const sidebarRows = sidebarSettings(locale, query, nextUnreadHint, displayPreferences.recentTranscriptLimit)
  const appearance = appearanceRows(locale, query, fonts, displayPreferences.sidebarComposerDrafts)
  const guided = useSnapshot(guidedReading)
  type SettingField = Dial | AppearanceField | keyof DisplayPreferences
  const [appearanceError, setAppearanceError] = useState<{ field: SettingField; value: string } | null>(null)
  function changeAppearance(field: SettingField, value: string) {
    try {
      if (field === 'mode' || field === 'light' || field === 'dark')
        saveTheme(preferencesOwner, field, value, localStorage)
      else if (field === 'accent') {
        if (!changeWorkspacePreference({ accent: value === 'true' })) throw new Error()
      } else if (field === 'uiFontFamily' || field === 'codeFontFamily')
        saveFamily(preferencesOwner, field, value, localStorage)
      else if (field === 'guidedReading' || field === 'fixation' || field === 'saccade' || field === 'opacity')
        saveGuidedReading(preferencesOwner, field === 'guidedReading' ? 'enabled' : field, value, localStorage)
      else if (field === 'markdown') setMarkdownPreview(value === 'true', localStorage)
      else if (field === 'uiFontSize' || field === 'codeFontSize' || field === 'terminalFontSize')
        setDesktopFontSize(field, Number(value))
      else {
        changeDisplayPreference(field, value)
        // A search in the previous language can hide the picker after the switch.
        if (field === 'language' && query.trim()) visit('appearance')
      }
      setAppearanceError(previous => previous?.field === field ? null : previous)
    } catch {
      setAppearanceError({ field, value })
    }
  }
  const terminalRows = terminalSettingsRows(locale, query, terminalFontSize)
  const terminalTitle = desktopText(locale, 'settings.terminal')
  const [terminalError, setTerminalError] = useState<TerminalEdit | null>(null)
  function changeTerminal(edit: TerminalEdit) {
    try {
      if (edit.field === 'font') setDesktopFontSize('terminalFontSize', edit.value)
      else saveTerminalPreference(preferencesOwner, edit, localStorage)
      setTerminalError(previous => previous?.field === edit.field ? null : previous)
    } catch {
      setTerminalError(edit)
    }
  }
  const headers = providerHeaders(locale, query, external)
  const codingRows = matchingCoding(locale, query, switches.values?.coding)
  const inferenceRows = matchingInference(locale, query)
  const stats = useJevUsage(page === 'jev' || !!query.trim() ? client : undefined)
  const actionChoices = useSnapshot(suggestions.state)
  const promptChoices = useSnapshot(suggestedPrompts.state)
  const jevContent = useMemo(() => jevSections(locale, query, stats, switches.values?.jev.prompts, promptChoices.overrides, actionChoices.disabled),
    [locale, query, stats, switches.values?.jev.prompts, promptChoices.overrides, actionChoices.disabled])
  const integrations = switches.values?.integrations_enabled
  const integrationTitle = desktopText(locale, 'settings.integrations')
  const integrationTerms = [integrationTitle, desktopText(locale, 'settings.integrations_keywords'),
    desktopText(locale, 'mcp_servers.title')].join(' ').toLowerCase()
  const integrationsVisible = !!integrations && query.trim().toLowerCase().split(/\s+/).every(term => integrationTerms.includes(term))
  const archived = desktopText(locale, 'settings.archived')
  const archiveTerms = [archived, desktopText(locale, 'settings.archived_keywords'),
    desktopText(locale, 'settings.archived_description')].join(' ').toLowerCase()
  const archiveVisible = query.trim().toLowerCase().split(/\s+/).every(term => archiveTerms.includes(term))
  const commands = useCommandSettings(client?.connected && (page === 'commands' || !!query.trim()) ? client : null, locale, query,
    initial.page === 'commands' && initial.add ? close : undefined)
  const gitTitle = desktopText(locale, 'settings.git')
  const gitSearch = (gitTitle + ' ' + desktopText(locale, 'settings.git_keywords')).toLowerCase()
  const showRepository = gitPreferences.worktreeManagement && query.trim().toLowerCase().split(/\s+/).every(term => gitSearch.includes(term))
  const bossCards = bossRows(locale, query, acknowledged, switches.values?.boss_experiment_enabled)
  const [avatarSave, setAvatarSave] = useState<{ owner: WakuClient; failed: boolean } | null>(null)
  const avatarFailed = avatarSave?.owner === bossHost.client && avatarSave?.failed
  async function changeAvatar(value: string) {
    const owner = bossHost.client
    if (!owner || !bossHost.style || (avatarSave && !avatarSave.failed)) return
    setAvatarSave({ owner, failed: false })
    try {
      await saveBossStyle(owner, value)
      setAvatarSave(null)
    } catch {
      setAvatarSave({ owner, failed: true })
    } finally {
      bossHost.refresh?.()
    }
  }
  const pages = { boss: !query.trim() || bossCards.length > 0, git: showRepository, appearance: appearance.length > 0, commands: !!client?.connected && commands.visible, archived: archiveVisible, integrations: integrationsVisible, general: !!localCard || !!micCard || !!dictationMatch || !!workspace.mode || sidebarRows.length > 0 || gitVisible || notifications.length > 0, terminal: terminalRows.length > 0, providers: !!headers.coding || !!headers.inference || codingRows.length > 0 || inferenceRows.length > 0, jev: jevMatches(locale,query) || jevContent.visible, daemon: visible, computer: computerVisible, friends: friendsVisible, experiments: experimentsVisible }
  const searching = !!query.trim()
  const navigation = settingsPageOrder.filter(item => pages[item])
  const active = searching ? undefined : pages[page] ? page : navigation[0]
  const shows = (item: SettingsPage) => searching ? pages[item] : active === item
  const headings = useRef<Record<string, HTMLButtonElement | null>>({})
  const target = useRef<string | undefined>(undefined)
  const labels: Record<SettingsPage, string> = {
    boss: desktopText(locale, 'settings.boss'), git: gitTitle, general, appearance: desktopText(locale, 'settings.appearance'), commands: desktopText(locale, 'settings.commands'), terminal: terminalTitle, providers: desktopText(locale, 'settings.providers'),
    jev: desktopText(locale, 'settings.jev'), friends: desktopText(locale, 'settings.friends'), computer: desktopText(locale, 'settings.computer_use'),
    archived, integrations: integrationTitle, daemon: desktopText(locale, 'settings.daemon'), experiments: desktopText(locale, 'settings.experiments'),
  }
  const showProviders = shows('providers')
  const waitingForPage = !!client && !switches.values && !switches.failed &&
    (page === 'integrations' || page === 'computer' || page === 'providers' || page === 'jev')
  useLayoutEffect(() => {
    if (content.current && !waitingForPage) content.current.scrollTop = history.current.offset
  }, [history.current, waitingForPage])
  useLayoutEffect(() => {
    target.current = undefined
    if (content.current) content.current.scrollTop = 0
  }, [query])
  useLayoutEffect(() => {
    if (searching || !jump.current) return
    jump.current.reveal(active)
    jump.current = null
  }, [searching, active])
  const [visitedProviders, setVisitedProviders] = useState(false)
  useEffect(() => {
    if (showProviders) setVisitedProviders(true)
  }, [showProviders])
  useEffect(() => () => providerTerminals.dismissUnstarted(), [providerTerminals, client])
  const showComputerPage = shows('computer')
  const probe = useComputerPermissions(showComputerPage && !external ? client : null)
  const showExperimentsPage = shows('experiments')
  useEffect(() => {
    // A palette link may arrive before this dialog's own settings read.
    const confirmed = switches.values || switches.failed === 'load' || !client
    if (confirmed && !integrations) {
      setHistory(previous => removeSettingsPage(previous, 'integrations'))
      if (page === 'integrations') setQuery('')
    }
    if (confirmed && !computer) {
      setHistory(previous => removeSettingsPage(previous, 'computer'))
      if (page === 'computer') setQuery('')
    }
    if (!gitPreferences.worktreeManagement) {
      setHistory(previous => removeSettingsPage(previous, 'git'))
      if (page === 'git') setQuery('')
    }
    if (!friendsEnabled) {
      setHistory(previous => removeSettingsPage(previous, 'friends'))
      if (page === 'friends') setQuery('')
    }
  }, [page, computer, integrations, gitPreferences.worktreeManagement, friendsEnabled, switches.values, switches.failed, client])
  const terms = searching ? query.trim().toLowerCase().split(/\s+/) : []
  const results: { page: SettingsPage; source: MatchSource; body: ReactNode; key: string }[] = []
  function add(item: SettingsPage, source: MatchSource, body: ReactNode) {
    // A single editor must retain its draft even when its rank changes.
    const split = item === 'boss' || item === 'appearance' || item === 'general' || item === 'terminal' || item === 'experiments' || item === 'computer'
    results.push({ page: item, source, body, key: split ? item + '-' + source : item })
  }
  const gitGroup = desktopText(locale, 'settings.group_git')
  const sessions = desktopText(locale, 'settings.group_sessions')
  const notificationGroup = desktopText(locale, 'settings.group_notifications')
  function sessionCard(row: (typeof sidebarRows)[number]) {
    const { field, label, description } = row
    const failed = appearanceError?.field === field ? appearanceError : null
    return <SwitchCard
      key={field}
      label={label}
      description={description}
      icon={field === 'recentTranscriptLimit' ? appearanceIcons.folderClock(16)
        : row.options.length ? appearanceIcons.hourglass(16)
        : field === 'starredIdleBeforeUnseen' || field === 'preferStarredWhenNothingUnread' ? commandIcons.star(16)
        : field === 'keepScrollOnSend' ? appearanceIcons.pin(16)
        : field === 'threeFingerSwipeNavigation' ? appearanceIcons.hand(16)
        : field === 'sidebarShortcutTags' ? appearanceIcons.keyboard(16)
        : field === 'sidebarComposerDrafts' ? commandIcons.compose(16)
        : field === 'sidebarGroupRelatedTasks' ? commandIcons.fork(16)
        : 'M15 10l5 5-5 5M4 4v7a4 4 0 0 0 4 4h12'}
      retry={failed ? () => changeAppearance(field, failed.value) : undefined}
      error={desktopText(locale, 'common.retry')}
      enabled={!!displayPreferences[field]}
      toggle={() => changeAppearance(field, String(!displayPreferences[field]))}
      control={row.options.length ? (
        <AppearanceMenu row={row} value={String(displayPreferences[field])}
          change={value => changeAppearance(field, value)} />
      ) : field === 'pasteSubmitWords' ? (
        <PasteTriggers label={label} value={failed?.value ?? displayPreferences[field]}
          change={value => changeAppearance(field, value)} />
      ) : undefined}
    />
  }
  for (const source of matchSources) {
    if (!searching && source !== 'setting') break
    const belongs = (row: { label: string; description?: string }, group?: string) =>
      settingSource(terms, row, group) === source
    const showLocal = localCard && belongs(localCard)
    const showMic = micCard && belongs(micCard, voiceGroup)
    const showDictation = dictationMatch && belongs(dictationCard, sessions)
    const sidebarCards = sidebarRows.filter(row => belongs(row, sessions))
    const mode = workspace.mode && belongs(workspace.mode, sessions) ? workspace.mode : null
    const base = workspace.base && belongs(workspace.base, gitGroup) ? workspace.base : null
    const sync = workspace.sync && belongs(workspace.sync, gitGroup) ? workspace.sync : null
    const gitRows = generalCards.filter((row) => belongs(row, gitGroup))
    const cards = notifications
      .map((group) => group.filter((row) => belongs(row, notificationGroup)))
      .filter((group) => group.length)
    const hasGit = !!base || !!sync || gitRows.length > 0
    if (shows('general') && (showLocal || showMic || showDictation || mode || sidebarCards.length || hasGit || cards.length))
      add(
        'general',
        source,
        <>
          {showLocal && localCard && (
            <SwitchCard {...localCard} icon={appearanceIcons.local(16)} control={false} />
          )}
          {(showDictation || mode || sidebarCards.length > 0) && (
            <section className={styles.group}>
              <h2 className={styles.groupTitle}>{desktopText(locale, 'settings.group_sessions')}</h2>
              <div className={styles.cards}>
                {mode && <SwitchCard
                  label={mode.label}
                  description={mode.description}
                  icon="M3 5a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"
                  retry={retryWorkspace(failedWorkspace.defaultWorkspace)}
                  error="Could not save this setting. Retry"
                  control={
                    <select
                      aria-label={mode.label}
                      className={styles.workspaceMode}
                      value={workspacePreferences.defaultWorkspace ?? 'last_used'}
                      onChange={(event) => {
                        const value = workspaceModes.find((item) => item === event.target.value)
                        if (value) applyWorkspace({ defaultWorkspace: value })
                      }}
                    >
                      {workspaceModes.map((value, index) => (
                        <option key={value} value={value}>
                          {mode.options[index]}
                        </option>
                      ))}
                    </select>
                  }
                />}
                {sidebarCards.filter(row => row.field !== 'threeFingerSwipeNavigation').map(sessionCard)}
                {showDictation && (
                  <SwitchCard
                    {...dictationCard}
                    enabled={dictationPreferences?.dictationEnabled}
                    toggle={() => toggleDictation('dictationEnabled')}
                    retry={dictationFailed === 'dictationEnabled' ? () => toggleDictation('dictationEnabled') : undefined}
                    error="Could not save this setting. Retry"
                    afterControl={
                      <button type="button" className={styles.downloadModel}
                        disabled={!client?.connected || model.downloading}
                        onClick={() => void dictation.download()}>
                        {desktopText(locale, model.downloading ? 'settings.composer_dictation_downloading'
                          : model.downloaded ? 'settings.composer_dictation_model_ready' : 'settings.composer_dictation_download')}
                      </button>
                    }
                  >
                    {model.downloadError && <div role="alert" className={styles.retry}>{model.downloadError}</div>}
                  </SwitchCard>
                )}
                {sidebarCards.filter(row => row.field === 'threeFingerSwipeNavigation').map(sessionCard)}
              </div>
            </section>
          )}
          {hasGit && (
            <section className={styles.group}>
              <h2 className={styles.groupTitle}>{desktopText(locale, 'settings.group_git')}</h2>
              <div className={styles.cards}>
                {base && (
                  <SwitchCard
                    label={base.label}
                    description={base.description}
                    icon="M6 3v12M18 9a9 9 0 0 1-9 9M6 15a3 3 0 1 0 0 6 3 3 0 0 0 0-6M18 3a3 3 0 1 0 0 6 3 3 0 0 0 0-6"
                    retry={retryWorkspace(failedWorkspace.defaultBase)}
                    error="Could not save this setting. Retry"
                    control={
                      <select
                        aria-label={base.label}
                        className={styles.workspaceBase}
                        value={workspacePreferences.defaultBase ? 'default' : 'last'}
                        onChange={(event) =>
                          applyWorkspace({ defaultBase: event.target.value === 'default' })
                        }
                      >
                        <option value="default">{base.options[0]}</option>
                        <option value="last">{base.options[1]}</option>
                      </select>
                    }
                  />
                )}
                {sync && (
                  <SwitchCard
                    label={sync.label}
                    description={sync.description}
                    icon="M21 12a9 9 0 1 1-2.6-6.4L21 8M21 2v6h-6"
                    enabled={workspacePreferences.syncDefault}
                    toggle={() => applyWorkspace({ syncDefault: !workspacePreferences.syncDefault })}
                    retry={retryWorkspace(failedWorkspace.syncBranches ?? failedWorkspace.syncDefault)}
                    error="Could not save this setting. Retry"
                  >
                    <Input
                      className={styles.syncBranches}
                      aria-label={desktopText(locale, 'settings.new_worktree_sync_branches')}
                      placeholder={desktopText(locale, 'settings.new_worktree_sync_branches_placeholder')}
                      ref={syncInput}
                      onFocus={() => syncInput.current?.select()}
                      value={syncText}
                      onValueChange={(value) => {
                        setSyncText(value)
                        applyWorkspace({ syncBranches: syncBranchNames(value) })
                      }}
                    />
                  </SwitchCard>
                )}
                {gitRows.map(({ field, label, description, icon, options }) => {
                  const enabled = gitPreferences[field]
                  const toggle = () =>
                    setFailedGitPreference(changeGitPreference(field, !enabled) ? null : field)
                  return (
                    <SwitchCard
                      key={field}
                      label={label}
                      description={description}
                      icon={icon}
                      enabled={enabled}
                      toggle={toggle}
                      options={options}
                      narrow={field === 'syncWithMerge'}
                      retry={failedGitPreference === field ? toggle : undefined}
                      error="Could not save this setting. Retry"
                    />
                  )
                })}
              </div>
            </section>
          )}
          {cards.length > 0 && (
            <NotificationSettingsGroup
              cards={cards}
              preferences={notificationPreferences}
              change={changeNotificationPreference}
            />
          )}
          {showMic && micCard && (
            <section className={styles.group}>
              <h2 className={styles.groupTitle}>{voiceGroup}</h2>
              <SwitchCard
                {...micCard}
                icon={<MicrophoneIcon size={16} />}
                retry={appearanceError?.field === 'voiceInputDeviceUid'
                  ? () => changeAppearance('voiceInputDeviceUid', appearanceError.value) : undefined}
                error={desktopText(locale, 'common.retry')}
                control={<MicrophoneMenu
                  locale={locale}
                  value={displayPreferences.voiceInputDeviceUid}
                  change={value => changeAppearance('voiceInputDeviceUid', value)}
                />}
              />
            </section>
          )}
        </>,
      )
    const transcriptGroup = desktopText(locale, 'settings.group_transcript')
    const appearanceCards = appearance.filter(row => !row.transcript && belongs(row))
    const transcriptCards = appearance.filter(row => row.transcript && belongs(row, transcriptGroup))
    function appearanceCard(row: typeof appearance[number]) {
      const { field, label, description, icon } = row
      const failed = appearanceError?.field === field ? appearanceError : null
      const change = (value: string) => changeAppearance(field, value)
      if (field === 'guidedReading') {
        const error = appearanceError && ['guidedReading', 'fixation', 'saccade', 'opacity'].includes(appearanceError.field)
          ? appearanceError : null
        return (
          <Fragment key={field}>
            <SwitchCard
              label={label}
              description={description}
              icon={appearanceIcons.book(16)}
              enabled={guided.enabled}
              toggle={() => change(String(!guided.enabled))}
              retry={error ? () => changeAppearance(error.field, error.value) : undefined}
              error={desktopText(locale, 'common.retry')}
            />
            {guided.enabled && <GuidedReadingSliders commit={changeAppearance} />}
          </Fragment>
        )
      }
      const enabled = field === 'showResponseTokenSpeed'
        ? displayPreferences.showResponseTokenSpeed : workspacePreferences.accent
      const retry = field === 'markdown' && markdown.unsaved
        ? () => change(String(markdown.enabled))
        : failed ? () => change(failed.value) : undefined
      return (
        <SwitchCard
          key={field}
          label={label}
          description={description}
          icon={icon === 'languages' ? commandIcons.languages(16) : appearanceIcons[icon](16)}
          retry={retry}
          error={desktopText(locale, 'common.retry')}
          enabled={enabled}
          toggle={() => change(String(!enabled))}
          control={field === 'accent' || field === 'showResponseTokenSpeed' ? undefined : field === 'uiFontFamily' || field === 'codeFontFamily' ? (
            <FontPicker field={field} label={label} value={families[field]} change={change} />
          ) : (
            <AppearanceMenu
              row={row}
              value={field === 'mode' || field === 'light' || field === 'dark'
                ? theme[field] : field === 'language' || field === 'sidebarDraftPreviewColor'
                  ? displayPreferences[field] : field === 'markdown' ? String(markdown.enabled)
                    : field === 'compactOnSend' ? String(displayPreferences.compactOnSend) : String(fonts[field])}
              change={change}
            />
          )}
        />
      )
    }
    if (shows('appearance') && (appearanceCards.length || transcriptCards.length))
      add('appearance', source,
        <>
          {!!appearanceCards.length && <div className={styles.cards}>{appearanceCards.map(appearanceCard)}</div>}
          {!!transcriptCards.length && (
            <section className={styles.group}>
              <h2 className={styles.groupTitle}>{transcriptGroup}</h2>
              <div className={styles.cards}>{transcriptCards.map(appearanceCard)}</div>
            </section>
          )}
        </>,
      )
    const terminalCards = terminalRows.filter((row) => belongs(row))
    if (shows('terminal') && terminalCards.length)
      add(
        'terminal',
        source,
        <div className={styles.cards}>
          {terminalCards.map(({ field, label, description, options, icon }) => (
            <SwitchCard
              key={field}
              label={label}
              description={description}
              icon={icon}
              retry={terminalError?.field === field ? () => changeTerminal(terminalError) : undefined}
              error="Could not save this setting. Retry"
              enabled={terminal.copyOnSelect}
              toggle={() => changeTerminal({ field: 'copyOnSelect', value: !terminal.copyOnSelect })}
              control={
                field === 'copyOnSelect' ? undefined : (
                  <select
                    aria-label={label}
                    className={
                      field === 'font'
                        ? styles.terminalFont
                        : field === 'modifier'
                          ? styles.workspaceMode
                          : styles.resolution
                    }
                    value={String(field === 'font' ? terminalFontSize : terminal[field])}
                    onChange={(event) => {
                      const value = event.target.value
                      if (!options.some((option) => option.value === value)) return
                      if (field === 'font') changeTerminal({ field, value: Number(value) })
                      else if (field === 'modifier')
                        changeTerminal({ field, value: value === 'alt' ? 'alt' : 'cmd_or_ctrl' })
                      else changeTerminal({ field, value: value === 'true' })
                    }}
                  >
                    {options.map((option) => (
                      <option key={option.value} value={option.value}>
                        {option.label}
                      </option>
                    ))}
                  </select>
                )
              }
            />
          ))}
        </div>,
      )
    const showVoice = voiceMatch && belongs(voiceCard, sessionGroup)
    const showDictationExperiment = experimentMatch && belongs(dictationCard, sessionGroup)
    const showAutomations = automationCard && belongs(automationExperiment, sessionGroup)
    const bossMatches = bossCards.filter(row => belongs(row))
    if (shows('boss') && (!searching || bossMatches.length)) {
      const options = bossOptions(locale)
      add('boss', source, !acknowledged ? experimentWarning : (
        <div className={styles.daemonCards}>
          {bossMatches.map(({ id, ...card }) => {
            if (id === 'enabled')
              return <SettingsSwitch key={id} switches={switches} field="boss_experiment_enabled" />
            if (id === 'groups' || id === 'panel') {
              const field = id === 'groups' ? 'sidebarEmployeeGroups' : 'employeeChatsInBossPanel'
              return <SwitchCard key={id} {...card}
                icon={id === 'groups' ? appearanceIcons.panelLeft(16) : appearanceIcons.employeeChat(16)}
                enabled={displayPreferences[field]}
                error="Could not save this setting. Retry"
                retry={appearanceError?.field === field ? () => changeAppearance(field, appearanceError.value) : undefined}
                toggle={() => changeAppearance(field, String(!displayPreferences[field]))}
              />
            }
            const avatar = id === 'style'
            return (
              <SwitchCard key={id} {...card}
                icon={avatar ? appearanceIcons.userRound(16) : appearanceIcons.search(16)}
                retry={avatar
                  ? avatarFailed ? () => { setAvatarSave(null); bossHost.refresh?.() } : undefined
                  : switches.failed === 'boss' ? () => void switches.update() : undefined}
                control={
                  <select
                    aria-label={card.label}
                    className={avatar ? styles.workspaceBase : styles.strategy}
                    value={avatar ? bossHost.style ?? 'gaze' : String(switches.values?.employeeSearchDays)}
                    disabled={switches.pending || (avatar && (!bossHost.client || !bossHost.style || (!!avatarSave && !avatarSave.failed)))}
                    onChange={event => {
                      const value = event.target.value
                      if (avatar) void changeAvatar(value)
                      else void switches.update({ employeeSearchDays: Number(value) })
                    }}
                  >
                    {options[id].map(option => (
                      <option key={option.value} value={option.value}>{option.label}</option>
                    ))}
                  </select>
                }
              />
            )
          })}
        </div>
      ))
    }
    const agentRows = sessionCards.filter((field) => belongs(switchCard(field, locale), sessionGroup))
    const showBranch = branchVisible && belongs(branchCard, reviewGroup)
    const reviewRows = gitCards.filter((field) => belongs(gitCard(field, locale), reviewGroup))
    const showFriends = friendsCard && belongs(friendsExperiment, surfaceGroup)
    if (showExperimentsPage && (!searching || showVoice || showDictationExperiment || showAutomations || agentRows.length || reviewRows.length || showBranch || showFriends))
      add(
        'experiments',
        source,
        <>
          {!acknowledged && experimentWarning}
          {acknowledged && (
            <>
              {!query.trim() && (
                <div className={styles.intro}>
                  {desktopText(locale, 'settings.experiments_description')}
                </div>
              )}
              {(showVoice || showDictationExperiment || showAutomations || agentRows.length > 0) && (
                <section className={styles.group}>
                  <h2 className={styles.groupTitle}>{sessionGroup}</h2>
                  <div className={styles.cards}>
                    {agentRows.includes('subagents_enabled') && (
                      <SettingsSwitch switches={switches} field="subagents_enabled" />
                    )}
                    {showAutomations && (
                      <SwitchCard
                        {...automationExperiment}
                        icon={commandIcons.zap(16)}
                        enabled={automationsEnabled}
                        toggle={toggleAutomations}
                        retry={automationFailed ? toggleAutomations : undefined}
                        error="Could not save this setting. Retry"
                      />
                    )}
                    {showDictationExperiment && (
                      <SwitchCard
                        {...dictationCard}
                        enabled={dictationPreferences?.dictationExperiment}
                        toggle={() => toggleDictation('dictationExperiment')}
                        retry={dictationFailed === 'dictationExperiment' ? () => toggleDictation('dictationExperiment') : undefined}
                        error="Could not save this setting. Retry"
                      />
                    )}
                    {showVoice && (
                      <SwitchCard
                        {...voiceCard}
                        enabled={voiceBriefing.voice_briefing_enabled}
                        toggle={() => saveVoice({ ...voiceBriefing, voice_briefing_enabled: !voiceBriefing.voice_briefing_enabled })}
                        retry={failedVoice ? () => saveVoice(failedVoice) : undefined}
                        error={desktopText(locale, 'common.retry')}
                        tuning={voiceBriefing.voice_briefing_enabled && (
                          <VoiceBriefingTuning
                            locale={locale}
                            settings={voiceBriefing}
                            save={saveVoice}
                            providerReady={!!switches.values?.inference[voiceBriefing.voice_briefing_provider]?.stored}
                            evalReady={!!switches.values?.jev.ready}
                          />
                        )}
                      />
                    )}
                    {agentRows.filter(field => field !== 'subagents_enabled').map((field) => (
                      <SettingsSwitch key={field} switches={switches} field={field} />
                    ))}
                  </div>
                </section>
              )}
              {(reviewRows.length > 0 || showBranch) && (
                <section className={styles.group}>
                  <h2 className={styles.groupTitle}>{reviewGroup}</h2>
                  <div className={styles.cards}>
                    {reviewRows.map((field) => {
                      const toggle = () =>
                        setFailedGitPreference(
                          changeGitPreference(field, !gitPreferences[field]) ? null : field,
                        )
                      return (
                        <SwitchCard
                          key={field}
                          {...gitCard(field, locale)}
                          icon={
                            field === 'reviewQueue' ? commandIcons.queue(16) :
                            field === 'projectsPage' ? appearanceIcons.projects(16) :
                            field === 'worktreeManagement' ? <GitActionIcon name="branch" size={16} /> :
                            field === 'gitPanel'
                              ? 'M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2ZM15 3v18'
                              : githubIcon
                          }
                          enabled={gitPreferences[field]}
                          toggle={toggle}
                          retry={failedGitPreference === field ? toggle : undefined}
                          error="Could not save this setting. Retry"
                        />
                      )
                    })}
                    {showBranch && (
                      <SwitchCard
                        label={branchCard.label}
                        description={branchCard.description}
                        icon={<GitActionIcon name="branch" size={16} />}
                        control={false}
                        retry={switches.branchFailed ? () => void switches.changeBranch(branchText)
                          : switches.failed === 'load' ? () => void switches.update() : undefined}
                        error={desktopText(locale, 'common.retry')}
                      >
                        <Input
                          className={styles.syncBranches}
                          aria-label={branchCard.label}
                          placeholder={branchCard.placeholder}
                          ref={branchInput}
                          onFocus={() => branchInput.current?.select()}
                          disabled={!switches.values || (switches.pending && !switches.writingBranch)}
                          value={branchText}
                          onValueChange={text => void switches.changeBranch(text)}
                        />
                      </SwitchCard>
                    )}
                  </div>
                </section>
              )}
              {showFriends && (
                <section className={styles.group}>
                  <h2 className={styles.groupTitle}>{surfaceGroup}</h2>
                  <div className={styles.cards}>
                    <SwitchCard
                      {...friendsExperiment}
                      enabled={friendsEnabled}
                      toggle={toggleFriends}
                      retry={friendsFailed ? toggleFriends : undefined}
                      error="Could not save this setting. Retry"
                    />
                  </div>
                </section>
              )}
            </>
          )}
        </>,
      )
  }

  // Keep stateful editors mounted only once, including their drafts during search.
  function panelSource(item: SettingsPage): MatchSource {
    return searching && terms.every((term) => labels[item].toLowerCase().includes(term)) ? 'page' : 'setting'
  }
  if (showProviders || visitedProviders)
    add(
      'providers',
      panelSource('providers'),
      <div hidden={!showProviders} className={styles.daemonCards}>
        {(switches.failed === 'coding' || switches.failed === 'inference' || switches.failed === 'load') && (
          <button type="button" className={styles.retry} onClick={() => void switches.update()}>
            Could not confirm provider settings. Reload
          </button>
        )}
        {client && switches.values ? (
          <>
            <CodingProvidersCard
              header={headers.coding}
              searching={searching}
              kinds={codingRows}
              client={client}
              terminals={providerTerminals}
              visible={showProviders}
              external={external}
              values={switches.values.coding}
              pending={switches.pending}
              save={(edit) => void switches.update(edit)}
            />
            {(headers.inference || inferenceRows.length > 0) && (
              <InferenceSettingsCard
                header={headers.inference}
                kinds={inferenceRows}
                values={switches.values.inference}
                draft={staged}
                save={(remove) => void switches.update({ draft: staged, remove })}
                pending={switches.pending}
                revision={switches.inferenceRevision}
              />
            )}
          </>
        ) : (
          <div role="status">{client ? 'Loading…' : 'The daemon is disconnected.'}</div>
        )}
      </div>,
    )
  for (const { source, key, rows, sections, builds, hostEditor } of daemon) {
    const body = (
      <div hidden={!shows('daemon')} className={styles.daemonCards}>
        {listener && (
          <ListenerSettings draft={draft} rows={rows} listener={listener} client={client} searching={searching} />
        )}
        {hostEditor && (
          <div hidden={!sections.hosts}>
            <RemoteHostSettings catalogs={catalogs} add={initial.page === 'daemon' && !!initial.add} />
          </div>
        )}
        {sections.external && (
          <section className={styles.card}>
            <svg
              width="16"
              height="16"
              viewBox="0 0 24 24"
              stroke="currentColor"
              strokeWidth="2"
              fill="none"
              aria-hidden="true"
            >
              <path d="m2 22 4-4m12-12 4-4M8 12l4 4-2 2a3 3 0 0 1-4-4zM16 12l-4-4 2-2a3 3 0 0 1 4 4zM9 13l2-2m0 4 2-2" />
            </svg>
            <div className={styles.info}>
              <h2 className={styles.label}>
                <SettingTitle>External daemon</SettingTitle>
              </h2>
              <div className={styles.description}>
                This desktop is connected to a daemon managed outside Goddard. Configure its listener, browser
                origins, and token on that host.
              </div>
            </div>
          </section>
        )}
        {sections.awake && <SettingsSwitch switches={switches} field="keep_awake" />}
        {builds.length > 0 && <BuildCard rows={builds} />}
      </div>
    )
    results.push({ page: 'daemon', source, key, body })
  }
  if (shows('git'))
    add('git', panelSource('git'), <GitSettingsPage context={gitContext} client={client} />)
  if (shows('commands'))
    add('commands', panelSource('commands'), <CommandSettingsPage {...commands} locale={locale} />)
  if (shows('archived'))
    add('archived', panelSource('archived'), <ArchivedSettingsPage archive={archive} locale={locale} />)
  if (shows('integrations') && client && switches.values)
    add('integrations', panelSource('integrations'),
      <IntegrationSettingsPage client={client} locale={locale} coding={switches.values.coding} selected={selectedProvider} />)
  if (shows('friends'))
    add(
      'friends',
      panelSource('friends'),
      <FriendSettingsPage
        feed={friends}
        resolveAlert={resolveAlert}
        projects={projects}
        pairing={pairing}
        local={localFiles}
        openChat={openFriendChat}
        client={client}
        query={query}
      />,
    )
  if (showComputerPage && computer && client) {
    const permissions = computerGroups.find(({ rows }) =>
      rows.access || rows.screenRecording || rows.accessibility)
    for (const { source, rows } of computerGroups) {
      add(
        'computer',
        source,
        <ComputerSettingsPage
          probe={{ ...probe, error: probe.error && source === permissions?.source }}
          local={!external}
          values={computer}
          rows={rows}
          searching={searching}
          pending={switches.pending}
          failed={switches.failed === 'computer' && source === computerGroups[0]?.source}
          update={switches.update}
        />,
      )
    }
  }
  if (shows('jev'))
    add(
      'jev',
      panelSource('jev'),
      <>
        {(switches.failed === 'jev' || switches.failed === 'load') && (
          <button type="button" className={styles.retry} onClick={() => void switches.update()}>
            Could not update Jev settings. Reload
          </button>
        )}
        {client && switches.values ? (
          <JevSettingsPage
            previewTaskId={previewTaskId}
            staged={staged}
            client={client}
            values={switches.values.jev}
            change={(edit) => switches.update(edit)}
            pending={switches.pending}
            mode={routingMode}
            setMode={changeRoutingMode}
            query={query}
            sections={jevContent}
            stats={stats}
          />
        ) : (
          <div role="status">{client ? 'Loading…' : 'The daemon is disconnected.'}</div>
        )}
      </>,
    )
  const ordered = rankedSettings(results)
  const matches = ordered.filter((row) => pages[row.page])
  const ids = matches.map((row) => row.key)
  const sidebar = searching ? [...new Set(matches.map((row) => row.page))] : navigation
  const icons: Record<SettingsPage, ReactNode> = {
    general: (
      <svg
        width="16"
        height="16"
        viewBox="0 0 24 24"
        stroke="currentColor"
        strokeWidth="2"
        fill="none"
        aria-hidden="true"
      >
        <path d="M4 21v-7m0-4V3m8 18v-9m0-4V3m8 18v-5m0-4V3M1 14h6m2-6h6m2 8h6" />
      </svg>
    ),
    git: <GitActionIcon name="branch" size={16} />,
    commands: <CommandIcon name="terminal" size={16} />,
    archived: <GitActionIcon name="archive" size={16} />,
    boss: appearanceIcons.brain(16),
    appearance: appearanceIcons.appearance(16),
    providers: <AccessIcon icon="server" size={16} />,
    terminal: (
      <svg
        width="16"
        height="16"
        viewBox="0 0 24 24"
        stroke="currentColor"
        strokeWidth="2"
        fill="none"
        aria-hidden="true"
      >
        <rect x="3" y="3" width="18" height="18" rx="2" />
        <path d="m7 8 4 4-4 4m6 0h4" />
      </svg>
    ),
    daemon: (
      <svg
        width="16"
        height="16"
        viewBox="0 0 24 24"
        stroke="currentColor"
        strokeWidth="2"
        fill="none"
        aria-hidden="true"
      >
        <rect x="2" y="2" width="20" height="8" rx="2" />
        <rect x="2" y="14" width="20" height="8" rx="2" />
        <path d="M6 6h1M6 18h1" />
      </svg>
    ),
    friends: (
      <svg
        width="16"
        height="16"
        viewBox="0 0 24 24"
        stroke="currentColor"
        strokeWidth="2"
        fill="none"
        aria-hidden="true"
      >
        <path d={friendsExperiment.icon} />
      </svg>
    ),
    integrations: (
      <svg width="16" height="16" viewBox="0 0 24 24" stroke="currentColor" strokeWidth="2" fill="none" aria-hidden="true">
        <circle cx="12" cy="12" r="9" />
        <path d="M3 12h18M12 3c2.5 2.5 3.8 5.5 3.8 9S14.5 18.5 12 21c-2.5-2.5-3.8-5.5-3.8-9S9.5 5.5 12 3Z" />
      </svg>
    ),
    computer: (
      <svg
        width="16"
        height="16"
        viewBox="0 0 24 24"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinejoin="round"
        fill="none"
        aria-hidden="true"
      >
        <path d="m3 3 7 18 2-8 8-2ZM16 2v6m-3-3h6m-4 10 6 6" />
      </svg>
    ),
    jev: <AccessIcon icon="provider-typesafe" size={16} />,
    experiments: (
      <svg
        width="16"
        height="16"
        viewBox="0 0 24 24"
        stroke="currentColor"
        strokeWidth="2"
        fill="none"
        aria-hidden="true"
      >
        <path d="M4 3h16M6 3v16a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2V3M6 14h12" />
      </svg>
    ),
  }
  function reveal(id: string) {
    target.current = id
    headings.current[id]?.scrollIntoView({ block: 'start' })
  }
  function navigate(item: SettingsPage) {
    if (!searching) return visit(item)
    const id = ids[matches.findIndex(row => row.page === item)]
    if (id) reveal(id)
  }
  return (
    <AlertDialog.Root
      open
      onOpenChange={(open) => {
        if (!open) close()
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Popup
          className={styles.page}
          onKeyDown={event => {
            if (event.defaultPrevented) return
            const action = keys.current?.match(event, 'history')
            if (action !== 'back' && action !== 'next' && action !== 'prefix') return
            event.preventDefault()
            event.stopPropagation()
            if (action !== 'prefix') move(action === 'back' ? -1 : 1)
          }}
          onMouseDown={event => {
            if (event.button !== 3 && event.button !== 4) return
            event.preventDefault()
            move(event.button === 3 ? -1 : 1)
          }}
        >
          <aside className={styles.sidebar} onKeyDown={event => {
            if (event.defaultPrevented || event.isComposing || event.metaKey || event.ctrlKey ||
                event.altKey || event.shiftKey || (event.key !== 'ArrowDown' && event.key !== 'ArrowUp')) return
            const direction = event.key === 'ArrowDown' ? 1 : -1
            if (!navigation.length) return
            event.preventDefault()
            event.stopPropagation()
            if (searching) {
              const next = cycleSettings(ids, target.current, direction)
              if (next) reveal(next)
            } else {
              const next = cycleSettings(navigation, active, direction)
              if (next) visit(next)
            }
          }}>
            <div className={styles.history}>
              <HistoryButtons
                back={!query.trim() && history.back.length > 0}
                forward={!query.trim() && history.forward.length > 0}
                move={move}
              />
            </div>
            <AlertDialog.Close className={styles.back}>
              <svg
                width="15"
                height="15"
                viewBox="0 0 24 24"
                stroke="currentColor"
                strokeWidth="2"
                fill="none"
                aria-hidden="true"
              >
                <path d="M20 12H4m7-7-7 7 7 7" />
              </svg>
              {desktopText(locale, 'settings.back')}
            </AlertDialog.Close>
            <Input
              aria-label={desktopText(locale, 'settings.search')}
              className={styles.search}
              placeholder={desktopText(locale, 'settings.search')}
              value={query}
              onValueChange={value => {
                if (!searching && value.trim()) beforeSearch.current = content.current?.scrollTop ?? 0
                setQuery(value)
              }}
            />
            {sidebar.map(item => (
              <button key={item} type="button" className={styles.nav}
                aria-current={active === item ? 'page' : undefined}
                onClick={() => navigate(item)}>
                {icons[item]}
                {labels[item]}
              </button>
            ))}
          </aside>
          <div ref={content} className={styles.content}>
            <div className={styles.inner}>
              <AlertDialog.Title className={searching ? styles.searchTitle : styles.title}>
                {active ? labels[active] : desktopText(locale, 'settings.search')}
              </AlertDialog.Title>
              {ordered.map(({ page: item, key: id, body }) => (
                  <Fragment key={id}>
                    {searching && pages[item] && (
                      <button type="button" className={styles.resultHeading}
                        ref={element => { headings.current[id] = element }}
                        onClick={() => visit(item)}>
                        {labels[item]}
                      </button>
                    )}
                    <SettingNavigation.Provider value={{ page: item, searching, visit, jump }}>
                      {body}
                    </SettingNavigation.Provider>
                  </Fragment>
              ))}
              {!navigation.length && <div role="status">{desktopText(locale, 'settings.search_empty')}</div>}
            </div>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}

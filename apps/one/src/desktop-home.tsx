import { remoteDraftOwner } from './remote-draft-owner'
import { canDoubleCheck, doubleCheckKeys, doubleCheckPrompt } from './double-check'
import { closeSideChat, createSideChat, editSideDraft, ownsSideChat, sideChatTab, syncSideChats, type SideChatTab } from './side-chat'
import { employeeDocument, employeeFileLink, employeeFileOwner, openEmployeeDocument, retainEmployeeDocuments } from './employee-files'
import { PanelChat } from './panel-chat'
import { employeePanelTarget, openEmployeeTab, retainEmployeeTabs, type EmployeeTab } from './employee-panel'
import { isTerminalPicker, terminalPicker } from './terminal-picker'
import { terminalCloseTarget } from './terminal-dock-shortcuts'
import { useTerminalHeaderKeys } from './use-terminal-header-keys'
import { terminalEscapeGroup } from '../terminal/escape'
import { watchGitShortcutScope } from './git-shortcuts'
import { readSettingsPage, writeSettingsPage, removeSettingsPage, type SettingsHistory } from './settings-history'
import { usePointerNavigation } from './use-pointer-navigation.macos'
import { HistoryButtons } from './history-buttons'
import { useEmployeePreviews } from './employee-preview'
import { employeeControl, type EmployeeRoute } from './employee-route'
import { observeRemoteChats, openRemoteChat, ownsChatHost, remoteChatIds, remoteManagedInspection, type RemoteChatHost } from './remote-managed-chats'
import { bossLinkTarget, cachedManagedProject, managedChats, managedProject, mergeChat, openManagedChat, type ChatReset, type ChatRole } from './managed-chats'
import { ChatIntro } from './chat-intro'
import { chatIntroFor, readChatIntros, saveChatIntro, type ChatIntros } from './chat-intro-state'
import { bossAnnotationHistory } from './boss-annotation-history'
import { restoreVoiceBriefing, voicePreferenceKey, voiceBriefingSettings } from './voice-briefing-settings'
import { useBossSpeech } from './use-boss-speech.macos'
import { bossSpeechEvents } from './boss-speech'
import { bossNotices } from './boss-notices'
import { BossLifecycle } from './boss-lifecycle'
import { ManagedHeader } from './managed-header'
import { cancelQueuedEmployee, dismissEmployee, dismissalKey, readDismissals, type RosterArchive } from './roster-archive'
import { finishedGroups, sidebarRoster, type EmployeeGroup, type MemberRow } from './employee-sidebar'
import { ManagedChatRows } from './managed-chat-rows'
import { recordPrompt } from './next-action'
import { suggestions } from './suggestion-settings'
import { titleReviews } from './title-quality'
import { codingTerminals } from './coding-terminal'
import { moveDisabledDefault, moveDisabledDrafts } from './coding-providers'
import { routingDefaults, type RoutingMode } from './routing-defaults'
import { routeDraft } from './auto-route'
import { readPickerFavorites } from './model-picker'
import { importEnvironment, resolveDraftEnvironment } from './execution-environment'
import { accessPreferences, importAccessDefaults } from './access-mode'
import { BranchCommandHost } from './branch-keyboard-picker'
import { BackgroundPanel } from './background-work-view'
import { LandedActions } from './landed-push'
import { acceptGitOffer, type GitOffer } from './git-suggestions'
import { GitSuggestionAction, LandingFollowUpAction } from './land-suggestion-chip'
import { acceptArchive, landingFollowUp, matchesFollowUp, type LandingFollowUp } from './landing-follow-up'
import { landCandidate } from './land-suggestion'
import type { TurnNavigation } from './transcript-turn-navigation'
import { standaloneScope, standaloneTerminalHosts } from './standalone-terminal-hosts'
import { trackStandaloneTerminals } from './remote-terminals'
import { fileEditors } from './git-file-editors'
import { terminalFileRoot, terminalFileScope, terminalTaskProject } from './terminal-file-finder'
import { currentDestination, reusableChat } from './draft-project-switch'
import { useRemoteTaskSwitch } from './use-remote-task-switch'
import { currentSwitchTarget } from './remote-task-switch'
import { TaskSwitcher, type TerminalTaskSwitch } from './task-switcher'
import { useDraftProjectSwitcher, usePageProjectSwitcher } from './draft-project-switcher'
import { ProjectMenuContext } from './composer-project'
import type { ProjectSource, ProjectOption } from './project-switch'
import { retargetDraft, transferProjectDraft, withDraftProjectSwitch, type ProjectDraftStore } from './project-draft'
import { removeCatalogProject, withoutRemovedProject, type RemovalTarget } from './project-removal'
import { forgetProjectDrafts } from './saved-drafts'
import { forgetRemoteProjectDrafts, peekRemoteDraftState, saveRemoteDraftState } from './remote-draft-state'
import { TaskLoadingMark } from './task-loading-mark'
import { NewTaskGreeting, OpenProjectGreeting } from './new-task-greeting'
import { DraftSyncNotice } from './draft-sync-notice'
import { branchBusy, changeComposerBranch } from './branch-choice'
import { legacyWorkspaceBases, legacyWorkspaceModes, workspaceBaseMemory } from './workspace-base-memory'
import { WorkspaceCommandHost, type WorkspaceCommand } from './workspace-keyboard-picker'
import { chooseDraftWorkspace, workspaceDefaults, workspacePreference, type WorkspaceChoice, type WorkspacePreferences, type WorkspacePickerTarget } from './workspace-picker'
import { remindAfterLanding } from './landing-commit-reminder'
import type { LandingOwner, OwnerDelivery } from './auto-resolve-landing'
import { automaticResolution, startSyncResolution, type AutomaticConflict, type ResolutionTask } from './auto-resolve-sync'
import { BasePushDialog, ShowPushFailure, type PushRecovery } from './base-push-dialog'
import { BasePushFailure } from './landed-push-action'
import { retryBasePush } from './base-push-recovery'
import {
  encodePanelLayout, legacyPanelSessions, panelLayoutKey, panelTaskEligible, readPanelLayout, restorePanelTabs, type PanelOwner,
} from './panel-layout'
import { maximizedPanelWidth, panelExitShortcut, setMaximizedTab, type MaximizedTabs } from './panel-maximize'
import { SurfaceActions, SurfaceChooser, SurfaceStrip } from './surface-chooser'
import type { PlanLocation } from './plan-links'
import { savePlanPassage } from './plan-annotation-edit'
import { planHasContent } from './plan-document'
import { FileWireframes } from './file-wireframe-view'
import { wireframeDestination, wireframeReveal } from './wireframe-requests'
import { useWireframeRequests } from './use-wireframe-requests'
import { canStageWireframeFeedback, stageWireframeFeedback } from './wireframe-feedback'
import { LinkedPlanPanel, PlanPanel } from './plan-panel'
import { promptText, submittedPrompt, suggestedPrompts } from './suggested-prompts'
import { approvalSent } from './plan-approval'
import { openPlanBoss } from './plan-handoff'
import { PlanApprovalContext, usePlanApproval } from './plan-approval-ui'
import { BossResourcesPanel } from './boss-resources-panel'
import { bossFiles, bossTranscriptLink, openBossFile, restoreBossFiles, type BossWorkspace } from './boss-files'
import { bossPanelOwner } from './boss-panel-state'
import { BossGoalsPanel } from './boss-goals-panel'
import { BossCommitsPanel, SubmittedDiffPanel } from './boss-commits-panel'
import { BrowserPage } from './browser-panel.macos'
import {
  panelFile, gitPanelTab, panelTabKey, pinnedBossTab, ensureBossTabs, openSubmittedDiff, backgroundTab, expandBackgroundTab, openPlanFile, openPanelTab, closePanelTab, removePanelTab, syncPlanTab, openPastedTab, dropStalePastes, openPanelDocument, labelPanelTab, rememberPanelFile, rememberPanelSource, syncTerminalTabs,
  type PanelTabs, type PanelTab, type TerminalTab, type SavedReviewSource,
} from './panel-tabs'
import { NSApplication, NSWorkspace } from 'one/macos/AppKit'
import { createProjectBookmarks, type ProjectBookmark } from './remote-project-bookmarks'
import { restoreDesktopWindow } from './app-close'
import { queueServer, type ServerNotice } from './terminal-localhost'
import type { TaskReviewRequest } from './workspace-review-data'
import { rememberTranscriptPosition, readTranscriptPositions, writeTranscriptPositions } from './transcript-position-storage'
import { ArchivedEmployeeBadge } from './archived-employee-badge'
import { localInspectionFor, matchesInspection, type LocalInspection, projectsLocation, restoreProjectsTarget, createDesktopNavigationHistory, startupPage, readDesktopTaskHistory, writeDesktopTaskHistory, type DesktopLocation } from './desktop-navigation-history'
import { DesktopSidePanelLayout, DesktopSidePanel, TerminalPanelResize } from './desktop-side-panel'
import { readGitTop, writeGitTop } from './git-panel-height'
import { fileEditorLayout, filesWidthLimit, readDesktopPanelWidth, writeDesktopPanelWidth } from './desktop-files-layout'
import { TreeResize } from './tree-resize'
import {
  readDesktopSidebarLayout, writeDesktopSidebarLayout, sidebarWidthLimit, sidebarScrollPosition,
  SIDEBAR_MIN_WIDTH, SIDEBAR_DEFAULT_WIDTH, type DesktopSidebarLayout,
} from './desktop-sidebar-layout'
import {
  readDesktopTaskSelection, desktopTaskCanRestore, restorableDesktopTask, writeDesktopTaskSelection,
  readDesktopTaskProject, writeDesktopTaskProject,
  readRemoteDesktopSelection, writeRemoteDesktopSelection, type RemoteDesktopSelection,
} from './desktop-task-selection'
import { notificationId, notificationProfile } from './notification-profile'
import { taskNotificationTarget, taskNotificationVisits, type TaskNotificationVisit } from './task-notification-target'
import { transcriptFilePath } from './file-finder-links'
import { transcriptFileLink, type TranscriptFileLink } from './transcript-file-link'
import { revealWorkspacePath } from './workspace-tree-actions.macos'
import { composerDraftTarget } from './composer-drafts'
import { useAppEvent, useWindow } from 'one/desktop'
import {
  appendDeepLinkPrompt,
  bindWaitingPrompts,
  desktopDeepLink,
  enqueueDesktopLink,
  finishDesktopLink,
  type DesktopLink,
  type LocalTaskUpdate,
  linkedDraftReadiness,
  desktopLinks,
  waitForLinkedTask,
} from './desktop-deep-link'
import type { ComposerDraft, CustomCommand, Message, Project } from '@waku/client'
import { routeSaveShortcut } from './palette-save'
import { paletteLineJump } from './palette-file'
import { syncProjects, type PickerConflict, type SyncResolution } from './palette-sync'
import { PickerConflictDialog } from './palette-sync-conflict'
import { readTerminalPreferences, terminalPreferences } from './terminal-settings'
import { restoreTheme, useDesktopTheme } from './appearance-settings'
import { fontStack } from './font-stack'
import { guidedReading, restoreGuidedReading } from './guided-reading'
import { fontFamilies, restoreFamilies } from './font-families'
import { isFontAction } from './desktop-font'
import { applyFontAction, desktopFonts, restoreDesktopFonts } from './desktop-font-store'
import { friendPreferenceKey, friendsEnabled } from './friend-settings'
import { TransferIndicator } from './transfer-indicator'
import { startFriendResolution, type ResolveSyncAlert } from './friend-sync-alerts'
import { WatchActions, FriendWatchView } from './friend-watch-view'
import { removeWatch, selectWatch, type WatchList, type WatchTarget } from './friend-watch'
import { FriendMessageProvider } from './friend-message-provider'
import { CommitOverviewProvider, TaskOrCommit } from './git-commit-overview'
import { composerGoal } from './goal-command'
import { continuePrompt } from './continue-turn'
import { createRushAttention, type RushTarget } from './rush-attention'
import { RushModal } from './rush-modal'
import { partitionRush, promoteRush } from './rush'
import { saveModelSettings } from './model-settings'
import { grantAgentRename, renameDraft } from './rename-submission'
import { terminalHistory } from './terminal-history.macos'
import { readMacDraftHosts } from './remote-hosts.macos'
import { DraftsNavigation, DraftsPage, type DraftSource } from './saved-draft-control'
import { savedDraftKey } from './saved-drafts'
import { importLegacySavedDrafts } from './legacy-saved-drafts'
import { seedWindowPlacement } from './window-placement.macos'
import { readMacDesktopState, readMacLegacyTerminals } from './legacy-terminal-state.macos'
import { relaunchTerminal, replacePaneId } from './terminal-relaunch'
import { cleanupDraftCheckout } from './draft-worktree-cleanup'
import { insideWorkspace } from './archive-cleanup'
import { forgetClosedLayoutPanes, readTerminalLayout, savedTerminalLayoutUses, writeTerminalLayout, type DesktopTerminal } from './terminal-layout'
import { TerminalPaneMenu } from './terminal-pane-menu'
import { joinPaneGroups, paneFrames, paneGroup, paneIds, paneLimit, removePane, splitDirectory, splitPane, taskPaneLimit, type PaneTree } from './terminal-panes'
import { TerminalCardHeader } from './terminal-card-header'
import { terminalHistoryAllowed } from './terminal-history-store'
import { invalidateTaskWorkspace } from './workspace-invalidation'
import { createTerminalGitDraft, remoteTerminalGitDaemon, bindTerminalGit, watchTerminalGitRoot, type TerminalGitDraft, type TerminalGitRoot } from './terminal-git'
import { terminalCardHeight } from './terminal-card'
import {
  WakuClient,
  atomPayloadContent,
  sameSessionRuntimeOptions,
  browserComposerPreferenceStorage,
  importDesktopComposerPreferences,
  readComposerPreferences,
  type AgentSession,
  type PendingPermission,
  type PendingUserInput,
  type QueuedMessage,
  type ResponsePayload,
} from '@waku/client'
import { FileManager, NSLocale, NSURL, ProcessInfo } from 'one/macos/Foundation'
import { watchTaskRead } from './task-read.macos'
import { One, useCommand } from 'one'
import { useDesktopMenus } from './use-desktop-menus.macos'
import { fileShortcuts } from './file-shortcuts'
import { FpsCounter, FrameRateProvider } from './fps-counter'
import { useDesktopMenuCommand } from './desktop-menu-command'
import { ContextMenu } from 'one/ui'
import { AppCloseDialog } from './app-close-dialog.macos'
import { TerminalCloseDialog } from './terminal-close-dialog'
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react'
import { ComputerOverlay } from './computer-overlay'
import { proxy, subscribe, useSnapshot } from 'onyxia/valtio'
import { applyTerminalShellEvent, initialTerminalShell, successfulTerminalCompletion, terminalCancelFocus, terminalCloseReason } from './terminal-shell-state'
import { TerminalSidebarRow } from './terminal-sidebar-row'
import { captureTerminalPreview, restoreTerminalPreview, sameDragGroup, confirmedTerminalRow, moveTerminalGroupAfter, taskTerminalPanel, terminalSelection, terminalRows, withoutTerminal } from './terminal-sidebar'
import { createDesktopDaemonState } from './desktop-daemon-state'
import { createDaemonConnection } from './daemon-connection'
import { createIncognitoContinuity } from './incognito-continuity'
import { createLostRuntimeRecovery } from './lost-runtime-recovery'
import { createRecoveryDispatchJournal } from './recovery-dispatch-journal'
import { registerRecoveryStop } from './recovery-stop'
import { stopOwnedTask } from './stop-recovering-task'
import { daemonTreeScope, desktopPreferencesIdentity, externalDaemonConfig } from './daemon-config'
import { workspaceTreeState } from './workspace-tree-state'
import { useRemoteTreeScope } from './workspace-tree-persistence'
import { useForkRecovery } from './use-fork-recovery'
import { restoreDormantWorkspace } from './restore-dormant-workspace'
import {
  sidebarDateGroup,
  sidebarOlderTasks,
  sidebarNextUpdateDelay,
  sidebarOrderRelated,
  sidebarDateLabels,
  sidebarTaskTimestamp,
  sidebarTaskDormant,
  sidebarTaskVisible,
} from './sidebar-tasks'
import { readSidebarFolds, writeSidebarFolds } from './sidebar-folds'
import { createProjectDrag, ManualProjectToggle } from './sidebar-project-drag'
import { SidebarHistoryMenu } from './sidebar-history-menu'
import {
  defaultHistory, readSidebarHistory, writeSidebarHistory, changeSidebarHistory, moveSidebarGroup,
  sidebarDisclosureKey, type SidebarHistory,
} from './sidebar-history'
import { sidebarProjectGroups } from './sidebar-project-order'
import { readMacAppStatePreferences } from './app-state-preferences.macos'
import { restoreMarkdownPreview } from './markdown-preview-preference'
import type { InputDraft } from './input-draft'
import { useImageViewerOpen } from './image-viewer'
import { bindAttention } from './live-runtime-store'
import { createDaemonServiceRegistry } from './daemon-services'
import { bindRemoteDrafts, flushRemoteDrafts } from './remote-service-bindings'
import type { LiveTranscript } from './live-transcript'
import { Composer, type ComposerPromptHandle } from './composer'
import { TranscriptTop, PermissionCard, UserInputCard } from './attention-card'
import {
  loadComposerTarget,
  needsFollowUpQueue,
  PreparedTaskChangedError,
  PromptDeliveryUncertainError,
  sendLocalComposerPrompt,
  sendPrompt,
} from './send-prompt'
import { useRewindReplacement } from './use-rewind-replacement'
import { restoreRewindDraft, rewindDraftNotice } from './restore-rewind-draft'
import { CheckpointAlert, useTranscriptCheckpoint } from './checkpoint-alert'
import { TaskFollowUps } from './task-follow-ups'
import { startReleaseSession } from './review-release-task'
import { activateLocalDraft, newTask, prepareNewTask } from './new-task'
import { commandPresentation, resolveAnnotatedCommand } from './command-submission'
import { projectDisplayNames, type ProjectCatalog } from './project-display-names'
import { TaskPullRequest } from './task-pull-request'
import { TaskPullRequestPanel } from './task-pull-request-panel'
import { taskPullRequestTab } from './task-pull-request-tab'
import { TaskEnvironment, copyIdentifier } from './task-environment'
import { taskIdentifiers } from './task-identifiers'
import { GitCommitDialog } from './git-commit-dialog'
import type { PaletteGit } from './palette-git'
import { TaskChangeButton } from './task-change-button'
import { ProjectOpenIn } from './project-open-in'
import { projectOpenPath } from './workspace-open-preference'
import { createProjectlessProject, isProjectlessPath } from './projectless'
import { MissingProjectFolder } from './missing-project-folder'
import { useProjectLocations } from './project-locations.macos'
import { ProjectPicker } from './project-picker'
import { CommandPalette } from './command-palette'
import { FileFinder } from './file-finder'
import { remoteFileScope, remoteFinderCurrent, remoteFinderEditorOwner, type RemoteDraftFinder, type RemoteFileRequest } from './remote-file-finder'
import { remoteDraftStore } from './remote-composer'
import { FinderProjectSwitcher, type FinderProject } from './finder-project-switcher'
import type { DaemonOwner } from './daemon-routing'
import type { FindMatch } from './live-transcript-find'
import type { OutputFind } from './transcript-output-find'
import { TranscriptFind } from './transcript-find'
import { transcriptFindShortcuts } from './transcript-find-shortcuts'
import { TranscriptAnnotationOffer, annotationFocusRequested } from './annotation-offer'
import {
  selectedTranscriptQuery,
  type AnnotationPassage,
  type TranscriptSelection,
} from './transcript-annotation'
import { GitPanel } from './git-panel'
import { createReviewTreeVisit } from './review-navigation'
import { pruneTaskReviews, registerCommitReviews, taskCommitReviews, type TaskReviews } from './git-reviewed-patch'
import { GitFilePreview } from './git-file-preview'
import gitPanelStyles from './git-panel.style'
import { PastedTextPanel, type OpenPastedTextPanel } from './pasted-text-attachment'
import { IncognitoDisclosure, acknowledgeIncognitoDisclosure, incognitoDisclosureAcknowledged } from './incognito-disclosure'
import type { GitFileTarget } from './git-file-content'
import { NewTaskOptions } from './new-task-options'
import { addProject, discoverTaskDirectories, pickProjectFolder, type ProjectPickerMode } from './projects'
import { recentTasks, projectVisitOrder } from './task-switch'
import { orderScriptProjects, readScriptHistory, rememberScript } from './project-script-history'
import { codeRunDirectory, codeTurnTasks } from './code-block-directory'
import { ProjectScriptPicker } from './project-script-picker'
import { ProviderResumePicker, type ProviderResumeSource } from './provider-resume-picker'
import { projectScriptCommand, listScriptWorktrees, scriptLocations, scriptDirectoryAvailable, type ProjectScript, type ScriptLocation } from './project-scripts'
import { canMoveTaskToWorktree, moveTaskToWorktree } from './move-task-worktree'
import { hasUnseenReply } from './unseen-replies'
import { applyTaskPin } from './task-pin'
import { TaskRow, taskTitle } from './task-row'
import { pickMacAttachments, pickMacProjectFolder } from './attachment-picker.macos'
import { createManagedDaemon } from './managed-daemon'
import { createMacDaemonHost } from './managed-daemon-host.macos'
import { readMacDaemonSettings } from './managed-daemon-settings.macos'
import { currentCombo, recentModels } from './favorite-cycle'
import { sidebarProviderModels } from './sidebar-model-detail'
import { DesktopFavorites, type ModelFavorite, rememberedWindows, type FavoriteSlot } from './model-favorites'
import { restoreDisplayPreferences, saveDisplayPreference, type DisplayPreferences, type Language } from './display-preferences'
import { watchPromptWarnings } from './prompt-warning'
import { PromptPosition } from './use-prompt-landing'
import { Briefings } from './briefing-controls'
import { useAutomaticBriefings } from './use-automatic-briefings.macos'
import { manualBriefing } from './manual-briefing'
import { phonon } from './phonon-native.macos'
import { playSpeechClip } from './speech-player.macos'
import { ResponseSpeed } from './message-footer'
import { DesktopLanguage, desktopText, type DesktopLocale } from './desktop-language'
import { restoreActionJournal } from './action-journal-storage.macos'
import { createComposerDictation } from './composer-dictation'
import { dictationMicrophone } from './dictation-microphone.macos'
import { readMacDesktopPreferences } from './composer-preferences.macos'
import { notificationOverrides, saveNotificationEdit, type NotificationEdit } from './notification-settings'
import { createTaskNotifications } from './task-notifications.macos'
import { readWorkspaceOverrides, saveWorkspaceEdit, type WorkspaceEdit } from './workspace-settings'
import { readGitOverrides, saveGitOverride, type GitPreference } from './git-experiments'
import { setGithubReferences } from './composer-work-items'
import { GithubInboxProvider } from './github-inbox'
import { createMacGithubInboxDelivery } from './github-inbox-alerts.macos'
import type { IssueTarget, CreatedIssue } from './github-new-issue'
import { createProjectsViews } from './projects-views'
import { AutomationsPage, AutomationsSidebar, createAutomationsView } from './automations-page'
import { automationsPreferenceKey, automationPreference } from './automations'
import { GithubProjects, ProjectsSidebar } from './github-projects'
import { githubProjects, workflowProject, remoteGithubDestination, type GithubDestination } from './github-project-owner'
import { projectsTarget } from './github-browser'
import { GithubInboxPage, GithubInboxSidebar } from './github-inbox-page'
import type { InboxDetail } from './github-inbox-detail-data'
import { githubTaskPrompt, seedExistingGithubFixDraft, seedGithubFixDraft, seedGithubTaskDraft } from './github-task-draft'
import { githubFixPrompt } from './github-fix-prompt'
import { fetchGithubFixBranch } from './github-fix-fetch'
import {
  applySidebarPins,
  emptySelection,
  selectSidebarRow,
  selectedSidebarTasks,
  sidebarDormancyTargets,
} from './sidebar-selection'
import type { RemoteWorkspace } from './remote-workspace-mount'
import { mountMacRemoteWorkspace } from './remote-workspace.macos'
import { createMacManagedListener } from './managed-listener.macos'
import { readRecentPrompts, recordRecentPrompt } from './recent-prompts'
import { PromptTemplateDialog } from './prompt-template-dialog'
import { revealPromptTemplates } from './prompt-template-files.macos'
import type { SettingsVisit } from './palette-settings'
import { useDesktopExperiments } from './desktop-experiments'
import { listenerMode } from './daemon-settings'
import { DaemonSettingsPage } from './daemon-settings-page'
import type { WorkspaceCatalogs } from './remote-host-settings'
import { SshPrompt } from './ssh-prompt'
import { ArchiveDialog } from './archive-dialog'
import { ReclaimSpaceDialog, type ReclaimSource } from './reclaim-space-dialog'
import { reclaimCandidate } from './reclaim-space'
import { restoredTask, type RestoredTask, type ArchivedRow } from './archived-settings'
import { resolvePaletteArchive, type PaletteArchive } from './palette-unarchive'
import { archiveUndoDestination } from './archive-batch'
import { archivableTask, removeArchivedTask, undoTaskArchive } from './task-archive'
import { useArchiveCleanup } from './use-archive-cleanup'
import { useTaskArchive } from './use-task-archive'
import { TaskToast } from './task-toast'
import { TaskWorkspaceRecovery } from './task-workspace-recovery-dialog'
import { createAttentionNavigation } from './attention-navigation'
import { ModelCommandHost } from './model-picker-control'
import { modelCommandForPrompt, type ModelCommand } from './model-picker'
import { ModelOptions, ModelShortcutOwner } from './model-options'
import { sidebarProjectWindow, revealNextProjectPage, type ProjectReveals } from './sidebar-project-window'
import { promoteRemoteRush, remoteRushIds, remoteRushKey, type RemoteRushTarget } from './remote-rush'
import { remoteProjectGroups, remoteProjectWindows, visibleRemoteProjects } from './remote-sidebar-groups'
import { remotePaletteTasks, remoteTaskVisit } from './remote-palette'
import { remoteAttention } from './remote-attention'
import { remoteDateGroups } from './remote-date-groups'
import { RemoteDateRow, RemoteProjectSidebar, useRemoteRows } from './remote-sidebar'
import type { CompactTarget } from './compact-context'
import { dispatchComposerLand } from './landing-submission'
import { ambientGitCheckout, captureTaskCheckout, paletteGit, paletteGitTargets, paletteTaskCheckout, sameGitTaskPrivacy } from './palette-git'
import { RemoteGitPanel } from './remote-git-panel'
import { sidebarTaskDetail } from './sidebar-task-detail'
import { SidebarProjectBranch } from './sidebar-project-branch'
import { createRecentTranscripts, defaultRecentLimit } from './recent-transcripts'
import { SidebarShortcutTags } from './sidebar-shortcut-tags'
import { SidebarOptionProvider, SidebarOptionGroup, SidebarGroupHeading } from './sidebar-option'
import type { RushForkVisit } from './rush-fork'
import { prepareRushAction } from './rush-transcript-action'
import { rushCheckout } from './rush-checkout'
import { fenceRemoteRewind, unfenceRemoteRewind } from './remote-rewind-fence'
import { remoteGitTarget } from './remote-git'
import { useRemoteGitOwner } from './remote-git-owner'
import { panelChoices, type PanelChoice, recoveryPanel, requestedTaskPanel, rightPanelOpen, taskPanelElement, panelShortcutAvailable, workspaceCloseTarget, type GitRecoveryPanel, type TaskPanel } from './task-panel'
import { saveResolutionDraft } from './git-sync'
import { LandingTasks, CommitReminder, AutoResolveLanding, AutoResolveSync, GitPanelEnabled, GitPanelToggleEnabled, GitPanelHeader, GitPanelToggle, PrepareSyncDraft, TaskPanelToggles } from './git-panel-toggle'
import { RemoteTranscript, useRemoteSelection } from './remote-transcript'
import { TranscriptView } from './transcript-view'
import { captureTerminalFocus, type TerminalActions } from './terminal-checkout'
import type { TerminalCommandReviews } from './terminal-command'
import { composerRouting, composerTypingText, outsideComposerEnter } from './composer-type-focus'
import { composerMatcher } from './composer-shortcuts'
import { availableBindings, terminalShortcutMatcher, terminalSwitchActions, isTerminalAccess, isTerminalSwitch, isTerminalNavigation, isWorkspaceShortcut, type WorkspaceShortcut } from './terminal-shortcuts'
import { AvailableShortcuts, useWorkspaceShortcutHint, desktopComposerShortcuts, desktopGitBindings, desktopShortcutProfile, desktopTerminalShortcuts } from './desktop-shortcuts.macos'
import { taskDirectoryText, taskShortcutTarget } from './task-shortcut-target'
import { isTaskAction, type NavigationAction, type TaskAction } from './task-navigation-shortcuts'
import { commandLabel, commandResult, launchSavedCommand } from './custom-commands'
import { persistRemoteTerminalMove, savedRemoteTerminalMoves, type RemoteTerminalLocation, type RemoteTerminalMove } from './remote-terminal-move'
import { remoteDock, type RemoteTerminalCommand } from './remote-terminals'
import { TerminalToggle } from './terminal-toggle'
import { TerminalView } from './terminal-view.macos'
import { detachPinnedTerminals, movedTerminal, movePaneGroups, moveTerminalTabs, moveTaskTerminalSelection, reconcileTerminalOwnership } from './terminal-ownership'
import { createTerminalCloseQueue } from './terminal-close-queue'
import { terminalHome } from './terminal-home'
import { findRecordedFork, forkResponse, foundForkNotice } from './response-fork'
import { inspectMessageRewind, rewindTaskCwd, type RewindTarget } from './rewind-preflight'
import {
  createRewindWorkflow,
  rewindMessageVersion,
  type PendingRewind,
} from './rewind-workflow'
import type { SavedTranscript } from './transcript-data'
import { transcriptTaskLink } from './transcript-task-link'
import { transcriptLanding } from './transcript-landing'
import { resumeAtLiveTail, transcriptPositionEntryId, type TranscriptPosition } from './transcript-position'
import styles from './desktop-home.style'
import '../styled-system/styles.css'
import '../app/global.css'
import '../app/theme-palettes.css'

type TaskState = Extract<ResponsePayload, { type: 'taskState' }>

const daemonConfig = externalDaemonConfig(ProcessInfo.processInfo.environment)
const daemonIdentity = daemonConfig.kind === 'external' ? daemonConfig.address : 'local'
const desktopPreferencesOwner = desktopPreferencesIdentity(
  daemonConfig,
  ProcessInfo.processInfo.environment.GODDARD_DEV_DATA_DIR,
)
const bannerProfile = notificationProfile(daemonConfig, desktopPreferencesOwner).catch(() => null)
const remoteFinderScopes = new WeakMap<object, string>()
function remoteFinderScope(identity: object, hostId: string): string {
  let scope = remoteFinderScopes.get(identity)
  if (!scope) {
    scope = JSON.stringify(['remote', hostId, crypto.randomUUID()])
    remoteFinderScopes.set(identity, scope)
  }
  return scope
}
const terminalCloseScope =
  daemonConfig.kind === 'external'
    ? JSON.stringify(['external', daemonConfig.address])
    : JSON.stringify([
        'local',
        ProcessInfo.processInfo.environment.GODDARD_DEV_DATA_DIR?.trim() || 'default',
      ])

async function readTaskState(client: WakuClient): Promise<TaskState> {
  const response = await client.request({ type: 'loadTaskState' })
  if (response.type !== 'taskState') {
    throw new Error('The daemon returned an unexpected workspace response.')
  }
  return response
}

export default function Home() {
  return (
    <CommitOverviewProvider>
      <DesktopWorkspace />
    </CommitOverviewProvider>
  )
}

function DesktopWorkspace() {
  const desktopWindow = useWindow()
  const visitWindow = useRef<typeof desktopWindow | null>(desktopWindow)
  useLayoutEffect(() => {
    visitWindow.current = desktopWindow
    return () => { visitWindow.current = null }
  }, [desktopWindow])
  const revealVisit = useCallback(() => {
    // A failure to restore the window must not drop navigation or a draft.
    void restoreDesktopWindow(() => NSApplication.shared, () => visitWindow.current).catch(() => {})
  }, [])
  const localHomePath = useRef<string | null>(null)
  useEffect(() => {
    localHomePath.current = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path ?? null
  }, [])
  const remoteTerminalFocused = useRef('')
  const remoteTerminal = useRef<((action: RemoteTerminalCommand) => void) | null>(null)
  const turnHandle = useRef<TurnNavigation['handle']['current']>(null)
  const remoteFocus = useRef<(() => void) | null>(null)
  const [githubPage, setGithubPage] = useState<'inbox' | 'projects' | 'automations' | 'drafts' | null>(null)
  const githubPageOpen = githubPage !== null
  const [browserProjectId, setBrowserProjectId] = useState<string>()
  const [reclaimSources, setReclaimSources] = useState<ReclaimSource[] | null>(null)
  const transcriptBody = useRef<HTMLDivElement>(null)
  const remoteTranscriptBody = useRef<HTMLDivElement>(null)
  const [annotationError, setAnnotationError] = useState<{ taskId: string; message: string } | null>(null)
  const [reviewRequest, setReviewRequest] = useState<TaskReviewRequest | null>(null)
  const consumeReviewRequest = useCallback((id: string) => {
    setReviewRequest((current) => current?.id === id ? null : current)
  }, [])
  function openTaskReview(request: TaskReviewRequest) {
    setFileToOpen(null)
    setRemoteFileRequest(null)
    setReviewRequest(request)
    if ('taskId' in request) setTaskPanel('right')
    else setTaskPanel(requestedTaskPanel)
  }
  const [fileFinderOpen, setFileFinderOpen] = useState<false | 'workspace' | 'terminal' | { boss: string }>(false)
  const [remoteFinderOpen, setRemoteFinderOpen] = useState(false)
  const [remoteFileRequest, setRemoteFileRequest] = useState<RemoteFileRequest | null>(null)
  const [remoteDraftFinder, setRemoteDraftFinder] = useState<RemoteDraftFinder | null>(null)
  const [finderProjectPickerOpen, setFinderProjectPickerOpen] = useState<false | 'files' | 'terminal' | 'task'>(false)
  const [taskPickerIncognito, setTaskPickerIncognito] = useState(false)
  const scriptHistory = useRef<ReturnType<typeof readScriptHistory>>([])
  const codeRunAttempt = useRef(0)
  const [scriptPicker, setScriptPicker] = useState<{
    client: WakuClient; visit: number; restoreFocus: () => void; recent: string[]
    code?: { candidates: string[]; current(): boolean; choose(project: FinderProject): void }
  } | null>(null)
  const [resumePicker, setResumePicker] = useState<{ sources: ProviderResumeSource[]; visit: number } | null>(null)
  const [projectIncognitoDisclosure, setProjectIncognitoDisclosure] = useState<{
    client: WakuClient; visit: number; chooseProject: boolean; projectless?: boolean
  } | null>(null)
  const [taskDirectories, setTaskDirectories] = useState<{ client: WakuClient; paths: string[] } | null>(null)
  const [finderProjectError, setFinderProjectError] = useState<string | null>(null)
  const [finderProjectConnecting, setFinderProjectConnecting] = useState(false)
  const finderProjectRequest = useRef(0)
  const [finderProject, setFinderProject] = useState<{
    id: string
    path: string
    owner: DaemonOwner
    client: WakuClient
    scope: string
    hostIdentity?: object
  } | null>(null)
  const [remoteProjectCatalogs, setRemoteProjectCatalogs] = useState<ProjectCatalog[]>([])
  const [remoteFinderProjects, setRemoteFinderProjects] = useState<FinderProject[]>([])
  const [pickedFile, setProjectFile] = useState<{
    terminal?: {
      anchor: string; pane: string; client: WakuClient; privateTask: boolean; remote?: DesktopTerminal['remote']
    }
    id: string
    projectId: string
    cwd: string
    target: GitFileTarget
  } | null>(null)
  const fileFinderPreviousFocus = useRef<HTMLElement | null>(null)
  const [fileToOpen, setFileToOpen] = useState<{
    id: string
    taskId: string
    cwd: string
    daemon: string
    target: GitFileTarget
    finder?: boolean
    plannedBase?: string | null
    standalone?: boolean
  } | null>(null)
  const recentWrites = useRef(Promise.resolve())
  const [recentUses, setRecentUses] = useState<ModelFavorite[]>([])
  const recentKey = 'one.recentModels.' + desktopPreferencesOwner
  useEffect(() => {
    try {
      const saved = JSON.parse(localStorage.getItem(recentKey) ?? '[]')
      setRecentUses((items) => recentModels(items, saved))
    } catch {
      // Legacy recent uses can still be imported when storage is unavailable.
    }
  }, [recentKey])
  const [modelWindows, setModelWindows] = useState(() => new Map<string, string | null>())
  const [desktopPreferences, setDesktopPreferences] = useState({
    routing: 'show_in_model_picker' as RoutingMode,
    favorites: [] as FavoriteSlot[],
    workspace: workspaceDefaults,
    language: 'system' as Language,
    locale: 'en' as DesktopLocale,
    autoFetchRemotes: false,
    autoCommitReminderOnLand: false,
    autoResolveLandConflicts: false,
    autoResolveInChat: false,
    syncWithMerge: false,
    enterSteers: false,
    pasteSubmitEnabled: false,
    pasteSubmitWords: 'bo',
    taskReadDelaySeconds: 4,
    themeMode: 'system' as 'system' | 'light' | 'dark',
    lightPalette: 'light',
    darkPalette: 'dark',
    uiFontFamily: null as string | null,
    codeFontFamily: null as string | null,
    uiFontSize: 14,
    codeFontSize: 13,
    notifyTurnFinished: true,
    notifyWaitingInput: true,
    completionSoundEnabled: false,
    completionSound: 'gentle',
    completionSoundVolume: 1,
    starredCompletionSound: true,
    starredIdleBeforeUnseen: false,
    preferStarredWhenNothingUnread: true,
    recentTranscriptLimit: defaultRecentLimit,
    voiceInputDeviceUid: '',
    sidebarDayStartHour: 4,
    employeeChatsInBossPanel: true,
    sidebarEmployeeGroups: true,
    sidebarGroupRelatedTasks: false,
    compactOnSend: false,
    keepScrollOnSend: false,
    showResponseTokenSpeed: false,
    threeFingerSwipeNavigation: false,
    sidebarShortcutTags: true,
    sidebarComposerDrafts: false,
    sidebarDraftPreviewColor: 'subtle' as 'subtle' | 'accent' | 'loud',
    sidebarPullRequests: false,
    gitPanel: false,
    worktreeManagement: false,
    projectsPage: false,
    reviewQueue: false,
    voiceBriefing: voiceBriefingSettings(),
    dictationExperiment: false,
    dictationEnabled: true,
    automationsEnabled: false,
    friendsEnabled: false,
    githubInbox: false,
    githubReferences: false,
    githubBrowser: false,
    githubActivity: false,
    dormantAfterDays: 7 as number | null,
  })
  const [defaults] = useState(() => routingDefaults(desktopPreferencesOwner))
  const favoriteKey = 'one.modelFavorites.' + desktopPreferencesOwner
  const favorites = useMemo(
    () => ({
      routing: desktopPreferences.routing,
      openJev: () => setDaemonSettings({ page: 'jev' }),
      defaults,
      slots: desktopPreferences.favorites,
      saveSlots(slots: FavoriteSlot[]) {
        localStorage.setItem(favoriteKey, JSON.stringify(slots))
        setDesktopPreferences(current => ({ ...current, favorites: slots }))
      },
      windows: modelWindows,
      recent: recentUses,
      record(client: WakuClient, task: AgentSession) {
        // Local and remote lookups may finish in the opposite order from first sends.
        const lookup = sidebarProviderModels(client, task.provider).catch(() => [])
        recentWrites.current = recentWrites.current.then(async () => {
          const combo = currentCombo(task, await lookup)
          if (!combo) return
          setRecentUses((items) => recentModels([combo], items))
          try {
            const saved = JSON.parse(localStorage.getItem(recentKey) ?? '[]')
            localStorage.setItem(recentKey, JSON.stringify(recentModels([combo], saved)))
          } catch {
            // Keep the in-memory history when storage is unavailable.
          }
        })
      },
    }),
    [defaults, desktopPreferences.routing, desktopPreferences.favorites, modelWindows, recentUses, recentKey, favoriteKey],
  )
  const githubInboxDelivery = useMemo(
    () => createMacGithubInboxDelivery(bannerProfile),
    [],
  )
  const imageViewerOpen = useImageViewerOpen()
  const sidebarContent = useRef<HTMLDivElement>(null)
  const [projectDrag] = useState(createProjectDrag)
  const [sidebarHistory, setSidebarHistory] = useState(defaultHistory)
  const { grouping: sidebarGrouping, ordering: sidebarOrdering } = sidebarHistory
  const sidebarProjectOrder = sidebarHistory.projectOrdering === 'manual'
    ? sidebarHistory.projectOrder
    : defaultHistory.projectOrder
  const [dismissedEmployees, setDismissedEmployees] = useState(() => new Set<string>())
  const [collapsedGroups, setCollapsedGroups] = useState<Set<string>>(() => new Set(['dormant']))
  const dormantCollapsed = collapsedGroups.has('dormant')
  const [olderExpanded, setOlderExpanded] = useState({ pinned: false, dormant: false })
  const revealedSelection = useRef<string | null>(null)
  const [projectReveals, setProjectReveals] = useState<ProjectReveals>({})
  const [sidebarNow, setSidebarNow] = useState(() => Date.now())
  const attentionNavigation = useMemo(createAttentionNavigation, [])
  const [taskToast, setTaskToast] = useState<{
    restored?: RestoredTask
    message: string; version: number; archive: boolean; issue?: CreatedIssue; remotePage?: string; runId?: string; failedId?: string; preview?: DesktopTerminal['commandPreview']; locate?: TaskState['projects'][number]
  }>({ message: '', version: 0, archive: false })
  const [recoveryWarnings, setRecoveryWarnings] = useState<
    Array<{ message: string; dismiss?: () => void }>
  >([])
  function reportGitWarning(message: string) {
    setRecoveryWarnings((warnings) => [...warnings, { message }])
  }
  function reportUnconfirmedRecovery(task: AgentSession, host?: string, dismiss?: () => void) {
    const name = task.title.trim() || 'Untitled task'
    const location = host ? ` on ${host}` : ''
    setRecoveryWarnings((warnings) => [
      ...warnings,
      {
        message: `Recovery for “${name}”${location} could not be confirmed. Check the task before sending again.`,
        dismiss,
      },
    ])
  }
  const [batch, setBatch] = useState(emptySelection)
  const notificationPreferences = useRef(desktopPreferences)
  notificationPreferences.current = desktopPreferences
  const taskNotifications = useMemo(
    () => createTaskNotifications(() => notificationPreferences.current, bannerProfile),
    [],
  )
  const [retryCount, setRetryCount] = useState(0)
  const [daemon] = useState(() => createDesktopDaemonState(
    daemonConfig.kind === 'invalid' ? daemonConfig.message : null,
  ))
  const { phase, error, connectedClient, taskState, catalogCurrent } = useSnapshot(daemon.state)
  const { setStatus, setConnectedClient, setTaskState, publishCatalog } = daemon
  const [focusedProjectId, setFocusedProjectId] = useState<string | null>(null)
  const focusedProject =
    taskState?.projects.find((project) => project.id === focusedProjectId) ?? null
  const [dictation] = useState(() => createComposerDictation(dictationMicrophone))
  useEffect(() => {
    dictation.setInputDevice(desktopPreferences.voiceInputDeviceUid)
  }, [dictation, desktopPreferences.voiceInputDeviceUid])
  const localDictation = daemonConfig.kind === 'unconfigured' && desktopPreferences.dictationExperiment
  const canDictate = localDictation && desktopPreferences.dictationEnabled
  useLayoutEffect(() => {
    dictation.connect(localDictation ? connectedClient : null, desktopPreferences.locale)
    if (!canDictate) dictation.reset()
  }, [dictation, localDictation, canDictate, connectedClient, desktopPreferences.locale])
  useLayoutEffect(() => () => dictation.reset(), [dictation])
  const terminalClient = useRef<WakuClient | null>(null)
  if (connectedClient) terminalClient.current = connectedClient
  const maintenanceClient = terminalClient.current
  const providerTerminals = useMemo(
    () => codingTerminals(maintenanceClient, daemonConfig.kind !== 'unconfigured'),
    [maintenanceClient],
  )
  const terminalCloseQueue = useMemo(createTerminalCloseQueue, [])
  const terminalCloseIntents = useRef(new Set<string>())
  useEffect(() => {
    let storage: Storage | null = null
    try {
      storage = globalThis.localStorage
    } catch {}
    terminalCloseQueue.restore(storage, terminalCloseScope)
  }, [terminalCloseQueue])
  useEffect(() => {
    terminalCloseQueue.setClient(connectedClient)
  }, [terminalCloseQueue, connectedClient])
  useEffect(() => () => terminalCloseQueue.dispose(), [terminalCloseQueue])
  const [selectedTaskId, setSelectedTask] = useState<string | null>(null)
  // An archived source is a transcript visit. Never lend it the selected
  // runtime, workspace, queue or composer, even during a catalog refresh.
  const [localInspection, setLocalInspection] = useState<LocalInspection>()
  const catalogTask = selectedTaskId ? taskState?.sessions.find(task => task.id === selectedTaskId) : undefined
  const inspectedTask = localInspection && catalogTask && matchesInspection(catalogTask, localInspection)
    ? catalogTask : undefined
  const activeTaskId = localInspection || catalogTask?.archived_at != null ? null : selectedTaskId
  useEffect(() => {
    if (!localInspection || inspectedTask || !taskState) return
    setLocalInspection(undefined)
    setSelectedTask(id => id === localInspection.id ? null : id)
  }, [localInspection, inspectedTask, taskState])
  const [selectedTerminalId, setSelectedTerminalId] = useState<string | null>(null)
  const selectedTerminalRef = useRef(selectedTerminalId)
  selectedTerminalRef.current = selectedTerminalId
  const forkingTasks = useRef(new Set<string>())
  const [forkingTaskIds, setForkingTaskIds] = useState<Set<string>>(() => new Set())
  const checkingForks = useRef(new Set<string>())
  const [checkingForkIds, setCheckingForkIds] = useState<Set<string>>(() => new Set())
  const [forkNotices, setForkNotices] = useState<Record<string, string>>({})
  const [rewindFlow, setRewindFlow] = useState<ReturnType<typeof createRewindWorkflow> | null>(null)
  const rewindFlowRef = useRef<ReturnType<typeof createRewindWorkflow> | null>(null)
  const [rewindEdits, setRewindEdits] = useState<
    Record<
      string,
      {
        target: RewindTarget
        text: string
        originalMessageVersion: string
        busy: boolean
        error: string | null
      }
    >
  >({})
  const [rewindPending, setRewindPending] = useState<PendingRewind | null>(null)
  const replacement = useRewindReplacement(connectedClient, rewindFlow, activeTaskId, rewindPending)
  const rewindPreparing = useRef(new Set<string>())
  const rewindRunning = useRef(new Set<string>())
  useEffect(() => {
    try {
      const flow = createRewindWorkflow(globalThis.localStorage, terminalCloseScope)
      rewindFlowRef.current = flow
      setRewindFlow(flow)
    } catch {
      setRewindFlow(null)
    }
  }, [])
  useEffect(() => {
    if (!rewindFlow || !activeTaskId) {
      setRewindPending(null)
      return
    }
    try {
      setRewindPending(rewindFlow.pending(activeTaskId))
    } catch {
      setRewindPending(null)
      setWorkspaceError('The saved rewind state is invalid; inspect the task before continuing.')
    }
  }, [rewindFlow, activeTaskId])
  const [storedTerminals, setTerminals] = useState<DesktopTerminal[]>([])
  const retainedTerminals = useRef(new Set<string>())
  const terminalLayoutReadOnly = useRef(false)
  const promptPreferences = useSnapshot(suggestedPrompts.state)
  const planPrompt = promptText(desktopPreferences.locale, 'approve-plan', promptPreferences.overrides)
  const importedWorkspaceModes = useRef<ReturnType<typeof legacyWorkspaceModes> | undefined>(undefined)
  const importedWorkspaceBases = useRef<ReadonlyMap<string,string> | undefined>(undefined)
  const legacyPanels = useRef<Record<string, unknown> | undefined>(undefined)
  const [terminalStorage, setTerminalStorage] = useState<Storage | null | undefined>(undefined)
  const [fpsVisible, setFpsVisible] = useState(false)
  const [terminalsExpanded, setTerminalsExpanded] = useState(false)
  const terminalCloseOrigin = useRef<string | null>(null)
  const [terminalClose, setTerminalClose] = useState<{
    ids: string[]
    files: ReturnType<typeof fileEditors.terminalChanges>
  } | null>(null)
  const terminalToClose = terminalClose?.ids ?? null
  const [cardHeight, setCardHeight] = useState(() =>
    terminalCardHeight(typeof window === 'undefined' ? 0 : window.innerHeight),
  )
  useEffect(() => {
    const resize = () => setCardHeight(terminalCardHeight(window.innerHeight))
    window.addEventListener('resize', resize)
    return () => window.removeEventListener('resize', resize)
  }, [])
  const [paneGroups, setPaneGroups] = useState<PaneTree[]>([])
  const previousPublicOwners = useRef(new Set<string>())
  const terminalOwners = useMemo(() => taskState && new Map(
    taskState.sessions.map(task => [task.id, task]),
  ), [taskState])
  const terminals = useMemo(() => terminalOwners
    ? detachPinnedTerminals(storedTerminals, paneGroups, terminalOwners, previousPublicOwners.current)
    : storedTerminals, [storedTerminals, paneGroups, terminalOwners])
  useEffect(() => {
    if (!terminalOwners || terminals === storedTerminals) return
    const previous = previousPublicOwners.current
    setTerminals(current => current === storedTerminals ? terminals :
      detachPinnedTerminals(current, paneGroups, terminalOwners, previous))
  }, [terminalOwners, terminals, storedTerminals, paneGroups])
  useEffect(() => {
    if (taskState) previousPublicOwners.current = new Set(
      taskState.sessions.filter(task => !task.incognito).map(task => task.id),
    )
  }, [taskState])
  const [terminalDrop, setTerminalDrop] = useState<string | null>(null)
  const [terminalDragRevision, setTerminalDragRevision] = useState(0)
  const terminalDrag = useRef<{
    source: string; members: string[]; navigation: number; preview: string | null
    origin: ReturnType<typeof captureTerminalPreview>; panel: boolean; release?: () => void
    previousFocus: HTMLElement | null
  } | null>(null)
  const [paneZoom, setPaneZoom] = useState<string | null>(null)
  const [paneFocus, setPaneFocus] = useState<string | null>(null)
  const [standaloneDock, setStandaloneDock] = useState<string | null>(null)
  const [terminalPanelVisible, setTerminalPanelVisible] = useState(false)
  const [focusedTerminalId, setFocusedTerminalId] = useState<string | null>(null)
  const [terminalEscapeArm, setTerminalEscapeArm] = useState<{
    id: string
    deadline: number
  } | null>(null)
  useEffect(() => {
    if (!terminalEscapeArm) return
    const timer = setTimeout(
      () => {
        setTerminalEscapeArm((current) => (current === terminalEscapeArm ? null : current))
      },
      Math.max(0, terminalEscapeArm.deadline - Date.now()),
    )
    return () => clearTimeout(timer)
  }, [terminalEscapeArm])
  const [terminalFocusRequest, setTerminalFocusRequest] = useState(0)
  const [terminalByTask, setTerminalByTask] = useState<Record<string, string>>({})
  const terminalHomeGeneration = useRef(0)
  const terminalHomePending = useRef<number | null>(null)
  const terminalHomeMounted = useRef(true)
  useEffect(() => {
    terminalHomeGeneration.current++
  }, [connectedClient])
  useEffect(() => {
    terminalHomeMounted.current = true
    return () => {
      terminalHomeMounted.current = false
      terminalHomeGeneration.current++
    }
  }, [])
  function setSelectedTaskId(id: string | null, inspection?: LocalInspection) {
    remotePage.current = null
    setLocalInspection(inspection)
    setGithubPage(null)
    workspaceCatalogs.current?.selection.clear()
    terminalHomeGeneration.current++
    finderProjectRequest.current++
    setFinderProjectConnecting(false)
    setFinderProject(null)
    setProjectFile(null)
    setFileToOpen((file) => file?.standalone && file.taskId !== id ? null : file)
    setFinderProjectPickerOpen(false)
    setSelectedTerminalId(null)
    setSelectedTask(id)
  }
  const [searchLanding, setSearchLanding] = useState<{
    match?: FindMatch
    taskId: string
    messageId: string
    key: string
  } | null>(null)
  const explicitLanding = searchLanding?.taskId === selectedTaskId ? searchLanding : null
  const [parkedLanding, setParkedLanding] = useState<{
    taskId: string; messageId: string; key: string; viewOffset: number
  } | null>(null)
  const activeLanding = explicitLanding ?? (parkedLanding?.taskId === selectedTaskId ? parkedLanding : null)
  const latestLanding = useRef(activeLanding)
  latestLanding.current = activeLanding
  const [openingParked, setOpeningParked] = useState(false)
  const positionEpoch = useRef(0)
  const [reopenLatest, setReopenLatest] = useState(0)
  const [outputFind, setOutputFind] = useState<OutputFind | null>(null)
  const [liveFindLanding, setLiveFindLanding] = useState<{
    taskId: string; key: string; rowKey: string; activityId?: string
  } | null>(null)
  useEffect(() => setLiveFindLanding(null), [selectedTaskId, connectedClient])
  const visits = useMemo(() => taskNotificationVisits(
    (identifier) => One.Notifications.acknowledgeResponse(identifier),
  ), [])
  const [notificationTarget, setNotificationTarget] = useState<TaskNotificationVisit | null>(null)
  const finishVisit = useCallback((visit: TaskNotificationVisit) => {
    visits.finish(visit)
    setNotificationTarget((target) => target === visit ? null : target)
  }, [visits])
  const [draftTasks, setDraftTasks] = useState<Record<string, AgentSession>>({})
  const draftTerminalGuard = useRef({ terminals, terminalStorage })
  draftTerminalGuard.current = { terminals, terminalStorage }
  const terminalHistoryOwners = useRef({ taskState, draftTasks })
  terminalHistoryOwners.current = { taskState, draftTasks }
  const draftTask = selectedTaskId ? (draftTasks[selectedTaskId] ?? null) : null
  function setDraftTask(
    next: AgentSession | null | ((current: AgentSession | null) => AgentSession | null),
  ) {
    setDraftTasks((current) => {
      const previous = selectedTaskId ? (current[selectedTaskId] ?? null) : null
      const value = typeof next === 'function' ? next(previous) : next
      const updated = { ...current }
      if (!value && previous) delete updated[previous.id]
      if (value) updated[value.id] = value
      return updated
    })
  }
  function openStartedTask(id: string) {
    if (draftTask?.id !== id) return
    setDraftTask(null)
    preparedDrafts.current.delete(id)
    setUncertainTaskIds((current) => {
      const next = new Set(current)
      next.delete(id)
      return next
    })
    refreshWorkspace.current?.()
  }
  const projectlessRequest = useRef<WakuClient | null>(null)
  const [projectlessOwner, setProjectlessOwner] = useState<WakuClient | null>(null)
  const projectlessPending = !!connectedClient && projectlessOwner === connectedClient
  const [projectPickerOpen, setProjectPickerOpen] = useState<boolean | 'task' | 'incognito'>(false)
  const workspaceFollowers = useRef(new Map<string, () => boolean>())
  const terminalActions = useRef(new Map<string, TerminalActions>())
  const terminalCommandReviews = useRef<TerminalCommandReviews>(new Map())
  useEffect(() => {
    for (const id of terminalCommandReviews.current.keys()) {
      if (!terminals.some(item => item.id === id && !item.exited))
        terminalCommandReviews.current.delete(id)
    }
  }, [terminals])
  const [paletteTerminalId, setPaletteTerminalId] = useState<string | null>(null)
  const workspaceCatalogs = useRef<WorkspaceCatalogs | null>(null)
  const [remoteStartupFailed, setRemoteStartupFailed] = useState(false)
  const [remoteWorkspace, setRemoteWorkspace] = useState<RemoteWorkspace | null>(null)
  const [, refreshTerminalHosts] = useState(0)
  const [terminalHosts] = useState(() => standaloneTerminalHosts(
    () => {
      try { return globalThis.localStorage } catch { return null }
    },
    () => refreshTerminalHosts((version) => version + 1),
  ))
  useEffect(() => () => terminalHosts.dispose(), [terminalHosts])
  useEffect(() => trackStandaloneTerminals(terminals), [terminals])
  function paneClient(item: DesktopTerminal) {
    return item.remote ? terminalHosts.client(item.remote) : terminalClient.current
  }
  const projectFile = pickedFile?.terminal
    ? pickedFile.terminal.anchor === selectedTerminalId && (pickedFile.terminal.remote ||
        pickedFile.terminal.client === connectedClient) ? pickedFile : null
    : selectedTerminalId ? null : pickedFile
  function paneProjects(item: DesktopTerminal) {
    if (item.remote && !paneClient(item)) return []
    return item.remote
      ? remoteWorkspace?.remotes.state.hosts[item.remote.hostId]?.catalog?.projects ?? []
      : projects
  }
  function paneCloseQueue(item: DesktopTerminal) {
    return item.remote ? terminalHosts.queue(item.remote) : terminalCloseQueue
  }
  const [daemonScope, setDaemonScope] = useState<string | null>(
    daemonConfig.kind === 'unconfigured' ? 'local' : null,
  )
  // A copied task can have the same ID and checkout in several previews. Persist
  // its tree and tabs together. Recovery already pairs daemonScope with terminalCloseScope.
  const selectionScope = daemonConfig.kind === 'unconfigured' ? desktopPreferencesOwner : daemonScope
  const finderTreeScope = useRemoteTreeScope(
    remoteWorkspace?.remotes ?? null,
    finderProject?.owner.kind === 'remote' ? finderProject.owner.hostId : null,
    finderProject?.hostIdentity ?? null,
  )
  useEffect(() => {
    let active = true
    void daemonTreeScope(daemonConfig)
      .then((scope) => {
        if (active) setDaemonScope(scope)
      })
      .catch(() => {})
    return () => {
      active = false
    }
  }, [])
  useEffect(() => {
    if (!remoteWorkspace) return
    const { remotes } = remoteWorkspace
    const publishProjects = () => {
      terminalHosts.refresh(remotes, Object.keys(remotes.state.hosts))
      const found: FinderProject[] = []
      const projectCatalogs: ProjectCatalog[] = []
      for (const [hostId, host] of Object.entries(remotes.state.hosts)) {
        const catalog = host.catalog
        if (!catalog) continue
        projectCatalogs.push({
          hostId,
          projectlessRoot: catalog.projectlessRoot,
          projects: catalog.projects.map(({ id, name, path }) => ({ id, name, path })),
        })
        const recent = new Map<string, number>()
        for (const task of catalog.sessions)
          recent.set(task.project_id, Math.max(recent.get(task.project_id) ?? 0, task.last_reply_at ?? task.created_at))
        for (const project of catalog.projects)
          if (!project.temporary && project.kind !== 'friends' &&
            !isProjectlessPath(project.path, catalog.projectlessRoot))
            found.push({
              id: project.id, name: project.name, path: project.path,
              createdAt: 'created_at' in project ? project.created_at : undefined,
              owner: { kind: 'remote', hostId }, hostIdentity: remotes.identityFor(hostId) ?? undefined,
              recent: recent.get(project.id) ?? 0,
            })
      }
      setRemoteProjectCatalogs(projectCatalogs)
      setRemoteFinderProjects(found)
    }
    const unsubscribeProjects = subscribe(remotes.state, publishProjects, true)
    publishProjects()
    return () => {
      unsubscribeProjects()
      terminalHosts.refresh(null, [])
    }
  }, [remoteWorkspace, terminalHosts])
  const chats = useMemo(() => managedChats(connectedClient), [connectedClient])
  const bossRotation = useRef<(client: WakuClient, from: string, to: string, host?: RemoteChatHost) => void>(() => {})
  useEffect(() => chats.observe((from, to) => {
    if (connectedClient) bossRotation.current(connectedClient, from, to)
  }), [chats, connectedClient])
  const localRoster = useSnapshot(chats.state)
  const chatRows = localRoster.rows
  const managedIds = useMemo(() => new Set(chatRows.map(row => row.sessionId)), [chatRows])
  const [chatHosts, setChatHosts] = useState<RemoteChatHost[]>([])
  useEffect(() => {
    setChatHosts([])
    if (remoteWorkspace) return observeRemoteChats(remoteWorkspace.remotes, setChatHosts,
      (host, from, to) => bossRotation.current(host.client, from, to, host))
  }, [remoteWorkspace])
  const remoteSelected = useRemoteSelection(remoteWorkspace)
  const panelHost = remoteWorkspace?.catalogs.selection.state.hostId
  const panelIdentity = panelHost && remoteWorkspace?.remotes.identityFor(panelHost)
  const pageScope = selectedTerminalId ? `terminal:${selectedTerminalId}`
    : remoteSelected ? `remote:${panelIdentity ? remoteFinderEditorOwner(panelIdentity) : ''}:${remoteSelected}`
    : selectedTaskId ? `task:${selectedTaskId}` : 'workspace'
  const remoteSession = remoteWorkspace?.catalogs.selection.state.sessionId
  const panelCatalog = panelHost ? remoteWorkspace?.catalogs.hosts[panelHost]?.catalog : undefined
  const bossPanels = useMemo(() => {
    if (selectedTerminalId) return null
    if (!remoteSelected)
      return bossPanelOwner(localRoster.panels, selectedTaskId, chatRows, taskState?.sessions ?? [])
    if (!panelHost || !panelIdentity || !remoteSession || !remoteWorkspace ||
        remoteSelected !== JSON.stringify([panelHost, remoteSession])) return null
    const host = chatHosts.find(item => item.hostId === panelHost && item.identity === panelIdentity)
    if (!host || !ownsChatHost(remoteWorkspace.remotes, host)) return null
    const sessions = panelCatalog && 'type' in panelCatalog ? panelCatalog.sessions : []
    return bossPanelOwner(host.chats.state.panels, remoteSession, host.rows, sessions)
  }, [selectedTerminalId, remoteSelected, localRoster.panels, selectedTaskId, chatRows, taskState?.sessions,
    panelHost, panelIdentity, remoteSession, remoteWorkspace, chatHosts, panelCatalog])
  const panelScope = bossPanels?.scope ?? pageScope
  const [panelTabs, setPanelTabs] = useState<PanelTabs>({ tabs: [], selected: {} })
  const [panelModes, setPanelModes] = useState<Record<string, TaskPanel | null | undefined>>({})
  const [sideTerminalScopes, setSideTerminalScopes] = useState<ReadonlySet<string>>(() => new Set())
  const terminalRequest = useRef<string | null>(null)
  const [remoteDockSurface, setRemoteDockSurface] = useState<'side' | 'floating' | null>(null)
  const pageTabs = useMemo(() => panelTabs.tabs.filter(tab => tab.scope === panelScope), [panelTabs.tabs, panelScope])
  const selectedTab = pageTabs.find(tab => tab.id === panelTabs.selected[panelScope])
  const goalsTab = pageTabs.find(tab => tab.kind === 'bossGoals')
  const commitsTab = pageTabs.find(tab => tab.kind === 'bossCommits')
  // Undefined follows the selected tab. Null hides the strip without closing its contents.
  const mode = panelModes[panelScope]
  const activeTab = mode === undefined ? selectedTab : undefined
  const browserVisible = activeTab?.kind === 'browser'
  const planVisible = (activeTab?.kind === 'plan' || activeTab?.kind === 'planFile') && !githubPageOpen && !projectFile && !selectedTerminalId
  const pastedTextTabs = pageTabs.filter(tab => tab.kind === 'paste').filter(tab => tab.current())
  useEffect(() => {
    if (!desktopPreferences.sidebarPullRequests)
      setPanelTabs(state => state.tabs.reduce((next, tab) =>
        tab.kind === 'pullRequest' ? closePanelTab(next, tab) : next, state))
  }, [desktopPreferences.sidebarPullRequests])
  const backgroundVisible = activeTab?.kind === 'background' && !githubPageOpen && !projectFile && !selectedTerminalId
  const pullRequestVisible = desktopPreferences.sidebarPullRequests && activeTab?.kind === 'pullRequest' && !githubPageOpen && !projectFile && !selectedTerminalId
  const pasteVisible = activeTab?.kind === 'paste' && activeTab.current() && !githubPageOpen && !projectFile && !selectedTerminalId
  useEffect(() => {
    if (panelTabs.tabs.some(tab => tab.kind === 'paste' && !tab.current()))
      setPanelTabs(dropStalePastes)
  })
  useEffect(() => {
    if (!desktopPreferences.gitPanel)
      setPanelTabs(state => state.tabs.reduce((next, tab) =>
        tab.kind === 'git' ? closePanelTab(next, tab) : next, state))
  }, [desktopPreferences.gitPanel])
  const gitTab = activeTab?.kind === 'git'
  const taskPanel: TaskPanel | null = mode ?? (gitTab ? 'git' : activeTab?.kind === 'files' ? 'files'
    : activeTab?.kind === 'review' ? 'right' : null)
  function setMode(next: TaskPanel | null | undefined) {
    setPanelModes(current => ({ ...current, [panelScope]: next }))
  }
  function revealEmployee(tab: EmployeeTab | SideChatTab) {
    setProjectFile(null)
    setPanelTabs(current => openEmployeeTab(current, tab))
    setPanelModes(current => ({ ...current, [tab.scope]: undefined }))
  }
  function activateTab(tab: PanelTab) {
    setPanelTabs(current => openPanelTab(current, tab))
    setMode(undefined)
  }
  function setTaskPanel(update: TaskPanel | null | typeof requestedTaskPanel) {
    const next = typeof update === 'function' ? update(taskPanel) : update
    if (next === 'git' && !selectedTerminalId && mode !== 'git') {
      activateTab(gitPanelTab(panelScope))
    } else if (next === 'files' || next === 'right') {
      const kind = next === 'files' ? 'files' : 'review'
      activateTab({ scope: panelScope, id: kind + ':' + panelScope, kind })
    } else setMode(next)
  }
  function openFilesPanel(scope = panelScope, intent?: 'finder' | 'link') {
    // Wait for GitPanel to validate the request against the live checkout before adding a tab.
    if (intent && (scope !== panelScope || requestedTaskPanel(taskPanel) === 'right')) {
      if (intent === 'link' && scope === panelScope && activeTab?.kind === 'files') return
      setPanelModes(current => ({ ...current, [scope]: 'files' }))
      return
    }
    if (scope !== panelScope) {
      setPanelTabs(state => openPanelTab(state, { scope, id: 'files:' + scope, kind: 'files' }))
      setPanelModes(current => ({ ...current, [scope]: undefined }))
      return
    }
    const next = requestedTaskPanel(taskPanel)
    setTaskPanel(next === 'right' ? 'files' : next)
  }
  const rememberSource = useCallback((id: string, source: SavedReviewSource) => {
    setPanelTabs(state => rememberPanelSource(state, id, source))
  }, [])
  const rememberFile = useCallback((id: string, owner: string, target: GitFileTarget | null, dirty = false) => {
    setPanelTabs(state => rememberPanelFile(state, id, owner, target, dirty))
  }, [])
  const renameBrowserTab = useCallback((id: string, label: string) => {
    setPanelTabs(state => labelPanelTab(state, id, label))
  }, [])
  const panelShortcutFocus = useRef<{ scope: string; previous: HTMLElement | null } | null>(null)
  useLayoutEffect(() => {
    if (!panelShortcutFocus.current) return
    if (panelShortcutFocus.current.scope !== panelScope || (!taskPanel && !planVisible)) {
      panelShortcutFocus.current = null
      return
    }
    // Focus the container before Review's effect hands off to its file tree.
    taskPanelElement()?.focus()
  }, [panelScope, taskPanel, planVisible, gitTab])
  useEffect(() => setReviewRequest(null), [selectedTaskId, remoteSelected])
  useEffect(
    () =>
      mountMacRemoteWorkspace(
        () => connectedClientRef.current,
        (workspace) => {
          workspaceCatalogs.current = workspace?.catalogs ?? null
          setRemoteWorkspace(workspace)
        },
        () => {
          setRemoteStartupFailed(true)
          setWorkspaceError('Could not start the remote host connections.')
        },
        (host, task, dismiss) => reportUnconfirmedRecovery(task, host.name, dismiss),
      ),
    [],
  )
  const listener = useMemo(createMacManagedListener, [])
  const managedListener = daemonConfig.kind === 'unconfigured' ? listener : null
  const exposure = useSyncExternalStore(
    useCallback((notify: () => void) =>
      managedListener ? subscribe(managedListener.state, notify) : () => {}, [managedListener]),
    () => managedListener ? listenerMode(managedListener.state, !!connectedClient) : null,
  )
  const [daemonSettings, setDaemonSettings] = useState<(SettingsVisit & { history?: SettingsHistory; restored?: true }) | null>(null)
  function dismissRestoredSettings() {
    setDaemonSettings(current => current?.restored ? null : current)
  }
  const [settingsReturn, setSettingsReturn] = useState<SettingsHistory | null>(null)
  const [watch, setWatch] = useState<WatchList>()
  const watching = watch && watch.client === connectedClient && desktopPreferences.friendsEnabled
    ? watch : undefined
  const [openingWatch, setOpeningWatch] = useState<{ client: WakuClient; target: WatchTarget }>()
  const [maximizedTabs, setMaximizedTabs] = useState<MaximizedTabs>({})
  const maximizedId = maximizedTabs[panelScope]
  const activePanelKey = activeTab && panelTabKey(activeTab)
  const maximized = !!activePanelKey && activePanelKey === maximizedId
  const panelExpanded = maximized && !daemonSettings && !githubPageOpen && !projectFile
  const [panelSlide, setPanelSlide] = useState<{ scope: string; id: string } | null>(null)
  useEffect(() => {
    if (!panelSlide) return
    const timer = setTimeout(() => setPanelSlide(null), 200)
    return () => clearTimeout(timer)
  }, [panelSlide])
  const slidingPanel = panelSlide?.scope === panelScope && panelSlide.id === activePanelKey
  const panelExit = useRef<ReturnType<typeof panelExitShortcut> | null>(null)
  useEffect(() => {
    const keys = panelExitShortcut(desktopShortcutProfile())
    panelExit.current = keys
    window.addEventListener('blur', keys.reset)
    return () => window.removeEventListener('blur', keys.reset)
  }, [])
  useLayoutEffect(() => {
    panelExit.current?.reset()
    if (maximizedId && !maximized)
      setMaximizedTabs(state => setMaximizedTab(state, panelScope))
  }, [panelScope, maximizedId, maximized, panelExpanded])
  function togglePanelSize() {
    if (!activePanelKey || daemonSettings) return
    setPanelSlide({ scope: panelScope, id: activePanelKey })
    setMaximizedTabs(state => setMaximizedTab(state, panelScope,
      state[panelScope] === activePanelKey ? undefined : activePanelKey))
  }
  const pendingWatch = daemonSettings && desktopPreferences.friendsEnabled &&
    openingWatch?.client === connectedClient ? openingWatch : undefined
  useEffect(() => {
    if (openingWatch && !pendingWatch) setOpeningWatch(undefined)
  }, [openingWatch, pendingWatch])
  // Mount a pending feed alongside the accepted ones. Its key survives promotion,
  // so accepting a snapshot does not issue another watch request.
  const watchTargets = pendingWatch
    ? [...(watching?.targets ?? []), pendingWatch.target]
    : watching?.targets ?? []
  const showWatch = !!watching?.selected && !selectedTaskId && !selectedTerminalId && !remoteSelected
  useEffect(() => {
    if (watch && !watching) setWatch(undefined)
    else if (watching?.selected && !showWatch) setWatch({ ...watching, selected: undefined })
  }, [watch, watching, showWatch])

  const [pushRecovery, setPushRecovery] = useState<PushRecovery | null>(null)
  const [syncConflict, setSyncConflict] = useState<PickerConflict | null>(null)
  const [paletteMode, setCommandPaletteOpen] = useState<boolean | 'sync' | NonNullable<PaletteGit['commit']>>(false)
  const commandPaletteOpen = Boolean(paletteMode)
  const syncPreviousFocus = useRef<(() => void) | null>(null)
  const [transcriptFind, setTranscriptFind] = useState<{
    initialQuery: string
    revision: number
    owner: { task: string; client: WakuClient }
    previousFocus: HTMLElement | null
  } | null>(null)
  const moveTranscriptMatch = useRef<((delta: 1 | -1) => void) | null>(null)
  const transcriptFindInput = useRef<HTMLInputElement>(null)
  const [composerFocus, setComposerFocus] = useState<{ taskId: string; sequence: number } | null>(
    null,
  )
  const navigationVersion = useRef(0)
  const sidebarClientId = useRef(crypto.randomUUID())
  const sidebarGeneration = useRef(0)
  const pinRequests = useRef(new Set<string>())
  const [pendingPins, setPendingPins] = useState<Set<string>>(() => new Set())

  useEffect(() => {
    let active = true
    const handle = async (response: ReturnType<typeof One.Notifications.getPendingResponses>[number]) => {
      const version = navigationVersion.current
      const profile = await bannerProfile
      if (!active) return
      const request = response.notification.request
      const threadId = request.content.data.githubThreadId
      if (
        typeof threadId === 'string' &&
        threadId.length > 0 &&
        threadId.length <= 512 &&
        profile &&
        request.identifier === notificationId('github-notification', threadId, profile) &&
        request.content.data.daemonIdentity === profile
      ) {
        One.Notifications.acknowledgeResponse(request.identifier)
        return
      }
      const target = taskNotificationTarget(request.identifier, request.content.data, profile)
      if (target) setNotificationTarget(visits.receive(target, version))
    }
    const subscription = One.Notifications.addResponseReceivedListener(handle)
    for (const response of One.Notifications.getPendingResponses()) void handle(response)
    return () => {
      active = false
      subscription.remove()
    }
  }, [visits])

  useEffect(() => {
    if (!notificationTarget || notificationTarget.remote || !visits.owns(notificationTarget)) return
    if (notificationTarget.navigationVersion !== navigationVersion.current) {
      finishVisit(notificationTarget)
      return
    }
    if (!connectedClient || !taskState?.sessions.some((task) => task.id === notificationTarget.taskId)) return
    revealVisit()
    dismissRestoredSettings()
    void openTaskVisit(notificationTarget.taskId)
    finishVisit(notificationTarget)
  }, [notificationTarget, connectedClient, taskState, revealVisit, visits, finishVisit])
  useEffect(() => {
    const remote = notificationTarget?.remote
    if (!remote || !remoteWorkspace || !visits.owns(notificationTarget)) return
    const { remotes, catalogs } = remoteWorkspace
    let active = true
    const current = () => active && visits.owns(notificationTarget) &&
      notificationTarget.navigationVersion === navigationVersion.current
    const acknowledge = () => finishVisit(notificationTarget)
    void (async () => {
      const identity = remotes.identityFor(remote.hostId)
      if (!identity || await remotes.terminalScopeFor(remote.hostId, identity) !== remote.scope) {
        if (active) acknowledge()
        return
      }
      if (!current()) {
        if (active) acknowledge()
        return
      }
      await catalogs.reconnectHost(remote.hostId)
      if (!current()) {
        if (active) acknowledge()
        return
      }
      if (remotes.identityFor(remote.hostId) !== identity) {
        acknowledge()
        return
      }
      const catalog = catalogs.hosts[remote.hostId]?.catalog
      const task = catalog && 'type' in catalog && catalog.sessions.find(
        (row) => row.id === notificationTarget.taskId,
      )
      if (task) {
        revealVisit()
        dismissRestoredSettings()
        setFocusedProjectId(null)
        selectRemoteTask(remoteTaskVisit(remote.hostId, identity, task))
      } else setWorkspaceError('The notified remote task is unavailable.')
      acknowledge()
    })().catch(() => {
      if (current()) setWorkspaceError('Could not open the notified remote task.')
      if (active) acknowledge()
    })
    return () => { active = false }
  }, [notificationTarget, remoteWorkspace, revealVisit, visits, finishVisit])

  const inputDrafts = useRef(new Map<string, InputDraft>())
  const preparedDrafts = useRef(
    new Map<string, ReturnType<typeof prepareNewTask> & {
      expectedProjectPath: string
      worktreeOptions: WorkspacePreferences
      saved: boolean
      uncertain: boolean
    }>(),
  )
  const [uncertainTaskIds, setUncertainTaskIds] = useState<Set<string>>(() => new Set())
  const [workspaceError, setWorkspaceError] = useState<string | null>(null)
  const positions = useRef(new Map<string, TranscriptPosition>())
  const positionScope = useRef<string | null>(null)
  const refreshWorkspace = useRef<(() => void) | null>(null)
  const continuity = useRef(createIncognitoContinuity()).current
  const lostRuntimeRecovery = useRef(createLostRuntimeRecovery()).current
  const selectedTaskRef = useRef<AgentSession | undefined>(undefined)
  const connectedClientRef = useRef<WakuClient | null>(null)
  connectedClientRef.current = connectedClient
  const localCatalog = useRef({ taskState, draftTasks })
  const inboxTasks = useMemo(() => () => localCatalog.current.taskState?.sessions ?? [], [])
  localCatalog.current = { taskState, draftTasks }
  // Copied daemon directories can contain identical project and task IDs.
  // Keep message journals and drafts with their profile, independently of
  // the checkout identity used for Git operation recovery.
  const daemonServices = useMemo(
    () =>
      createDaemonServiceRegistry({
        changed: (identity) => {
          if (identity === desktopPreferencesOwner) refreshWorkspace.current?.()
        },
        isSelected: (identity, task) =>
          identity === desktopPreferencesOwner && selectedTaskRef.current?.id === task.id,
        beforeDispatch: async (identity, taskId, checkpoints) => {
          if (identity !== desktopPreferencesOwner) throw new Error('The daemon connection changed.')
          const flow = rewindFlowRef.current
          if (!flow || flow.pending(taskId))
            throw new Error('Check the pending rewind before sending follow-ups.')
          await checkpoints.waitForQueue(taskId)
          if (flow.pending(taskId))
            throw new Error('Check the pending rewind before sending follow-ups.')
        },
        checkMutation: (identity, taskId) => {
          if (identity !== desktopPreferencesOwner) throw new Error('The daemon connection changed.')
          if (!rewindFlowRef.current || rewindFlowRef.current.pending(taskId))
            throw new Error('Check the pending rewind before changing follow-ups.')
        },
        checkpointError() {},
      }),
    [],
  )
  const services = daemonServices.forDaemon(desktopPreferencesOwner)
  const {
    transcript: transcript$,
    drafts: drafts$,
    live: live$,
    unseen: unseen$,
    checkpoints,
    followUps: followUps$,
  } = services
  const theme = useDesktopTheme()
  const fonts = useSnapshot(desktopFonts)
  const families = useSnapshot(fontFamilies)
  const reading = useSnapshot(guidedReading)
  useEffect(() => {
    document.documentElement?.style.setProperty('--guided-reading-opacity', reading.opacity + '%')
  }, [reading.opacity])
  const transcript = useSnapshot(transcript$)
  const live = useSnapshot(live$)
  const unseen = useSnapshot(unseen$)
  const followUps = useSnapshot(followUps$)
  const transcriptCheckpoint = useTranscriptCheckpoint(
    checkpoints, activeTaskId,
    activeTaskId ? followUps.queues[activeTaskId] as readonly QueuedMessage[] | undefined : undefined,
  )

  useEffect(() => {
    restoreActionJournal()
    const preferences = readMacDesktopPreferences()
    restoreGuidedReading(desktopPreferencesOwner, preferences.guidedReading, localStorage)
    restoreFamilies(desktopPreferencesOwner, preferences, localStorage)
    Object.assign(preferences, restoreDisplayPreferences(
      desktopPreferencesOwner, preferences, NSLocale.preferredLanguages[0] ?? '', localStorage,
    ))
    restoreTheme(desktopPreferencesOwner, {
      mode: preferences.themeMode, light: preferences.lightPalette, dark: preferences.darkPalette,
    }, localStorage)
    suggestedPrompts.restore(desktopPreferencesOwner, preferences.prompts, browserComposerPreferenceStorage())
    suggestions.restore(desktopPreferencesOwner, preferences.suggestions, browserComposerPreferenceStorage())
    titleReviews.restore(desktopPreferencesOwner, preferences.titleRewrites, browserComposerPreferenceStorage())
    defaults.restore(browserComposerPreferenceStorage())
    preferences.routing = defaults.mode(browserComposerPreferenceStorage(), preferences.routing)
    Object.assign(terminalPreferences, preferences.terminal)
    try {
      preferences.voiceBriefing = restoreVoiceBriefing(desktopPreferencesOwner, preferences.voiceBriefing, localStorage)
      preferences.favorites = readPickerFavorites(localStorage.getItem(favoriteKey), preferences.favorites)
      Object.assign(terminalPreferences, readTerminalPreferences(desktopPreferencesOwner, preferences.terminal, localStorage))
      for (const field of ['dictationExperiment', 'dictationEnabled'] as const) {
        const saved = localStorage.getItem('one.' + field + '.' + desktopPreferencesOwner)
        if (saved === '1' || saved === '0') preferences[field] = saved === '1'
      }
      preferences.automationsEnabled = automationPreference(
        localStorage.getItem(automationsPreferenceKey(desktopPreferencesOwner)), preferences.automationsEnabled,
      )
      preferences.friendsEnabled = friendsEnabled(
        localStorage.getItem(friendPreferenceKey(desktopPreferencesOwner)), preferences.friendsEnabled,
      )
      Object.assign(preferences, notificationOverrides(desktopPreferencesOwner, localStorage))
      Object.assign(preferences.workspace, readWorkspaceOverrides(desktopPreferencesOwner, localStorage))
      Object.assign(preferences, readGitOverrides(desktopPreferencesOwner, localStorage))
    } catch {
      // Retain the imported desktop preferences if local storage is unavailable.
    }
    setGithubReferences(preferences.githubReferences)
    setDesktopPreferences(preferences)
    restoreDesktopFonts(preferences)
    const { archivedEmployees, collapsedGroups, directory, markdown, unread, ...history } = readMacAppStatePreferences()
    unseen$.setDaemon(desktopPreferencesOwner, daemonConfig.kind === 'unconfigured' ? unread : undefined)
    try {
      setDismissedEmployees(new Set([...archivedEmployees, ...readDismissals(localStorage, dismissalKey(desktopPreferencesOwner))]))
    } catch {
      setDismissedEmployees(new Set(archivedEmployees))
    }
    restoreMarkdownPreview(desktopPreferencesOwner, directory, markdown, localStorage)
    setSidebarHistory(readSidebarHistory(desktopPreferencesOwner, history))
    setCollapsedGroups(new Set(readSidebarFolds(desktopPreferencesOwner, collapsedGroups)))
  }, [])

  const recentTranscripts = useMemo(() => createRecentTranscripts(), [])
  useEffect(() => recentTranscripts.clear, [recentTranscripts])
  const remoteTranscript = remoteWorkspace?.catalogs.selection.transcript
  useEffect(() => {
    recentTranscripts.resize(desktopPreferences.recentTranscriptLimit)
    transcript$.retain(recentTranscripts)
    remoteTranscript?.retain(recentTranscripts)
  }, [recentTranscripts, desktopPreferences.recentTranscriptLimit, transcript$, remoteTranscript])

  const allRemoteRows = useRemoteRows(remoteWorkspace?.catalogs)
  useEffect(() => {
    if (connectedClient && taskState) recentTranscripts.observe(connectedClient, taskState.sessions)
  }, [recentTranscripts, connectedClient, taskState, selectedTaskId])
  useEffect(() => {
    const catalogs = remoteWorkspace?.catalogs
    if (!catalogs) return
    for (const [id, host] of Object.entries(catalogs.hosts)) {
      const client = catalogs.clientFor(id)
      if (client && host.catalog && 'type' in host.catalog && host.catalog.type === 'taskState')
        recentTranscripts.observe(client, host.catalog.sessions)
    }
  }, [recentTranscripts, remoteWorkspace, allRemoteRows, remoteSelected])
  useEffect(() => {
    setSidebarNow(Date.now())
  }, [
    allRemoteRows,
    taskState,
    sidebarOrdering,
    desktopPreferences.sidebarDayStartHour,
    desktopPreferences.dormantAfterDays,
  ])

  useEffect(() => {
    const now = Date.now()
    let delay = sidebarNextUpdateDelay(
      [...(taskState?.sessions ?? []), ...allRemoteRows.map(row => row.task as AgentSession)],
      now,
      desktopPreferences.sidebarDayStartHour,
      sidebarOrdering,
      desktopPreferences.dormantAfterDays,
    )
    for (const terminal of terminals) {
      const started = terminal.commandStartedAt ?? terminal.openedAt
      if (started === undefined) continue
      const elapsed = Math.max(0, now - started)
      const step = elapsed < 3_600_000 ? 60_000 : elapsed < 86_400_000 ? 3_600_000 : 86_400_000
      delay = Math.min(delay, Math.max(1, started + (Math.floor(elapsed / step) + 1) * step - now))
    }
    const refresh = () => setSidebarNow(Date.now())
    const timer = setTimeout(refresh, delay)
    document.addEventListener('visibilitychange', refresh)
    window.addEventListener('focus', refresh)
    return () => {
      clearTimeout(timer)
      document.removeEventListener('visibilitychange', refresh)
      window.removeEventListener('focus', refresh)
    }
  }, [
    sidebarNow,
    terminals,
    taskState,
    allRemoteRows,
    sidebarOrdering,
    desktopPreferences.sidebarDayStartHour,
    desktopPreferences.dormantAfterDays,
  ])

  useEffect(() => {
    const root = document.documentElement
    if (!root) return
    if (theme.mode === 'system') delete root.dataset.theme
    else root.dataset.theme = theme.mode
    root.dataset.lightPalette = theme.light
    root.dataset.darkPalette = theme.dark
  }, [
    theme.mode,
    theme.light,
    theme.dark,
  ])

  useEffect(() => {
    const style = document.documentElement?.style
    if (!style) return
    style.setProperty('--ui-font-family', fontStack(families.uiFontFamily, false))
    style.setProperty('--code-font-family', fontStack(families.codeFontFamily, true))
  }, [families.uiFontFamily, families.codeFontFamily])

  useEffect(() => {
    const style = document.documentElement?.style
    if (!style) return
    style.setProperty('--ui-font-scale', String(fonts.uiFontSize / 14))
    style.setProperty('--code-font-size', `${fonts.codeFontSize}px`)
    style.setProperty('--diff-gutter-width', `${Math.round(fonts.codeFontSize * 3 + 14)}px`)
    style.setProperty('--diff-row-height', `${Math.round(fonts.codeFontSize * 1.5)}px`)
  }, [fonts.uiFontSize, fonts.codeFontSize])

  useEffect(() => {
    const unbind = services.bindClient(connectedClient)
    if (connectedClient) void drafts$.load()
    return unbind
  }, [connectedClient, services, drafts$])

  useEffect(() => {
    workspaceCatalogs.current?.routing.replaceLocalCatalog(
      taskState?.projects.map((project) => project.id) ?? [],
      taskState?.sessions.map((task) => task.id) ?? [],
      Object.keys(draftTasks),
    )
  }, [taskState, draftTasks, remoteWorkspace])

  useEffect(() => {
    if (!remoteWorkspace) return
    return bindRemoteDrafts(remoteWorkspace.remotes)
  }, [remoteWorkspace])

  useEffect(() => {
    if (connectedClient && catalogCurrent && taskState) {
      checkpoints.observe(taskState.sessions)
      followUps$.scan(taskState.sessions)
    }
  }, [connectedClient, catalogCurrent, taskState, followUps$, checkpoints])

  useEffect(() => {
    if (!connectedClient) return
    const unsubscribe = connectedClient.subscribeRuntimeControls((event) =>
      taskNotifications.observeControl(event, connectedClient),
    )
    return () => {
      unsubscribe()
      taskNotifications.reset()
    }
  }, [connectedClient, taskNotifications])

  useEffect(() => {
    if (connectedClient && catalogCurrent && taskState)
      taskNotifications.observe(
        taskState.sessions,
        taskState.projects,
        selectedTerminalId ? null : selectedTaskId,
        connectedClient,
        focusedProject?.id ?? null,
      )
  }, [
    connectedClient,
    catalogCurrent,
    taskState,
    taskNotifications,
    selectedTaskId,
    selectedTerminalId,
    focusedProject?.id,
  ])

  const refreshRemoteSoundView = useRef<(() => void) | null>(null)
  const remoteSoundView = useRef({ terminal: selectedTerminalId, focusedProject })
  remoteSoundView.current = { terminal: selectedTerminalId, focusedProject }
  useEffect(() => {
    if (!remoteWorkspace) return
    const { remotes, catalogs: { selection } } = remoteWorkspace
    const observers = new Map<string, {
      client: WakuClient
      observer: ReturnType<typeof createTaskNotifications>
      unsubscribe: () => void
    }>()
    function observe() {
      for (const [hostId, entry] of observers) {
        if (!remoteSoundView.current.focusedProject &&
            remotes.state.hosts[hostId]?.phase === 'connected' &&
            remotes.clientFor(hostId) === entry.client) continue
        entry.observer.reset()
        entry.unsubscribe()
        observers.delete(hostId)
      }
      if (remoteSoundView.current.focusedProject) return
      for (const [hostId, host] of Object.entries(remotes.state.hosts)) {
        const client = remotes.clientFor(hostId)
        if (!client || host.phase !== 'connected' || !host.catalog || !('type' in host.catalog)) continue
        let entry = observers.get(hostId)
        if (!entry) {
          const identity = remotes.identityFor(hostId)
          if (!identity) continue
          const observer = createTaskNotifications(() => notificationPreferences.current, undefined, {
            hostId,
            scope: () => remotes.terminalScopeFor(hostId, identity),
          })
          const unsubscribe = client.subscribeRuntimeControls((event) => observer.observeControl(event, client))
          entry = { client, observer, unsubscribe }
          observers.set(hostId, entry)
        }
        const selected = !remoteSoundView.current.terminal && selection.state.hostId === hostId
          ? selection.state.sessionId
          : null
        entry.observer.observe(host.catalog.sessions, host.catalog.projects, selected, client, null)
      }
    }
    refreshRemoteSoundView.current = observe
    const unsubscribeHosts = subscribe(remotes.state, observe, true)
    const unsubscribeSelection = subscribe(selection.state, observe, true)
    observe()
    return () => {
      refreshRemoteSoundView.current = null
      unsubscribeHosts()
      unsubscribeSelection()
      for (const entry of observers.values()) {
        entry.observer.reset()
        entry.unsubscribe()
      }
    }
  }, [remoteWorkspace, focusedProject?.id])
  useEffect(() => refreshRemoteSoundView.current?.(), [selectedTerminalId])

  useEffect(() => {
    if (connectedClient && activeTaskId && draftTask?.id !== activeTaskId)
      void followUps$.refresh(activeTaskId)
  }, [connectedClient, activeTaskId, followUps$, draftTask?.id])

  useEffect(() => {
    if (!connectedClient || !taskState) return
    unseen$.seed(taskState.sessions)
  }, [connectedClient, taskState, unseen$])

  useEffect(() => {
    if (daemonConfig.kind === 'invalid') return
    let active = true
    let latestRefresh = 0
    let connection: ReturnType<typeof createDaemonConnection> | undefined
    let unsubscribeTaskState: (() => void) | undefined
    let recoveryTimer: ReturnType<typeof setTimeout> | undefined
    let stabilityTimer: ReturnType<typeof setTimeout> | undefined
    let recoveryAttempts = 0
    let connectionGeneration = 0
    function scheduleRecovery() {
      if (!active || recoveryTimer !== undefined) return
      if (stabilityTimer !== undefined) clearTimeout(stabilityTimer)
      stabilityTimer = undefined
      connectionGeneration++
      continuity.disconnect()
      lostRuntimeRecovery.disconnect()
      latestRefresh++
      unsubscribeTaskState?.()
      unsubscribeTaskState = undefined
      connection?.stop()
      connection = undefined
      refreshWorkspace.current = null
      setConnectedClient(null)
      if (recoveryAttempts >= 5) {
        setStatus('error', 'The daemon could not be restarted.')
        return
      }
      setStatus('disconnected', 'The daemon stopped. Reconnecting…')
      const delay = Math.min(500 * 2 ** recoveryAttempts++, 8000)
      recoveryTimer = setTimeout(() => {
        recoveryTimer = undefined
        void connect()
      }, delay)
    }
    const managed =
      daemonConfig.kind === 'unconfigured'
        ? createManagedDaemon(createMacDaemonHost(readMacDaemonSettings), 15_000, scheduleRecovery)
        : undefined
    setTaskState(null)
    setWorkspaceError(null)
    setStatus('connecting', null)
    const connect = async () => {
      const generation = ++connectionGeneration
      const current = () => active && generation === connectionGeneration
      try {
        const endpoint = daemonConfig.kind === 'external' ? daemonConfig : await managed!.start()
        if (!current()) return
        const client = new WakuClient({
          address: endpoint.address,
          token: endpoint.token,
          bufferUnsubscribedRuntimeEvents: false,
          retainUnfilteredAttention: true,
        })
        const recoveryJournal = daemonTreeScope(daemonConfig)
          .then((scope) =>
            scope
              ? createRecoveryDispatchJournal(JSON.stringify([terminalCloseScope, scope]), localStorage)
              : null,
          )
          .catch(() => null)
        let refreshing = false
        let refreshPending = false
        let fresh = true
        const refresh = async () => {
          if (!current() || daemon.state.connectedClient !== client) return
          if (refreshing) {
            refreshPending = true
            return
          }
          refreshing = true
          try {
            do {
              refreshPending = false
              const requestNumber = ++latestRefresh
              try {
                let next = await readTaskState(client)
                next = await continuity.reconcile(
                  client,
                  next,
                  fresh,
                  () => current() && client.connected && requestNumber === latestRefresh,
                  () => {
                    if (current() && client.connected) void refresh()
                  },
                  () => current() && client.connected,
                  (task) => {
                    if (active) reportUnconfirmedRecovery(task)
                  },
                )
                const journal = fresh ? await recoveryJournal : null
                if (current() && requestNumber === latestRefresh) {
                  if (!publishCatalog(client, next)) return
                  const firstCatalog = fresh
                  fresh = false
                  setWorkspaceError(null)
                  lostRuntimeRecovery.observe(
                    client,
                    next,
                    firstCatalog,
                    () => current() && client.connected,
                    () => {
                      if (current() && client.connected) void refresh()
                    },
                    (task, dismiss) => {
                      if (active) reportUnconfirmedRecovery(task, undefined, dismiss)
                    },
                    journal,
                  )
                }
              } catch (cause) {
                if (current() && requestNumber === latestRefresh)
                  setWorkspaceError(
                    cause instanceof Error ? cause.message : 'Could not read the daemon workspace.',
                  )
              }
            } while (refreshPending && current() && client.connected)
          } finally {
            refreshing = false
          }
        }
        refreshWorkspace.current = () => {
          void refresh()
        }
        unsubscribeTaskState = client.subscribeTaskState(() => {
          void refresh()
        })
        connection = createDaemonConnection(client, {
          onStatus: (status, message) => {
            if (current()) {
              setStatus(status, message)
            }
          },
          onConnected: () => {
            void (async () => {
              if (!current()) return
              if ('allowedOrigins' in endpoint && !(await listener.restore(client, endpoint))) return
              if (current() && client.connected) {
                fresh = true
                if (stabilityTimer !== undefined) clearTimeout(stabilityTimer)
                stabilityTimer = setTimeout(() => {
                  stabilityTimer = undefined
                  if (current() && client.connected) recoveryAttempts = 0
                }, 30_000)
                setConnectedClient(client)
                void refresh()
              }
            })().catch(() => {
              if (current()) {
                setStatus('error', 'Could not apply daemon exposure settings.')
              }
            })
          },
          onDisconnected: () => {
            if (current()) {
              if (stabilityTimer !== undefined) clearTimeout(stabilityTimer)
              stabilityTimer = undefined
              latestRefresh++
              continuity.disconnect()
              lostRuntimeRecovery.disconnect()
              setConnectedClient(null)
            }
          },
        })
        connection.start()
      } catch (cause) {
        if (!current()) return
        if (managed && recoveryAttempts > 0) scheduleRecovery()
        else {
          setStatus('error', cause instanceof Error ? cause.message : 'Could not start the daemon.')
        }
      }
    }
    void connect()
    return () => {
      active = false
      continuity.disconnect()
      lostRuntimeRecovery.disconnect()
      if (recoveryTimer !== undefined) clearTimeout(recoveryTimer)
      if (stabilityTimer !== undefined) clearTimeout(stabilityTimer)
      refreshWorkspace.current = null
      setConnectedClient(null)
      unsubscribeTaskState?.()
      connection?.stop()
      void managed?.stop().catch(() => {})
    }
  }, [retryCount, daemon, setStatus, setConnectedClient, setTaskState, publishCatalog])

  useEffect(() => {
    if (searchLanding && selectedTaskId !== searchLanding.taskId) setSearchLanding(null)
  }, [searchLanding, selectedTaskId])

  useEffect(() => {
    if (
      !connectedClient ||
      !selectedTaskId ||
      phase !== 'connected' ||
      draftTask?.id === selectedTaskId
    ) {
      transcript$.clear()
      return
    }
    if (selectionScope && positionScope.current !== selectionScope) {
      positionScope.current = selectionScope
      try {
        positions.current = readTranscriptPositions(
          localStorage, selectionScope,
          daemonConfig.kind === 'unconfigured' ? readMacDesktopState : undefined,
        )
      } catch {
        positions.current = new Map()
      }
    }
    const parked = positions.current.get(selectedTaskId)
    const task = terminalHistoryOwners.current.taskState?.sessions.find((row) => row.id === selectedTaskId)
    const tail = !explicitLanding && resumeAtLiveTail(parked, task?.status)
    if (tail) saveDesktopTranscriptPosition(selectedTaskId, { kind: 'tail' })
    setParkedLanding(null)
    let active = true
    const restore = !explicitLanding && !tail && parked?.kind === 'row' && !!transcriptPositionEntryId(parked)
    setOpeningParked(restore)
    if (restore) {
      void transcript$.openParked(connectedClient, selectedTaskId, parked,
        (messageId) => setParkedLanding({
          taskId: selectedTaskId, messageId, key: crypto.randomUUID(), viewOffset: parked.viewOffset,
        }),
        () => {
          saveDesktopTranscriptPosition(selectedTaskId, { kind: 'tail' })
          setParkedLanding(null)
        },
      ).finally(() => { if (active) setOpeningParked(false) })
    } else void transcript$.open(connectedClient, selectedTaskId, explicitLanding?.match ?? explicitLanding?.messageId)
    return () => {
      active = false
      transcript$.clear()
    }
  }, [connectedClient, selectedTaskId, phase, transcript$, draftTask?.id, explicitLanding?.key, selectionScope, reopenLatest])

  function returnToLatest(taskId: string) {
    positionEpoch.current++
    saveDesktopTranscriptPosition(taskId, { kind: 'tail' })
    setParkedLanding(null)
    setSearchLanding(null)
    setReopenLatest(positionEpoch.current)
  }

  function refreshAfterRewind(client: WakuClient, taskId: string) {
    if (latestLanding.current !== activeLanding) return
    setTranscriptFind((open) => open === transcriptFind ? null : open)
    if (activeLanding) returnToLatest(taskId)
    else void transcript$.retry(client)
  }

  function saveDesktopTranscriptPosition(taskId: string, position: TranscriptPosition) {
    rememberTranscriptPosition(positions.current, taskId, position)
    if (!selectionScope || positionScope.current !== selectionScope) return
    const tasks = terminalHistoryOwners.current.taskState?.sessions
    if (!tasks) return
    try {
      writeTranscriptPositions(localStorage, selectionScope, positions.current,
        (id) => !!restorableDesktopTask(tasks, id))
    } catch {}
  }

  useEffect(() => {
    if (terminalStorage !== undefined || !taskState || !connectedClient) return
    let legacy: unknown
    let legacyReadFailed = false
    if (daemonConfig.kind === 'unconfigured') {
      try {
        legacy = readMacDesktopState()
        importAccessDefaults(desktopPreferencesOwner, legacy)
        defaults.restore(browserComposerPreferenceStorage(), legacy)
        importDesktopComposerPreferences(browserComposerPreferenceStorage(), desktopPreferencesOwner, legacy)
        importEnvironment(desktopPreferencesOwner, legacy)
        setModelWindows(rememberedWindows(legacy))
        const imported = (legacy as { recent_model_uses?: unknown } | null)?.recent_model_uses
        setRecentUses((items) => recentModels(items, imported))
        legacyPanels.current = legacyPanelSessions(legacy)
        importedWorkspaceModes.current = legacyWorkspaceModes(legacy)
        importedWorkspaceBases.current = legacyWorkspaceBases(legacy)
        if (legacy !== undefined) {
          const state = legacy as { saved_drafts?: unknown[]; remote_submission_drafts?: unknown[] }
          if (state?.saved_drafts?.length || state?.remote_submission_drafts?.length) {
            void readMacDraftHosts().then(hosts => {
              const result = importLegacySavedDrafts(
                globalThis.localStorage, state, taskState, hosts, desktopPreferencesOwner,
              )
              if (result.failed) setWorkspaceError('Some saved drafts could not be imported.')
            }).catch(() => setWorkspaceError('Could not read saved drafts from desktop state.'))
          }
        }
      } catch {
        legacyReadFailed = legacy === undefined
        setWorkspaceError('Could not read saved drafts from desktop state.')
      }
    }
    try {
      const storage = globalThis.localStorage
      const saved = readTerminalLayout(
        storage,
        terminalCloseScope,
        taskState.sessions,
        terminalCloseQueue.isPending,
        () => {
          if (legacyReadFailed) throw new Error('Could not read desktop state.')
          return readMacLegacyTerminals(taskState, legacy)
        },
        (host, id) => terminalHosts.queue(host).isPending(id),
      )
      terminalLayoutReadOnly.current = !!saved.readOnly
      if (saved.readOnly)
        setWorkspaceError('Some saved terminals could not be restored. Terminal layout changes will not be saved.')
      if (saved.terminals.length) {
        retainedTerminals.current = new Set(saved.terminals.map((item) => item.id))
        setTerminals((current) => [...saved.terminals, ...current])
        setPaneGroups((current) => [...saved.groups, ...current])
        if (!terminals.length) {
          setSelectedTerminalId(saved.selected)
          setTerminalsExpanded(saved.expanded)
        }
      }
      setTerminalStorage(storage)
    } catch {
      setTerminalStorage(null)
      setWorkspaceError('Could not restore the saved terminal layout.')
    }
  }, [terminalStorage, taskState, connectedClient, terminalCloseQueue, terminals.length])

  useEffect(() => {
    if (!terminalStorage || !taskState || !connectedClient || terminalDrag.current || terminalLayoutReadOnly.current) return
    try {
      retainedTerminals.current = writeTerminalLayout(terminalStorage, terminalCloseScope, {
        terminals, groups: paneGroups, selected: selectedTerminalId, expanded: terminalsExpanded,
      }, taskState.sessions)
    } catch {
      setWorkspaceError('Could not save the terminal layout.')
    }
  }, [terminalStorage, taskState, connectedClient, terminals, paneGroups, selectedTerminalId, terminalsExpanded, terminalDragRevision])

  const workspaceElement = useRef<HTMLElement | null>(null)
  const [workspaceWidth, setWorkspaceWidth] = useState(0)
  const [desktopFilesWidth, setDesktopFilesWidth] = useState<number | null>(null)
  const [chatIntros, setChatIntros] = useState<ChatIntros | null>(null)
  const [loadedPanelScope, setLoadedPanelScope] = useState<string | null>(null)
  const editorLayout = useMemo(() => fileEditorLayout(setDesktopFilesWidth), [selectionScope])
  const [gitTopHeight, setGitTopHeight] = useState(280)
  const [desktopGitWidth, setDesktopGitWidth] = useState<number | null>(null)
  const [sidebarLayout, setSidebarLayout] = useState<DesktopSidebarLayout | null>(null)
  const sidebarScroll = useRef<ReturnType<typeof sidebarScrollPosition> | null>(null)
  const sidebarVisible = sidebarLayout?.visible ?? true
  const sidebarMaximum = sidebarWidthLimit(workspaceWidth)
  const sidebarWidth = Math.min(sidebarMaximum, sidebarLayout?.width ?? SIDEBAR_DEFAULT_WIDTH)
  useEffect(() => {
    const element = workspaceElement.current
    if (!element) return
    const measure = () => setWorkspaceWidth(element.clientWidth)
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(element)
    return () => observer.disconnect()
  }, [])
  useEffect(() => {
    if (!selectionScope) return
    let legacyState: unknown
    if (daemonConfig.kind === 'unconfigured') {
      try {
        legacyState = readMacDesktopState()
      } catch {}
    }
    try {
      scriptHistory.current = readScriptHistory(localStorage, selectionScope, legacyState)
    } catch {
      scriptHistory.current = []
    }
    void seedWindowPlacement(legacyState, () => visitWindow.current).catch(() => {})
    setChatIntros(readChatIntros(desktopPreferencesOwner, legacyState, localStorage))
    const legacy = () => legacyState
    setSidebarLayout(readDesktopSidebarLayout(localStorage, selectionScope, legacy))
    setDesktopFilesWidth(readDesktopPanelWidth(localStorage, selectionScope, 'files', legacy))
    setGitTopHeight(readGitTop(localStorage, selectionScope, legacyState))
    setDesktopGitWidth(readDesktopPanelWidth(localStorage, selectionScope, 'git', legacy))
    const scroll = sidebarScrollPosition(localStorage, selectionScope, legacyState)
    sidebarScroll.current = scroll
    setLoadedPanelScope(selectionScope)
    return () => {
      scroll.flush()
      sidebarScroll.current = null
    }
  }, [selectionScope])
  // Restore once the catalog has populated the list, including after a
  // reconnect or sidebar remount. Streaming task changes must not snap it back.
  const sidebarReady = sidebarVisible && phase === 'connected' && !!taskState &&
    !!selectionScope && loadedPanelScope === selectionScope
  useLayoutEffect(() => {
    if (!sidebarReady || !sidebarContent.current || !sidebarScroll.current) return
    const scroll = sidebarScroll.current
    sidebarContent.current.scrollTop = scroll.top
    return scroll.flush
  }, [sidebarReady, selectionScope])
  useEffect(() => {
    if (!selectionScope || !sidebarLayout) return
    try {
      writeDesktopSidebarLayout(localStorage, selectionScope, sidebarLayout)
    } catch {
      setWorkspaceError('Could not save the sidebar layout.')
    }
  }, [selectionScope, sidebarLayout])
  useEffect(() => {
    if (!selectionScope || loadedPanelScope !== selectionScope) return
    try {
      if (desktopFilesWidth !== null)
        writeDesktopPanelWidth(localStorage, selectionScope, 'files', desktopFilesWidth)
      if (desktopGitWidth !== null)
        writeDesktopPanelWidth(localStorage, selectionScope, 'git', desktopGitWidth)
    } catch {
      setWorkspaceError('Could not save the panel width.')
    }
  }, [selectionScope, loadedPanelScope, desktopFilesWidth, desktopGitWidth])
  function toggleSidebar() {
    setSidebarLayout((layout) => ({
      visible: !(layout?.visible ?? true),
      width: layout?.width ?? SIDEBAR_DEFAULT_WIDTH,
    }))
  }
  const [lastDesktopProjectId, setLastDesktopProjectId] = useState<string | null>(null)
  const remotePage = useRef<ProjectBookmark | null>(null)
  const initialHistory = useRef<{scope: string; history: ReturnType<typeof readDesktopTaskHistory>} | null>(null)
  const [desktopSelectionReady, setDesktopSelectionReady] = useState(false)
  const [remoteSelectionToRestore, setRemoteSelectionToRestore] = useState<RemoteDesktopSelection | null>(null)
  useEffect(() => {
    if (desktopSelectionReady || !selectionScope || !connectedClient || !taskState) return
    setDesktopSelectionReady(true)
    try {
      let importedState: unknown
      let loadedLegacy = false
      const legacy = daemonConfig.kind === 'unconfigured' ? () => {
        if (!loadedLegacy) {
          importedState = readMacDesktopState()
          loadedLegacy = true
        }
        return importedState
      } : undefined
      setLastDesktopProjectId(readDesktopTaskProject(localStorage, selectionScope, taskState.projects, legacy))
      if (navigationVersion.current || selectedTaskId || remoteSelected) return
      const history = readDesktopTaskHistory(localStorage, selectionScope, legacy, browserProjects)
      initialHistory.current = { scope: selectionScope, history }
      if (desktopPreferences.projectsPage && history.active?.kind === 'projects' && 'bookmark' in history.active)
        remotePage.current = history.active
      const page = startupPage(history, desktopPreferences, browserProjects)
      if (page) {
        // Keep the startup navigation version so the task underneath can
        // still reconnect to its original remote host.
        setSelectedTerminalId(null)
        if (page.kind === 'projects') setBrowserProjectId(page.id)
        setGithubPage(page.kind)
      }
      if (!daemonSettings && !notificationTarget && !pendingDesktopLinks.length) {
        try {
          const settings = readSettingsPage(localStorage, selectionScope, legacy)
          if (settings) setDaemonSettings(current => current ?? { page: settings, restored: true })
        } catch {
          setWorkspaceError('Could not restore the Settings section.')
        }
      }
      const remote = readRemoteDesktopSelection(localStorage, selectionScope)
      if (remote) {
        setRemoteSelectionToRestore(remote)
        return
      }
      const task = readDesktopTaskSelection(
        localStorage, selectionScope, taskState.sessions,
        legacy,
      )
      if (task) setSelectedTask(task)
    } catch {
      setWorkspaceError('Could not restore the last selected task.')
    }
  }, [desktopSelectionReady, selectionScope, connectedClient, taskState, selectedTaskId, remoteSelected])

  const rememberSettingsPage = useCallback((page: SettingsVisit['page'] | null) => {
    if (!desktopSelectionReady || !selectionScope) return
    try {
      writeSettingsPage(localStorage, selectionScope, page)
    } catch {
      setWorkspaceError('Could not save the Settings section.')
    }
  }, [desktopSelectionReady, selectionScope])
  useEffect(() => {
    if (!daemonSettings) rememberSettingsPage(null)
  }, [daemonSettings, rememberSettingsPage])

  useEffect(() => {
    if (!remoteSelectionToRestore || !remoteWorkspace) return
    const { hostId, scope, taskId } = remoteSelectionToRestore
    const { remotes, catalogs } = remoteWorkspace
    const identity = remotes.identityFor(hostId)
    if (!identity || navigationVersion.current || remoteSelected) {
      setRemoteSelectionToRestore(null)
      return
    }
    let active = true
    let checking = false
    const restorable = () => active && !navigationVersion.current &&
      !catalogs.selection.state.hostId && remotes.identityFor(hostId) === identity
    const restore = async () => {
      if (!restorable()) {
        if (active) setRemoteSelectionToRestore(null)
        return
      }
      const host = remotes.state.hosts[hostId]
      if (checking || host?.phase !== 'connected') return
      checking = true
      try {
        const currentScope = await remotes.terminalScopeFor(hostId, identity)
        if (!restorable() || currentScope !== scope) return
        const catalog = catalogs.hosts[hostId]?.catalog
        if (catalog && 'type' in catalog && restorableDesktopTask(catalog.sessions, taskId)) {
          const task = catalog.sessions.find((item) => item.id === taskId)!
          await catalogs.selection.select({ hostId, identity, projectId: task.project_id, sessionId: task.id })
        }
      } catch {
        if (restorable()) setWorkspaceError('Could not restore the last remote task.')
      } finally {
        if (active) setRemoteSelectionToRestore(null)
      }
    }
    const unsubscribe = subscribe(remotes.state, () => void restore(), true)
    void restore()
    return () => {
      active = false
      unsubscribe()
    }
  }, [remoteSelectionToRestore, remoteWorkspace, remoteSelected, selectedTaskId])

  useEffect(() => {
    if (!selectionScope || !remoteWorkspace || !remoteSelected) return
    const { remotes, catalogs } = remoteWorkspace
    const { hostId, sessionId } = catalogs.selection.state
    const identity = hostId && remotes.identityFor(hostId)
    if (!hostId || !sessionId || !identity) return
    const catalog = catalogs.hosts[hostId]?.catalog
    if (!catalog || !('type' in catalog) || !restorableDesktopTask(catalog.sessions, sessionId)) return
    let active = true
    void remotes.terminalScopeFor(hostId, identity).then((scope) => {
      const selection = catalogs.selection.state
      if (active && scope && selection.hostId === hostId && selection.sessionId === sessionId &&
          remotes.identityFor(hostId) === identity) {
        writeRemoteDesktopSelection(localStorage, selectionScope, { hostId, scope, taskId: sessionId })
      }
    }).catch(() => {
      if (active) setWorkspaceError('Could not save the selected remote task.')
    })
    return () => { active = false }
  }, [selectionScope, remoteWorkspace, remoteSelected])

  useEffect(() => {
    if (!desktopSelectionReady || !selectionScope || !connectedClient || !taskState || remoteSelected || remoteSelectionToRestore ||
        (!selectedTaskId && !navigationVersion.current)) return
    try {
      writeDesktopTaskSelection(
        localStorage, selectionScope, restorableDesktopTask(taskState.sessions, selectedTaskId),
      )
    } catch {
      setWorkspaceError('Could not save the selected task.')
    }
  }, [desktopSelectionReady, selectionScope, connectedClient, taskState, selectedTaskId, remoteSelected, remoteSelectionToRestore])

  useEffect(() => {
    if (!desktopSelectionReady || !selectionScope || !connectedClient || !taskState || remoteSelected) return
    const projectId = draftTask?.project_id ??
      taskState.sessions.find((task) => task.id === selectedTaskId)?.project_id
    if (!projectId || !taskState.projects.some((project) => project.id === projectId)) return
    setLastDesktopProjectId(projectId)
    try {
      writeDesktopTaskProject(localStorage, selectionScope, projectId)
    } catch {
      setWorkspaceError('Could not save the selected project.')
    }
  }, [desktopSelectionReady, selectionScope, connectedClient, taskState, draftTask?.project_id, selectedTaskId, remoteSelected])

  const projects = taskState?.projects ?? []
  const projectsById = useMemo(() => new Map(projects.map((project) => [project.id, project])), [projects])
  const projectsRef = useRef(projectsById)
  projectsRef.current = projectsById
  useEffect(() => {
    if (!taskState) return
    const projectPaths = new Map(taskState.projects.map((project) => [project.id, project.path]))
    const workspaces = new Map(
      taskState.sessions.map((task): [string, string | null] => [
        task.id,
        task.workspace?.kind === 'worktree'
          ? task.workspace.adoptedBy
            ? null
            : task.workspace.path
          : task.workspace?.kind === 'newWorktree'
            ? null
            : (projectPaths.get(task.project_id) ?? null),
      ]),
    )
    const moved = new Map<string, DesktopTerminal>()
    if (connectedClient?.connected && !terminalDrag.current && !terminalLayoutReadOnly.current) {
      const owners = new Set(taskState.sessions.filter(task =>
        task.archived_at == null && !task.friend_peer_id && !task.boss_managed,
      ).map(task => task.id))
      for (const pane of terminals) {
        if (!pane.owner || !owners.has(pane.owner)) continue
        if (terminalCloseIntents.current.has(pane.id) || terminalToClose?.includes(pane.id)) continue
        const next = movedTerminal(pane, workspaces, () => !!workspaceFollowers.current.get(pane.id)?.())
        if (!next) continue
        // Let TerminalView finish any outstanding open before it closes the old
        // PTY. The replacement uses a different ID, even in the same split.
        terminalCloseIntents.current.add(pane.id)
        if (!terminalCloseQueue.stage(pane.id))
          setWorkspaceError('Could not save the pending terminal close; keep the app open until it reconnects.')
        moved.set(pane.id, next)
      }
    }
    setTerminals((current) => reconcileTerminalOwnership(
      moved.size ? current.map(item => moved.get(item.id) ?? item) : current, workspaces,
    ))
    if (!moved.size) return
    const update = (id: string | null) => id ? moved.get(id)?.id ?? id : null
    setPaneGroups(groups => movePaneGroups(groups, moved))
    setSelectedTerminalId(update)
    setStandaloneDock(update)
    setPaneZoom(update)
    setPaneFocus(update)
    setTerminalByTask(current => moveTaskTerminalSelection(current, paneGroups, moved))
    setPanelTabs(current => moveTerminalTabs(current, moved))
  }, [taskState])
  const projectlessProjects = projects.filter((project) =>
    isProjectlessPath(project.path, taskState?.projectlessRoot),
  )
  const allOrdinaryProjects = useMemo(
    () => projects.filter(project => !isProjectlessPath(project.path, taskState?.projectlessRoot)),
    [projects, taskState?.projectlessRoot],
  )
  const projectName = useMemo(() => projectDisplayNames([
    { projects, projectlessRoot: taskState?.projectlessRoot },
    ...(remoteWorkspace ? remoteProjectCatalogs : []),
  ], desktopPreferences.locale), [
    projects, taskState?.projectlessRoot, remoteWorkspace, remoteProjectCatalogs, desktopPreferences.locale,
  ])
  const localProjectLabel = (project: Project) => projectName(project.id) ?? project.name
  const projectLocations = useProjectLocations(
    daemonConfig.kind === 'unconfigured' && taskState ? connectedClient : null,
    desktopPreferences.locale,
    localProjectLabel,
    () => refreshWorkspace.current?.(),
    (message, locate) => setTaskToast(({ version }) => ({ message, version: version + 1, archive: false, locate })),
  )
  const ordinaryProjectsRef = useRef(allOrdinaryProjects)
  ordinaryProjectsRef.current = allOrdinaryProjects
  const finderProjects = useMemo(() => {
    const recent = new Map<string, number>()
    for (const task of taskState?.sessions ?? [])
      recent.set(
        task.project_id,
        Math.max(recent.get(task.project_id) ?? 0, sidebarTaskTimestamp(task)),
      )
    const local: FinderProject[] = (taskState?.projects ?? [])
      .filter(
        (project) =>
          !project.temporary &&
          project.kind !== 'friends' &&
          !isProjectlessPath(project.path, taskState?.projectlessRoot),
      )
      .map((project) => ({
        id: project.id,
        name: projectName(project.id) ?? project.name,
        path: project.path,
        owner: { kind: 'local' },
        createdAt: project.created_at,
        recent: recent.get(project.id) ?? 0,
      }))
    const remote = remoteFinderProjects.map((project) => ({
      ...project,
      name: project.owner.kind === 'remote'
        ? projectName(project.id, project.owner.hostId) ?? project.name
        : project.name,
    }))
    return [...local, ...remote].sort((a, b) => b.recent - a.recent)
  }, [taskState, remoteFinderProjects, projectName])
  useEffect(() => {
    if (finderProjectPickerOpen !== 'task' || !connectedClient) return
    let active = true
    const state = localCatalog.current.taskState
    const paths = state?.projects.filter((project) =>
      !isProjectlessPath(project.path, state.projectlessRoot),
    ).map((project) => project.path) ?? []
    void discoverTaskDirectories(connectedClient, paths).then((directories) => {
      if (active && connectedClientRef.current === connectedClient)
        setTaskDirectories({ client: connectedClient, paths: directories })
    }).catch(() => {
      if (active && connectedClientRef.current === connectedClient)
        setFinderProjectError('Could not discover folders for a new task.')
    })
    return () => { active = false }
  }, [finderProjectPickerOpen, connectedClient])
  const taskProjects = useMemo<FinderProject[]>(() => {
    if (finderProjectPickerOpen !== 'task') return []
    const knownPaths = new Set(taskState?.projects.map((project) => project.path))
    const temporary = (taskState?.projects ?? []).filter((project) =>
      project.temporary && project.kind !== 'friends' &&
      !isProjectlessPath(project.path, taskState?.projectlessRoot),
    )
    const discovered = taskDirectories?.client === connectedClient ? taskDirectories?.paths ?? [] : []
    return [
      { id: 'projectless', name: 'No project', path: '', owner: { kind: 'local' }, recent: 0, taskTarget: 'projectless' },
      ...finderProjects,
      ...temporary.map((project): FinderProject => ({ ...project, name: projectName(project.id) ?? project.name, owner: { kind: 'local' }, recent: 0 })),
      ...discovered.filter((path) => !knownPaths.has(path)).map((path): FinderProject => ({
        id: path, name: path.split(/[\\/]/).filter(Boolean).at(-1) ?? path, path,
        owner: { kind: 'local' }, recent: 0, taskTarget: 'directory',
      })),
    ]
  }, [finderProjectPickerOpen, finderProjects, projectName, connectedClient, taskDirectories, taskState?.projects, taskState?.projectlessRoot])
  const ordinaryProjects = useMemo(
    () => focusedProject
      ? allOrdinaryProjects.filter((project) => project.id === focusedProject.id)
      : allOrdinaryProjects,
    [allOrdinaryProjects, focusedProject?.id],
  )
  const inFocusedProject = (task: AgentSession) =>
    !focusedProject || task.project_id === focusedProject.id
  const visibleDrafts = Object.values(draftTasks).filter(inFocusedProject)
  const taskHistory = useMemo(() => createDesktopNavigationHistory(), [])
  const localMembers = useMemo(() => sidebarRoster(localRoster.roster,
    taskState?.sessions ?? [], dismissedEmployees), [localRoster.roster, taskState?.sessions, dismissedEmployees])
  const remoteMembers = useMemo(() => {
    const rosters = new Map<string, ReturnType<typeof sidebarRoster>>()
    for (const host of chatHosts) {
      if (!remoteWorkspace || !ownsChatHost(remoteWorkspace.remotes, host)) continue
      const catalog = remoteWorkspace.remotes.state.hosts[host.hostId]?.catalog
      if (catalog && 'type' in catalog && catalog.type === 'taskState')
        rosters.set(host.hostId, sidebarRoster(host.chats.state.roster, catalog.sessions as AgentSession[], dismissedEmployees, host.hostId))
    }
    return rosters
  }, [chatHosts, remoteWorkspace, allRemoteRows, dismissedEmployees])
  const finished = useMemo(() => finishedGroups([localMembers.rows, ...Array.from(remoteMembers.values(), roster => roster.rows)]),
    [localMembers, remoteMembers])
  const [expandedFinished, setExpandedFinished] = useState<EmployeeGroup[]>([])
  useEffect(() => {
    setExpandedFinished(previous => previous.every(group => finished.includes(group))
      ? previous : previous.filter(group => finished.includes(group)))
  }, [finished])
  const rosterFolds = new Set([...collapsedGroups, ...finished.filter(group => !expandedFinished.includes(group))])
  const managedRemoteIds = useMemo(() => remoteChatIds(chatHosts), [chatHosts])
  const remoteRosterIds = useMemo(() => {
    const ids = new Set(managedRemoteIds)
    for (const [hostId, roster] of remoteMembers)
      for (const id of roster.managed) ids.add(JSON.stringify([hostId, id]))
    return ids
  }, [managedRemoteIds, remoteMembers])
  const openingChat = useRef<WakuClient | null>(null)
  bossRotation.current = (client, from, to, host) => {
    if (host ? !remoteWorkspace || !ownsChatHost(remoteWorkspace.remotes, host)
      : connectedClientRef.current !== client) return
    const roster = host?.chats ?? chats
    const project = roster.state.members[to]?.identity.id
    const current = () => roster.state.members[to]?.role === 'boss' && (host
      ? !!remoteWorkspace && workspaceCatalogs.current === remoteWorkspace.catalogs &&
        ownsChatHost(remoteWorkspace.remotes, host)
      : connectedClientRef.current === client)
    if (project && host) {
      void remoteWorkspace?.catalogs.followUps.watchReady(host.hostId, host.identity, to)
        .then(queue => queue?.rotateBoss(from, to, project, current))
    } else if (project) followUps$.rotateBoss(from, to, project, current)
    const store = host ? remoteDraftStore(host.identity) : drafts$
    taskHistory.rotateBoss(host
      ? { kind: 'remote', id: from, hostId: host.hostId, identity: host.identity }
      : { kind: 'task', id: from }, to)
    if (store.drafts[from]?.draft.annotations?.length || store.drafts[to]?.draft.annotations?.length) {
      const selection = remoteWorkspace?.catalogs.selection
      const remote = host && selection?.state.hostId === host.hostId ? selection : null
      const remoteHost = host && remoteWorkspace?.catalogs.hosts[host.hostId]
      const catalog = remoteHost?.catalog
      const retired = !host ? taskState?.sessions.find(task => task.id === from)
        : catalog && 'type' in catalog ? catalog.sessions.find(task => task.id === from) : null
      const author = (host?.chats ?? chats).state.members[to]?.identity.name
      store.rotateBossDraft(from, to, bossAnnotationHistory(
        from, author, retired,
        host ? remote?.transcript.data : transcript$.data,
        host ? remote?.live.live?.session : live$.live?.session,
        remote?.landingTranscript.data,
      ))
    } else store.rotateBossDraft(from, to)
    const selected = host ? remoteSelected === JSON.stringify([host.hostId, from])
      : !remoteSelected && selectedTaskId === from
    if (selected && !selectedTerminalId && !projectFile && !githubPageOpen && !draftTask &&
      openingChat.current !== client) void visitManagedChat('boss', host)
  }
  async function visitManagedChat(role: ChatRole, host?: RemoteChatHost, reset?: ChatReset) {
    const client = host?.client ?? connectedClient
    if (!client || !taskState || openingChat.current === client) return
    const visit = ++navigationVersion.current
    const current = () => navigationVersion.current === visit && (host
      ? !!remoteWorkspace && workspaceCatalogs.current === remoteWorkspace.catalogs &&
        ownsChatHost(remoteWorkspace.remotes, host)
      : connectedClientRef.current === client && chats.state.rows.some(row => row.role === role))
    const cleared = () => {
      if (reset && role === 'boss') setTaskToast(({ version }) => ({
        message: desktopText(desktopPreferences.locale, 'boss.cleared'), version: version + 1, archive: false,
      }))
    }
    openingChat.current = client
    try {
      const source = remoteRow?.task ?? selectedTaskRef.current ?? {
        provider: 'codex' as const, model: null, runtime_mode: accessPreferences(selectionScope).initial(''),
      }
      if (host) {
        if (!remoteWorkspace || !current()) return
        const target = await openRemoteChat(remoteWorkspace.remotes, host, role, source, current, reset)
        if (!target || !current()) return
        const opened = await openRemoteTask(target)
        if (opened) cleared()
        return opened
      }
      const result = await openManagedChat(client, role, source, current, reset)
      if (!result || !current()) return
      const { session } = result
      setTaskState(state => state && ({
        ...state,
        sessions: mergeChat(state.sessions, session),
      }))
      setFocusedProjectId(null)
      setSearchLanding(null)
      setSelectedTaskId(session.id)
      cleared()
      chats.refresh()
      refreshWorkspace.current?.()
      return true as const
    } catch (cause) {
      if (current()) setWorkspaceError(cause instanceof Error ? cause.message : 'Could not open the chat.')
    } finally {
      if (openingChat.current === client) openingChat.current = null
    }
  }
  const [rushed, setRushed] = useState(() => new Set<string>())
  const rushRequests = useRef(new Map<string, object>())
  useEffect(() => {
    if (!connectedClient) return
    // Stop may arrive while the catalog lookup or settings write is pending.
    const unbind = registerRecoveryStop(connectedClient, id => {
      rushRequests.current.delete(id)
      return false
    })
    const unsubscribe = connectedClient.subscribeConnectionState(state => {
      if (state !== 'connected') rushRequests.current.clear()
    })
    return () => {
      unbind()
      unsubscribe()
      rushRequests.current.clear()
    }
  }, [connectedClient])
  function toggleRush(task: AgentSession) {
    const next = new Set(rushed)
    rushRequests.current.delete(task.id)
    if (!next.delete(task.id)) {
      next.add(task.id)
      setGroupCollapsed('rushed', false)
      const client = connectedClient
      if (client?.connected) {
        const token = {}
        rushRequests.current.set(task.id, token)
        const current = () => client === connectedClientRef.current && rushRequests.current.get(task.id) === token
        const runtimeId = live$.taskId === task.id ? live$.runtimeId : null
        const turnId = live$.live?.session.turns.at(-1)?.id
        void promoteRush(client, task, current, runtimeId && turnId ? {
          runtimeId,
          turnId,
          current: () => live$.taskId === task.id && live$.runtimeId === runtimeId &&
            live$.live?.session.turns.at(-1)?.id === turnId,
          resume: async (session, check) => {
            const checkOwner = () => {
              check()
              if (client !== connectedClientRef.current) throw new Error('The daemon changed.')
            }
            checkOwner()
            await sendLocalComposerPrompt(client, session, continuePrompt, async () => {
              checkOwner()
              if (selectedTaskRef.current?.id === task.id) await live$.open(client, session)
            }, [], undefined, checkOwner, () => {}, true)
          },
        } : undefined).then(saved => {
          if (saved && client === connectedClientRef.current) refreshWorkspace.current?.()
        }).catch(() => {
          if (client === connectedClientRef.current) {
            refreshWorkspace.current?.()
            pushNotice('Could not finish applying Rush. Check the task before continuing.')
          }
        }).finally(() => {
          if (current()) rushRequests.current.delete(task.id)
        })
      }
    }
    setRushed(next)
  }
  const { priority, regular } = useMemo(() => partitionRush(
    (taskState?.sessions ?? []).filter(task => !managedIds.has(task.id) && !localMembers.managed.has(task.id) &&
      sidebarTaskVisible(task) && inFocusedProject(task) && !draftTasks[task.id]),
    rushed, sidebarOrdering,
  ), [taskState, managedIds, localMembers, focusedProject?.id, draftTasks, rushed, sidebarOrdering])
  const tasksByProject = useMemo(() => {
    const grouped = new Map<string, TaskState['sessions']>()
    for (const session of regular) {
      const tasks = grouped.get(session.project_id) ?? []
      tasks.push(session)
      grouped.set(session.project_id, tasks)
    }
    for (const tasks of grouped.values()) {
      tasks.sort(
        (left, right) =>
          sidebarTaskTimestamp(right, sidebarOrdering) -
          sidebarTaskTimestamp(left, sidebarOrdering),
      )
    }
    return grouped
  }, [regular, sidebarOrdering])
  const projectlessTasks = projectlessProjects
    .flatMap((project) => tasksByProject.get(project.id) ?? [])
    .sort(
      (a, b) => sidebarTaskTimestamp(b, sidebarOrdering) - sidebarTaskTimestamp(a, sidebarOrdering),
    )
  const projectlessDrafts = visibleDrafts.filter((draft) =>
    projectlessProjects.some((project) => project.id === draft.project_id),
  )
  const isDormant = (task: AgentSession) =>
    sidebarTaskDormant(task, Math.floor(sidebarNow / 1000), desktopPreferences.dormantAfterDays)
  const allDormantTasks = regular
    .filter(task => task.pinned_at == null && isDormant(task))
    .sort(
      (left, right) =>
        sidebarTaskTimestamp(right, sidebarOrdering) - sidebarTaskTimestamp(left, sidebarOrdering),
    )
  const allPinnedTasks = regular
    .filter(task => task.pinned_at != null)
    .sort((left, right) => sidebarTaskTimestamp(right) - sidebarTaskTimestamp(left))
  const pinnedFold = sidebarOlderTasks(
    allPinnedTasks,
    sidebarOrdering,
    Math.floor(sidebarNow / 1000),
    olderExpanded.pinned,
    5,
  )
  const dormantFold = sidebarOlderTasks(
    allDormantTasks,
    sidebarOrdering,
    Math.floor(sidebarNow / 1000),
    olderExpanded.dormant,
    20,
  )
  const orderRelated = (tasks: readonly AgentSession[]) =>
    sidebarOrderRelated(tasks, desktopPreferences.sidebarGroupRelatedTasks)
  const dateTasks = regular
    .filter(task => task.pinned_at == null && !isDormant(task))
    .sort(
      (left, right) =>
        sidebarTaskTimestamp(right, sidebarOrdering) - sidebarTaskTimestamp(left, sidebarOrdering),
    )
  const dateRootGroups = new Map<string, number>()
  if (desktopPreferences.sidebarGroupRelatedTasks) {
    for (const task of dateTasks) {
      const root = task.spawn_group_root ?? task.id
      const group = sidebarDateGroup(
        task,
        new Date(sidebarNow),
        desktopPreferences.sidebarDayStartHour,
      )
      dateRootGroups.set(root, Math.min(dateRootGroups.get(root) ?? group, group))
    }
  }
  const dateGroups = sidebarDateLabels.map((label, index) => ({
    label,
    tasks: orderRelated(
      dateTasks.filter(
        (task) =>
          (dateRootGroups.get(task.spawn_group_root ?? task.id) ??
            sidebarDateGroup(
              task,
              new Date(sidebarNow),
              desktopPreferences.sidebarDayStartHour,
            )) === index,
      ),
    ),
  }))

  const remoteRows = useMemo(() => focusedProject ? [] : allRemoteRows, [focusedProject, allRemoteRows])
  const switchRemotes = useRemoteTaskSwitch(remoteWorkspace, allRemoteRows)
  const switchTasks = useMemo(() => [
    ...(taskState?.sessions ?? []), ...switchRemotes.tasks,
  ], [taskState?.sessions, switchRemotes.tasks])
  const switchTargets = useRef<typeof switchRemotes.targets>(new Map())
  const [remoteRushOwners, setRemoteRushOwners] = useState(() => new Map<string, object>())
  const remoteRushRequests = useRef(new Map<string, object>())
  const remoteRushed = useMemo(() => remoteRushIds(remoteRows, remoteRushOwners), [remoteRows, remoteRushOwners])
  function remoteRushFor(task: AgentSession, target: RemoteRushTarget, status: string | null) {
    const key = remoteRushKey(target)
    const enabled = remoteRushed.has(key)
    if (!remoteWorkspace || (status && !enabled) || managedRemoteIds.has(key)) return
    const workspace = remoteWorkspace
    const mounted = () => workspaceCatalogs.current === workspace.catalogs &&
      workspace.catalogs.identityFor(target.hostId) === target.identity
    return {
      label: desktopText(desktopPreferences.locale, 'rush.toggle'),
      enabled,
      toggle: () => {
        if (!mounted()) return
        remoteRushRequests.current.delete(key)
        setRemoteRushOwners(previous => {
          const next = new Map(previous)
          if (enabled) next.delete(key)
          else next.set(key, target.identity)
          return next
        })
        if (enabled) return
        setGroupCollapsed('rushed', false)
        const token = {}
        remoteRushRequests.current.set(key, token)
        const current = () => remoteRushRequests.current.get(key) === token
        void promoteRemoteRush(workspace, target, task, mounted, current).catch(() => {
          if (mounted() && current()) pushNotice('Could not finish applying Rush. Check the task before continuing.')
        }).finally(() => {
          if (current()) remoteRushRequests.current.delete(key)
        })
      },
    }
  }
  const allRemoteProjects = useMemo(
    () => sidebarGrouping === 'project' && remoteWorkspace && !focusedProject
      ? remoteProjectGroups(
          remoteRows.filter(({target}) => !remoteRosterIds.has(remoteRushKey(target)) && !remoteRushed.has(remoteRushKey(target))),
          remoteWorkspace.catalogs.hosts, sidebarOrdering, projectName,
        )
      : [],
    [sidebarGrouping, remoteWorkspace, focusedProject, remoteRows, sidebarOrdering, projectName, remoteRosterIds, remoteRushed],
  )
  const remoteProjects = useMemo(
    () => remoteProjectWindows(
      allRemoteProjects, Math.floor(sidebarNow / 1000), desktopPreferences.dormantAfterDays,
      desktopPreferences.sidebarGroupRelatedTasks, projectReveals,
    ),
    [allRemoteProjects, sidebarNow, desktopPreferences.dormantAfterDays,
      desktopPreferences.sidebarGroupRelatedTasks, projectReveals],
  )
  const remoteDates = useMemo(
    () => remoteDateGroups(remoteRows, sidebarNow, desktopPreferences.sidebarDayStartHour,
      desktopPreferences.dormantAfterDays, desktopPreferences.sidebarGroupRelatedTasks, remoteRosterIds, remoteRushed),
    [remoteRosterIds, remoteRushed, remoteRows, sidebarNow, desktopPreferences.sidebarDayStartHour,
      desktopPreferences.dormantAfterDays, desktopPreferences.sidebarGroupRelatedTasks],
  )
  const mergeDateRows = (key: string, tasks: AgentSession[]) =>
    (sidebarGrouping === 'date' || key === 'pinned') && !focusedProject && remoteWorkspace
      ? remoteDates.merge(key, tasks, sidebarOrdering)
      : tasks
  const mixedDates = sidebarGrouping === 'date' && !focusedProject && remoteRows.length > 0
  const displayedPinFold = !focusedProject && remoteRows.length > 0
    ? sidebarOlderTasks(mergeDateRows('pinned', allPinnedTasks), sidebarOrdering,
        Math.floor(sidebarNow / 1000), olderExpanded.pinned, 5)
    : pinnedFold
  const displayedDormantFold = mixedDates
    ? sidebarOlderTasks(mergeDateRows('dormant', allDormantTasks), sidebarOrdering,
        Math.floor(sidebarNow / 1000), olderExpanded.dormant, 20)
    : dormantFold
  const displayedRush = orderRelated(remoteDates.merge('rushed', priority, sidebarOrdering))
  const displayedPins = orderRelated(displayedPinFold.tasks)
  const displayedDormant = orderRelated(displayedDormantFold.tasks)
  const displayedDates = dateGroups.map((group, index) => ({
    ...group,
    tasks: mergeDateRows('date:' + index, group.tasks),
  }))

  function selectRemoteTask(target: Parameters<WorkspaceCatalogs['selection']['select']>[0], messageId?: string) {
    void openRemoteTask(target, messageId)
  }

  function openRemoteTask(
    target: Parameters<WorkspaceCatalogs['selection']['select']>[0],
    messageId?: string,
    signal?: AbortSignal,
  ) {
    if (!remoteWorkspace) return Promise.resolve(false)
    const { catalogs } = remoteWorkspace
    const { selection } = catalogs
    const host = chatHosts.find(row => row.hostId === target.hostId && row.identity === target.identity)
    const catalog = catalogs.hosts[target.hostId]?.catalog
    const sessions = catalog && 'type' in catalog ? catalog.sessions : []
    const child = sessions.find(row => row.id === target.sessionId && row.side_chat_of)
    let side: SideChatTab | undefined
    if (child) {
      const parent = sessions.find(row => row.id === child.side_chat_of)
      if (!parent || parent.archived_at != null || parent.side_chat_of || !ownsSideChat(parent, child) ||
        remoteWorkspace.remotes.identityFor(target.hostId) !== target.identity) return Promise.resolve(false)
      const daemon = remoteFinderEditorOwner(target.identity)
      const boss = host && bossPanelOwner(host.chats.state.panels, parent.id, host.rows, sessions)
      const scope = boss?.scope ?? 'remote:' + daemon + ':' + JSON.stringify([target.hostId, parent.id])
      side = sideChatTab(scope, daemon, parent, child, sideLabel, true, messageId)
      target = remoteTaskVisit(target.hostId, target.identity, parent)
      messageId = undefined
    }
    const employee = !side && host && ownsChatHost(remoteWorkspace.remotes, host) && catalog && 'type' in catalog
      ? employeePanelTarget(desktopPreferences.employeeChatsInBossPanel, host.chats.state.panels, host.rows,
          catalog.sessions, target.sessionId, host.chats.state.recipients[target.sessionId]?.identity.name, messageId)
      : undefined
    if (employee) {
      target = { hostId: target.hostId, identity: target.identity, projectId: employee.projectId, sessionId: employee.bossId }
      messageId = undefined
    }
    const version = ++navigationVersion.current
    const current = () => !signal?.aborted && version === navigationVersion.current && workspaceCatalogs.current === catalogs
    if (side && current() && !githubPageOpen && !projectFile && panelScope === side.scope && remoteSession === side.parent.id) {
      revealEmployee(side)
      return Promise.resolve(true)
    }
    if (employee && current() && !githubPageOpen && !projectFile && panelScope === employee.tab.scope && remoteSession === employee.bossId) {
      revealEmployee(employee.tab)
      return Promise.resolve(true)
    }
    return selection.select(target, messageId, current).then((opened) => {
      if (!opened || !current() || selection.state.hostId !== target.hostId ||
        selection.state.sessionId !== target.sessionId) return false
      if (side) {
        if (remoteWorkspace.remotes.identityFor(target.hostId) !== target.identity) return false
        revealEmployee(side)
      }
      if (employee) {
        if (!host || host.chats.state.panels?.scope !== employee.tab.scope ||
          !ownsChatHost(remoteWorkspace.remotes, host)) return false
        revealEmployee(employee.tab)
      }
      setGithubPage(null)
      setBatch(emptySelection)
      setSelectedTerminalId(null)
      setSelectedTask(null)
      setWorkspaceError(null)
      return true
    }).catch((cause) => {
      if (current()) setWorkspaceError(
        target.archive && cause instanceof Error ? cause.message : 'Could not connect to this remote task.',
      )
      return false
    })
  }

  function renderDateRow(task: AgentSession, index: number, tasks: AgentSession[]) {
    const row = remoteDates.targets.get(task.id)
    return row && remoteWorkspace ? (
      <RemoteDateRow
        rushFor={remoteRushFor}
        key={task.id}
        catalogs={remoteWorkspace.catalogs}
        row={row}
        projectLabel={projectName(row.target.projectId, row.target.hostId)}
        now={sidebarNow}
        days={desktopPreferences.dormantAfterDays}
        onArchive={archive.working ? undefined : archiveRemoteTask}
        onSweep={archive.working ? undefined : sweepRemoteTask}
        onMoveToWorktree={movingWorktree ? undefined : (task, owner) => void moveTasksToWorktrees([task], owner)}
        onReclaim={openReclaimSpace}
        showDraft={desktopPreferences.sidebarComposerDrafts}
        draftColor={desktopPreferences.sidebarDraftPreviewColor}
        showPullRequests={desktopPreferences.sidebarPullRequests}
        onSelect={selectRemoteTask}
      />
    ) : renderSidebarTask(task, index, tasks, false)
  }

  function setGroupCollapsed(group: string, collapsed: boolean) {
    setCollapsedGroups((current) => {
      if (current.has(group) === collapsed) return current
      const next = new Set(current)
      if (collapsed) next.add(group)
      else next.delete(group)
      writeSidebarFolds(desktopPreferencesOwner, [...next])
      return next
    })
    if (collapsed) {
      if (group === 'pinned' || group === 'dormant')
        setOlderExpanded((current) => ({ ...current, [group]: false }))
      const key = group.startsWith('project:') ? group.slice(8) : group
      if (group.startsWith('project:') || group.startsWith('remote:') || group === 'projectless')
        setProjectReveals((current) => {
          const next = { ...current }
          delete next[key]
          return next
        })
    }
  }

  function projectRows(key: string, tasks: readonly AgentSession[]) {
    return sidebarProjectWindow(
      tasks.filter(task => !draftTasks[task.id]), Math.floor(sidebarNow / 1000),
      desktopPreferences.dormantAfterDays, desktopPreferences.sidebarGroupRelatedTasks,
      projectReveals[key],
    )
  }

  const projectlessGroup = projectRows('projectless', projectlessTasks)

  function renderProjectFold(key: string, next: 'live' | 'dormant' | null) {
    if (!next) return null
    return (
      <button
        type="button"
        className={styles.foldButton}
        onClick={() => setProjectReveals(current => revealNextProjectPage(current, key, next))}
      >
        {desktopText(desktopPreferences.locale, next === 'live' ? 'sidebar.show_more' : 'sidebar.show_dormant')}
      </button>
    )
  }

  useEffect(() => {
    if (!olderExpanded.pinned && !olderExpanded.dormant) return
    let timer: ReturnType<typeof setTimeout>
    const reset = () => {
      clearTimeout(timer)
      timer = setTimeout(() => setOlderExpanded({ pinned: false, dormant: false }), 15 * 60 * 1000)
    }
    reset()
    const events = ['pointerdown', 'pointermove', 'wheel', 'keydown'] as const
    for (const event of events) document.addEventListener(event, reset, { passive: true })
    return () => {
      clearTimeout(timer)
      for (const event of events) document.removeEventListener(event, reset)
    }
  }, [olderExpanded])

  useEffect(() => {
    const id = remoteSelected ?? selectedTaskId
    if (!id) {
      revealedSelection.current = null
      return
    }
    const isRushed = remoteSelected ? remoteRushed.has(id) : rushed.has(id)
    const selection = JSON.stringify([sidebarGrouping, remoteSelected, selectedTaskId, isRushed])
    if (revealedSelection.current === selection) return
    revealedSelection.current = null
    const remote = remoteSelected ? remoteDates.targets.get(remoteSelected) : undefined
    if (remoteSelected && !remote) return
    if (!remote && draftTasks[id]) return
    const selected = remote ? remote.task as AgentSession : taskState?.sessions.find(task => task.id === id)
    if (!selected || !sidebarTaskVisible(selected)) return
    if (isRushed) {
      revealedSelection.current = selection
      setGroupCollapsed('rushed', false)
      return
    }
    if (selected.pinned_at != null || sidebarGrouping === 'date') {
      revealedSelection.current = selection
      const group = selected.pinned_at != null ? 'pinned' : isDormant(selected) ? 'dormant' : null
      if (!group) {
        const index = displayedDates.findIndex(date => date.tasks.some(task => task.id === id))
        if (index >= 0) setGroupCollapsed('date:' + index, false)
        return
      }
      setGroupCollapsed(group, false)
      const displayed = group === 'pinned' ? displayedPins : displayedDormant
      if (!displayed.some(task => task.id === id))
        setOlderExpanded(current => ({ ...current, [group]: true }))
      return
    }
    if (remote) {
      const group = remoteProjects.find(item => item.hostId === remote.target.hostId &&
        item.projectId === remote.target.projectId)
      if (!group) return
      revealedSelection.current = selection
      setGroupCollapsed(group.key, false)
      setProjectReveals(current => group.revealSelection(current, group.key, selected.id))
      return
    }
    const projectless = projectlessProjects.some(project => project.id === selected.project_id)
    if (!projectless && !ordinaryProjects.some(project => project.id === selected.project_id)) return
    revealedSelection.current = selection
    const key = projectless ? 'projectless' : selected.project_id
    const group = projectless ? projectlessGroup : projectRows(key, tasksByProject.get(key) ?? [])
    setGroupCollapsed(projectless ? key : 'project:' + key, false)
    setProjectReveals(current => group.revealSelection(current, key, id))
  }, [
    remoteSelected, remoteDates, remoteProjects, selectedTaskId, sidebarGrouping, taskState,
    draftTasks, projectlessProjects, ordinaryProjects, projectlessTasks, tasksByProject,
    sidebarNow, desktopPreferences.dormantAfterDays,
  ])

  const showProjectChats = phase === 'connected' && !focusedProject
  const showRemoteProjects = !!remoteWorkspace && !focusedProject
  const projectGroups = useMemo(() => {
    if (sidebarGrouping !== 'project') return []
    return sidebarProjectGroups(
      ordinaryProjects,
      sidebarProjectOrder,
      (id) => {
        const latest = tasksByProject.get(id)?.find(
          task => task.pinned_at == null && !draftTasks[task.id],
        )
        return latest ? sidebarTaskTimestamp(latest, sidebarOrdering) : 0
      },
      showProjectChats,
      showRemoteProjects,
    )
  }, [
    sidebarGrouping, ordinaryProjects, sidebarProjectOrder, tasksByProject, draftTasks,
    sidebarOrdering, showProjectChats, showRemoteProjects,
  ])

  function visibleSidebarIds(shortcuts = false) {
    const visibleIds =
      sidebarGrouping === 'date'
        ? [
            ...(collapsedGroups.has('rushed') ? [] : displayedRush.map(task => task.id)),
            ...(collapsedGroups.has('pinned') ? [] : displayedPins.map((task) => task.id)),
            ...visibleDrafts.map((task) => task.id),
            ...displayedDates.flatMap((group, index) =>
              collapsedGroups.has(`date:${index}`) ? [] : group.tasks.map((task) => task.id),
            ),
            ...(!dormantCollapsed ? displayedDormant.map((task) => task.id) : []),
          ]
        : [
            ...(collapsedGroups.has('rushed') ? [] : displayedRush.map(task => task.id)),
            ...(collapsedGroups.has('pinned') ? [] : displayedPins.map((task) => task.id)),
            ...projectGroups.flatMap((project) => {
              if (project === 'remote')
                return shortcuts
                  ? visibleRemoteProjects(remoteProjects, collapsedGroups).map(({ target }) =>
                      JSON.stringify([target.hostId, target.sessionId]),
                    )
                  : []
              if (project === 'chats')
                return collapsedGroups.has('projectless')
                  ? []
                  : [...projectlessDrafts, ...projectlessGroup.tasks].map(task => task.id)
              if (collapsedGroups.has(`project:${project.id}`)) return []
              return [
                ...visibleDrafts.filter(draft => draft.project_id === project.id),
                ...projectRows(project.id, tasksByProject.get(project.id) ?? []).tasks,
              ].map(task => task.id)
            }),
          ]
    if (!focusedProject && (!desktopPreferences.sidebarEmployeeGroups || !rosterFolds.has('planning'))) {
      const plans = localMembers.rows.filter(row => row.group === 'planning').map(row => row.id)
      if (shortcuts) for (const [hostId, roster] of remoteMembers)
        for (const row of roster.rows) {
          const key = JSON.stringify([hostId, row.id])
          if (row.group === 'planning' && remoteDates.targets.has(key)) plans.push(key)
        }
      visibleIds.unshift(...plans)
    }
    return shortcuts ? visibleIds : visibleIds.filter((id) => !remoteDates.targets.has(id))
  }

  const batchTasks = batch.ids.size
    ? selectedSidebarTasks(batch.ids, visibleSidebarIds(), taskState?.sessions ?? [])
    : []
  const batchDormancy = sidebarDormancyTargets(batchTasks, isDormant, archivableTask)
  const batchPinned = batchTasks.every((task) => task.pinned_at != null)
  const batchPending = batchTasks.some((task) => pendingPins.has(task.id))

  useEffect(() => {
    if (!batch.ids.size) return
    const clear = (event: Event) => {
      if ((event.target as Element | null)?.closest?.('[role="menu"]')) return
      if (event.type === 'keydown') {
        const key = event as KeyboardEvent
        if (key.key !== 'Escape' || key.metaKey || key.shiftKey || key.altKey || key.ctrlKey) return
        event.preventDefault()
        event.stopPropagation()
      } else {
        const click = event as PointerEvent
        if (click.button === 2) {
          const row = (click.target as Element | null)?.closest?.('[data-sidebar-row-pressed]')
          if (!row || row.getAttribute('data-sidebar-row-pressed') === 'true') return
        } else if (click.button !== 0 || click.metaKey) return
      }
      setBatch(emptySelection)
    }
    document.addEventListener('pointerdown', clear, true)
    document.addEventListener('keydown', clear, true)
    return () => {
      document.removeEventListener('pointerdown', clear, true)
      document.removeEventListener('keydown', clear, true)
    }
  }, [batch.ids.size])

  const selectedTask =
    draftTask?.id === selectedTaskId
      ? draftTask
      : activeTaskId ? catalogTask : undefined
  const transcriptTask = inspectedTask ?? selectedTask
  const transcriptTaskRef = useRef(transcriptTask)
  transcriptTaskRef.current = transcriptTask
  const forkRecovery = useForkRecovery(
    daemonScope ? JSON.stringify([terminalCloseScope, daemonScope]) : null,
    selectedTask?.id ?? null,
    Boolean(selectedTask?.incognito),
  )
  const viewedTask =
    !selectedTerminalId && !draftTask && selectedTask && (sidebarTaskVisible(selectedTask) || managedIds.has(selectedTask.id))
      ? selectedTask
      : null
  const remoteRow = remoteSelected && !selectedTerminalId ? remoteDates.targets.get(remoteSelected) : undefined
  const selectedChatHost = remoteRow && chatHosts.find(host => host.hostId === remoteRow.target.hostId &&
    host.identity === remoteRow.target.identity && host.client === remoteWorkspace?.remotes.clientFor(host.hostId))
  const remoteCounsel = selectedChatHost?.rows.find(row => row.role === 'counsel')
  const activeRemoteDraft = !selectedTerminalId && remoteDraftFinder && remoteSelected ===
    JSON.stringify([remoteDraftFinder.hostId, 'new', remoteDraftFinder.projectId]) ? remoteDraftFinder : null
  const settingsChatHost = selectedChatHost ?? (daemonSettings && activeRemoteDraft && remoteWorkspace
    ? chatHosts.find(host => host.hostId === activeRemoteDraft.hostId &&
      host.client === activeRemoteDraft.client && ownsChatHost(remoteWorkspace.remotes, host))
    : undefined)
  const remoteFinderHostId = remoteRow?.target.hostId ?? activeRemoteDraft?.hostId
  const remoteFinderHost = remoteFinderHostId ? remoteWorkspace?.remotes.state.hosts[remoteFinderHostId] : undefined
  const remoteFinderCatalog = remoteFinderHost?.catalog
  const remoteFinderClient = remoteRow && remoteWorkspace
    ? remoteWorkspace.remotes.clientFor(remoteRow.target.hostId) : activeRemoteDraft?.client
  const findTask = remoteSelected ? remoteRow?.task : viewedTask
  const findClient = remoteSelected ? remoteFinderClient : connectedClient
  // Inspection supports transcript search without granting the Git shortcuts
  // below a working directory or client for the archived task.
  const inspection = remoteSelected && !selectedTerminalId
    ? remoteWorkspace?.catalogs.selection.inspection : null
  const transcriptClient = inspection ? inspection.client : findClient
  const findKey = inspection ? remoteSelected
    : inspectedTask && !selectedTerminalId ? `inspection:${inspectedTask.id}`
    : findTask ? remoteSelected ?? `local:${findTask.id}` : null
  const transcriptFindOwner = useMemo(
    () => findKey && transcriptClient ? { task: findKey, client: transcriptClient } : null,
    [findKey, transcriptClient, findTask?.incognito, remoteRow?.target.identity, inspection?.identity],
  )
  const transcriptFindOpen = transcriptFind !== null && transcriptFind.owner === transcriptFindOwner
  // Never send a previous task's query to another daemon.
  const lastFind = useMemo(() => ({ query: '' }), [transcriptFindOwner])
  function closeTranscriptFind() {
    if (transcriptFindOpen && transcriptFindInput.current)
      lastFind.query = transcriptFindInput.current.value
    setTranscriptFind(null)
    if (transcriptFindOpen) transcriptFind.previousFocus?.focus()
  }
  const remoteTaskFileScope = remoteRow && remoteFinderCatalog && 'type' in remoteFinderCatalog
    ? remoteFileScope(remoteRow.task as AgentSession, remoteFinderCatalog.projects) : activeRemoteDraft?.scope
  const remoteFinderVisit = remoteRow && remoteFinderClient && remoteWorkspace
    ? remoteWorkspace.catalogs.selection.captureVisit(
        remoteRow.target.hostId, remoteRow.target.sessionId, remoteFinderClient,
      )
    : null
  const remoteFinderCurrentVisit = () => activeRemoteDraft ? activeRemoteDraft.current() : Boolean(remoteRow && remoteWorkspace && remoteTaskFileScope &&
    remoteFinderClient && remoteFinderVisit && remoteFinderCurrent(remoteWorkspace,
      remoteRow.target.hostId, remoteRow.target.sessionId, remoteRow.target.identity,
      remoteFinderClient, remoteTaskFileScope.key, remoteFinderVisit))
  function openTranscriptFile(file: TranscriptFileLink) {
    const { target, standalone } = file
    if (remoteSelected) {
      openRemoteWorkspaceFile(target, standalone ? target.root : undefined)
      return
    }
    if (!selectedTask || !connectedClient || connectedClientRef.current !== connectedClient ||
        selectedTaskRef.current?.id !== selectedTask.id) return
    if (standalone) workspaceTreeState(daemonIdentity, selectedTask.id, target.root).setVisible(false)
    setFileToOpen({
      id: crypto.randomUUID(), taskId: selectedTask.id, cwd: target.root,
      daemon: daemonIdentity, standalone, target,
    })
    openFilesPanel(panelScope, standalone ? undefined : 'link')
  }
  function openRemoteWorkspaceFile(target: GitFileTarget, standaloneRoot?: string, finder = false) {
    if (!remoteFinderClient || !remoteTaskFileScope || !remoteFinderCurrentVisit()) return
    const owner = remoteRow?.target ?? (activeRemoteDraft && {
      hostId: activeRemoteDraft.hostId,
      sessionId: activeRemoteDraft.task.id,
      identity: activeRemoteDraft.identity,
    })
    if (!owner) return
    const standalone = !!standaloneRoot || !!activeRemoteDraft || remoteTaskFileScope.baseRef !== undefined
    const cwd = standaloneRoot ?? remoteTaskFileScope.cwd
    if (standalone && target.source === 'worktree')
      workspaceTreeState(remoteFinderEditorOwner(owner.identity), owner.sessionId, cwd).setVisible(false)
    setRemoteFileRequest({
      id: crypto.randomUUID(),
      hostId: owner.hostId,
      sessionId: owner.sessionId,
      identity: owner.identity,
      client: remoteFinderClient,
      cwd,
      scope: remoteTaskFileScope.key,
      planned: remoteTaskFileScope.baseRef !== undefined,
      standalone,
      draftProjectId: activeRemoteDraft?.projectId,
      privateTask: !!(remoteRow?.task ?? activeRemoteDraft?.task)?.incognito,
      target,
      finder,
      current: remoteFinderCurrentVisit,
    })
    setRemoteFinderOpen(false)
    openFilesPanel(panelScope, standaloneRoot || activeRemoteDraft || remoteTaskFileScope.baseRef !== undefined ? undefined : finder ? 'finder' : 'link')
  }
  useEffect(() => {
    setRemoteFinderOpen(false)
    setRemoteFileRequest(null)
  }, [remoteSelected])
  useEffect(() => {
    if (remoteFinderOpen && !remoteFinderCurrentVisit()) setRemoteFinderOpen(false)
    if (remoteFileRequest && !remoteFileRequest.current()) setRemoteFileRequest(null)
  }, [
    remoteFinderOpen, remoteFileRequest, remoteFinderClient,
    remoteFinderHost?.phase, remoteRow?.target.identity, remoteTaskFileScope?.key, activeRemoteDraft,
  ])
  const paletteRemoteScope = useRemoteTreeScope(
    remoteWorkspace?.remotes ?? null, remoteRow?.target.hostId ?? null, remoteRow?.target.identity ?? null,
  )
  const paletteRemoteTarget = remoteRow && remoteWorkspace && !remoteRow.status
    ? remoteGitTarget(remoteRow.target.hostId, remoteRow.task as AgentSession,
      remoteWorkspace.catalogs.hosts[remoteRow.target.hostId]?.catalog?.projects ?? [])
    : null
  const paletteRemoteOwner = useRemoteGitOwner(
    paletteRemoteTarget ? JSON.stringify([paletteRemoteTarget.daemon, paletteRemoteTarget.cwd]) : null,
    paletteRemoteScope,
  )
  const ambientGitRef = useRef<string | null>(null)
  async function changeModelSettings(
    client: WakuClient,
    task: AgentSession,
    patch: Partial<AgentSession>,
    previous = task,
  ) {
    const next = { ...task, ...patch }
    if (draftTask?.id === task.id) {
      if (preparedDrafts.current.has(task.id))
        throw new Error('The task has already started.')
      setDraftTask((current) => (current?.id === task.id ? { ...current, ...patch } : current))
      if (patch.environment !== undefined) return
    } else {
      await saveModelSettings(client, next, previous)
      refreshWorkspace.current?.()
    }
    defaults.remember(browserComposerPreferenceStorage(), desktopPreferencesOwner, next)
  }
  const [promptTemplateBody, setPromptTemplateBody] = useState<string | null>(null)
  const [recentPrompts, setRecentPrompts] = useState<ComposerDraft[]>([])
  useEffect(() => {
    if (daemonConfig.kind !== 'unconfigured') return
    try {
      setRecentPrompts(readRecentPrompts(localStorage, desktopPreferencesOwner))
    } catch {}
  }, [daemonConfig.kind])
  const lastSubmittedPrompt = useRef<{ client: WakuClient; text: string } | null>(null)
  function openSavePromptTemplate() {
    const selected = selectedTaskRef.current
    const composer = localPrompt.current
    if (!selected || !composer || composer.taskId !== selected.id ||
        composer.client !== connectedClientRef.current || remoteSelected) return
    const last = lastSubmittedPrompt.current
    const text = composer.read().trim() ||
      (!selected.incognito && last?.client === composer.client ? last?.text : '')
    if (!text) {
      setWorkspaceError('There is no prompt to save.')
      return
    }
    setPromptTemplateBody(text)
  }

  const composerKeys = useMemo(composerRouting, [])
  const panelPrompt = useRef<ComposerPromptHandle | null>(null)
  const localPrompt = useRef<ComposerPromptHandle | null>(null)
  const remotePrompt = useRef<ComposerPromptHandle | null>(null)
  const remoteHistoryTarget = remoteRow?.target
  const historyDraft = remoteSelected && remoteDraftFinder?.current() ? remoteDraftFinder : null
  const historyHost = remoteHistoryTarget?.hostId ?? historyDraft?.hostId
  const historyIdentity = remoteHistoryTarget?.identity ?? historyDraft?.identity
  const remoteHistoryPrivate = remoteRow?.task.incognito ?? historyDraft?.task.incognito
  const historyClient = historyHost ? remoteWorkspace?.catalogs.clientFor(historyHost) : null
  const [remoteHistory, setRemoteHistory] = useState<{
    identity: object
    client: WakuClient
    scope: string
    rows: ComposerDraft[]
  } | null>(null)
  useEffect(() => {
    if (!remoteWorkspace || !historyHost || !historyIdentity || !historyClient) return
    let active = true
    void remoteWorkspace.remotes.terminalScopeFor(historyHost, historyIdentity).then((transport) => {
      if (!active || !transport) return
      const scope = JSON.stringify(['remote', transport])
      setRemoteHistory({
        identity: historyIdentity, client: historyClient, scope,
        rows: readRecentPrompts(localStorage, scope),
      })
    }).catch(() => {})
    return () => { active = false }
  }, [remoteWorkspace?.remotes, historyHost, historyIdentity, historyClient])
  const currentRemoteHistory = remoteHistory &&
    remoteHistory.identity === historyIdentity && remoteHistory.client === historyClient
    ? remoteHistory : null
  function recordLocalPrompt(draft: ComposerDraft) {
    if (!connectedClient || connectedClientRef.current !== connectedClient) return
    if (draft.text?.trim()) lastSubmittedPrompt.current = { client: connectedClient, text: draft.text.trim() }
    if (daemonConfig.kind !== 'unconfigured') return
    try {
      setRecentPrompts(recordRecentPrompt(localStorage, desktopPreferencesOwner, draft))
    } catch {
      setWorkspaceError('The prompt was sent. Could not save it in recent prompts.')
    }
  }
  function recordRemotePrompt(draft: ComposerDraft) {
    if (!remoteWorkspace || !historyHost || !historyIdentity || !historyClient) return
    const scope = currentRemoteHistory
      ? Promise.resolve(currentRemoteHistory.scope)
      : remoteWorkspace.remotes.terminalScopeFor(historyHost, historyIdentity).then((transport) =>
          transport ? JSON.stringify(['remote', transport]) : null,
        )
    void scope.then((key) => {
      if (!key) return
      const rows = recordRecentPrompt(localStorage, key, draft)
      setRemoteHistory((current) => current?.scope === key ? { ...current, rows } : current)
    }).catch(() => {
      if (remoteWorkspace.catalogs.clientFor(historyHost) === historyClient)
        setWorkspaceError('The prompt was sent. Could not save it in recent prompts.')
    })
  }
  function currentRemotePrompt() {
    const composer = remotePrompt.current
    if (!composer || !remoteSelected || selectedTerminalId) return
    if (activeRemoteDraft) {
      if (activeRemoteDraft.current() && activeRemoteDraft.client === composer.client &&
          activeRemoteDraft.task.id === composer.taskId) return composer
      return
    }
    const target = remoteHistoryTarget
    if (!target || remoteRow?.status || !remoteWorkspace ||
        remoteWorkspace.catalogs.identityFor(target.hostId) !== target.identity ||
        remoteWorkspace.catalogs.selection.state.sessionId !== target.sessionId ||
        remoteWorkspace.catalogs.selection.state.hostId !== target.hostId ||
        composer.taskId !== target.sessionId ||
        remoteWorkspace.catalogs.clientFor(target.hostId) !== composer.client) return
    return composer
  }

  function activePrompt() {
    if (remoteSelected) return currentRemotePrompt()
    const prompt = localPrompt.current
    if (!selectedTerminalId && prompt && selectedTaskRef.current?.id === prompt.taskId &&
        connectedClientRef.current === prompt.client) return prompt
  }

  const modelCommand = useRef<ModelCommand | null>(null)
  const panelModelCommand = useRef<ModelCommand | null>(null)
  function modelPrompt() {
    return composerKeys.typing(activePrompt(), visiblePanelPrompt())
  }
  function activeModelCommand() {
    const prompt = modelPrompt()
    return modelCommandForPrompt(prompt === panelPrompt.current ? panelModelCommand.current : modelCommand.current, prompt)
  }

  // Both commands need their composer mounted and the palette dismissed.
  const pendingComposerCommand = useRef<{
    action: 'usage' | 'modelPicker'
    taskId: string
    client: WakuClient | null
    visit: number
    restore?: () => void
  } | null>(null)
  useEffect(() => {
    if (commandPaletteOpen || daemonSettings) return
    const request = pendingComposerCommand.current
    pendingComposerCommand.current = null
    if (!request || request.visit !== navigationVersion.current) return
    const prompt = request.action === 'modelPicker' ? modelPrompt() : activePrompt()
    if (prompt?.taskId !== request.taskId || prompt.client !== request.client) return
    if (request.action === 'usage') prompt.toggleUsage(request.restore)
    else activeModelCommand()?.open()
  }, [commandPaletteOpen, daemonSettings])
  function requestComposerCommand(action: 'usage' | 'modelPicker') {
    const prompt = action === 'modelPicker' ? modelPrompt() : activePrompt()
    if (!prompt) return
    setDaemonSettings(null)
    pendingComposerCommand.current = {
      action,
      taskId: prompt.taskId,
      client: prompt.client,
      visit: navigationVersion.current,
      restore: paletteTerminalId ? captureShortcutFocus(paletteTerminalId) : undefined,
    }
  }

  function restoreRemotePrompt(draft: ComposerDraft) {
    const composer = currentRemotePrompt()
    if (composer && currentRemoteHistory && composer.client === currentRemoteHistory.client)
      composer.restore(draft)
  }

  function insertPalettePrompt(target: CompactTarget, text: string) {
    const composer = (remoteSelected ? remotePrompt : localPrompt).current
    if (!target.current() || composer?.taskId !== target.task.id || composer.client !== target.client)
      return
    if (!composer.insert(text, target.current)) setWorkspaceError('The selected draft is not editable.')
  }

  function compactTarget(): CompactTarget | null {
    if (selectedTerminalId) return null
    const notify = (message: string) =>
      setTaskToast(({ version }) => ({ message, version: version + 1, archive: false }))
    const navigation = navigationVersion.current
    if (remoteSelected) {
      if (!remoteWorkspace || !remoteRow || remoteRow.status) return null
      const { hostId, identity, sessionId, projectId } = remoteRow.target
      const { catalogs } = remoteWorkspace
      const client = catalogs.clientFor(hostId)
      const task = remoteRow.task as AgentSession
      const cwd = task.workspace?.kind === 'worktree'
        ? task.workspace.path
        : catalogs.hosts[hostId]?.catalog?.projects.find((row) => row.id === projectId)?.path
      if (!client || !cwd || catalogs.identityFor(hostId) !== identity) return null
      const visiting = catalogs.selection.captureVisit(hostId, sessionId, client)
      return {
        client, task, cwd, notify, draft: false, remote: true,
        providerSwitched: (session) => {
          if (catalogs.identityFor(hostId) !== identity || catalogs.clientFor(hostId) !== client) return
          defaults.remember(browserComposerPreferenceStorage(), JSON.stringify(['remote', hostId]), session)
          if (visiting()) void catalogs.selection.live.open(client, session).catch(() => {})
          void remoteWorkspace.remotes.connect(hostId).catch(() => {})
        },
        saveModelOptions: async (next) => {
          await saveModelSettings(client, next, task)
          if (catalogs.identityFor(hostId) === identity && catalogs.clientFor(hostId) === client)
            void remoteWorkspace.remotes.connect(hostId).catch(() => {})
        },
        current: () => visiting() && catalogs.identityFor(hostId) === identity,
        observe: (session) => catalogs.selection.live.open(client, session),
      }
    }
    const task = selectedTask
    const client = connectedClient
    if (!task || !client) return null
    const cwd = task.workspace?.kind === 'worktree'
      ? task.workspace.path
      : projects.find((project) => project.id === task.project_id)?.path
    if (!cwd) return null
    return {
      client, task, cwd, notify, draft: task.id === draftTask?.id,
      providerSwitched: (session) => {
        if (connectedClientRef.current !== client) return
        defaults.remember(browserComposerPreferenceStorage(), desktopPreferencesOwner, session)
        if (selectedTaskRef.current?.id === session.id) void live$.open(client, session).catch(() => {})
        refreshWorkspace.current?.()
      },
      goalChanged: followUps$.observeGoal,
      draftGoal: task.id === draftTask?.id ? {
        resolveEnvironment: () => resolveDraftEnvironment(client, task, selectionScope),
        worktreeOptions: desktopPreferences.workspace,
        current: () => selectedTaskRef.current === task && !preparedDrafts.current.has(task.id),
        created: (saved) => {
          if (connectedClientRef.current !== client) return
          setTaskState((state) => state && !state.sessions.some((row) => row.id === saved.id)
            ? { ...state, sessions: [...state.sessions, saved] }
            : state)
          setDraftTask((current) => current?.id === saved.id ? null : current)
          refreshWorkspace.current?.()
        },
        retainWorkspace: (workspace) => {
          setDraftTask((current) => current?.id === task.id ? { ...current, workspace } : current)
        },
      } : undefined,
      saveModelOptions: async (next) => {
        const selected = selectedTaskRef.current
        if (!selected || !sameSessionRuntimeOptions(selected, task))
          throw new Error('Task settings changed. Try again.')
        await changeModelSettings(client, next, {
          runtime_mode: next.runtime_mode,
          provider: next.provider,
          model: next.model,
          service_tier: next.service_tier,
          reasoning_effort: next.reasoning_effort,
          context_window: next.context_window,
          agent_preset: next.agent_preset,
          auto_route: next.auto_route,
          route_decision: next.route_decision,
        }, selected)
      },
      current: () => navigationVersion.current === navigation && connectedClientRef.current === client &&
        selectedTaskRef.current?.id === task.id && !selectedTerminalRef.current,
      observe: (session) => live$.open(client, session),
    }
  }
  function landFromComposer(task: AgentSession, client: WakuClient) {
    dispatchComposerLand(task, client, paletteGitCommands(true)?.land ?? null, (message) =>
      setTaskToast(({ version }) => ({ message, version: version + 1, archive: false })),
      desktopPreferences.locale,
    )
  }
  function acceptSuggestedGit(offer: GitOffer) {
    const git = paletteGitCommands(true)
    if (acceptGitOffer(offer, git, context => setCommandPaletteOpen(context))) return true
    pushNotice('Check the selected checkout and pending Git operations.')
    return false
  }
  function acceptLandingFollowUp(
    client: WakuClient,
    offer: LandingFollowUp,
    rush?: { task: AgentSession; commands: () => PaletteGit | null | undefined; host?: RemoteRushTarget },
  ) {
    const slot = landingFollowUp(client)
    const task = rush ? rush.task : remoteSelected ? remoteRow?.task as AgentSession | undefined : viewedTask
    if (!task || !matchesFollowUp(task, offer) || slot.offer?.id !== offer.id ||
        slot.offer.phase !== offer.phase || (!rush && selectedTerminalId)) return
    const visit = navigationVersion.current
    const current = () => visit === navigationVersion.current && client.connected &&
      slot.offer?.id === offer.id
    if (offer.phase === 'push') {
      const git = rush ? rush.commands() : paletteGitCommands(true)
      if (git?.client !== client || git.cwd !== offer.cwd || !git.commit ||
          git.commit.pendingCommit || !git.syncScope.current()) return
      void git.pushBase(current, failure => setPushRecovery({ failure, scope: git.syncScope }), offer)
      return
    }
    acceptArchive(client, offer, () => {
      if (!current() || archive.working || !archivableTask(task)) return false
      const git = rush ? rush.commands() : paletteGitCommands(true)
      if (git?.client !== client || git.cwd !== offer.cwd || !git.syncScope.current()) return false
      if (rush) {
        if (rush.host) archiveRemoteTask(task, rush.host)
        else archive.archive([task])
      } else if (remoteSelected) {
        if (!remoteRow || remoteRow.status) return false
        archiveRemoteTask(task, remoteRow.target)
      } else archive.archive([task])
      return true
    })
  }
  function openGitResult(recovery?: GitRecoveryPanel) {
    if (desktopPreferences.gitPanel) setTaskPanel('git')
    else if (recovery) setTaskPanel(recovery)
  }

  function pushNotice(message: string) {
    setTaskToast(({ version }) => ({ message, version: version + 1, archive: false }))
  }

  function landedArchiveAction() {
    const task = remoteSelected ? remoteRow?.task as AgentSession | undefined : viewedTask
    const client = remoteSelected ? remoteFinderClient : connectedClient
    if (!task || !client || archive.working || !archivableTask(task) || remoteRow?.status) return
    const visit = navigationVersion.current
    return {
      taskId: task.id,
      client,
      run() {
        if (!client.connected || visit !== navigationVersion.current) return
        if (remoteSelected && remoteRow) archiveRemoteTask(task, remoteRow.target)
        else if (!remoteSelected && selectedTaskRef.current?.id === task.id) archive.archive([task])
      },
    }
  }

  function showPushFailure(failure: BasePushFailure, refresh: () => void) {
    const git = paletteGitCommands(true)
    if (!git?.commit || git.commit.pendingCommit || git.client !== failure.client ||
        git.cwd !== failure.cwd || !git.syncScope.current()) return false
    setPushRecovery({ failure, scope: git.syncScope, refresh })
    return true
  }

  async function retryPush(recovery: PushRecovery) {
    setPushRecovery(null)
    const { failure, scope } = recovery
    try {
      const result = await retryBasePush(scope, failure, desktopPreferences.syncWithMerge, localStorage, desktopPreferences.locale)
      if (!scope.current()) return
      if (typeof result === 'string') pushNotice(result)
      else void recoverSyncConflict(result, 'new')
    } catch (cause) {
      if (!scope.current()) return
      if (cause instanceof BasePushFailure) setPushRecovery({ ...recovery, failure: cause })
      else pushNotice(cause instanceof Error ? cause.message : 'Could not confirm the push.')
    } finally {
      if (scope.current()) {
        recovery.refresh?.()
        refreshWorkspace.current?.()
      }
    }
  }

  const commitReminder = desktopPreferences.autoCommitReminderOnLand ? remindLandOwner : undefined
  const autoResolveWorktree = desktopPreferences.autoResolveLandConflicts || desktopPreferences.autoResolveInChat
    ? (conflict: AutomaticConflict) => recoverSyncConflict(conflict, 'new')
    : undefined
  const autoResolveSync = desktopPreferences.autoResolveInChat
    ? (conflict: SyncResolution) => void recoverSyncConflict(conflict, 'new')
    : undefined

  function openEnvironmentCommit(checkout: string, taskId: string) {
    const context = paletteGitCommands(true)?.commit
    if (context && context.checkout === checkout && context.task?.id === taskId && context.current())
      setCommandPaletteOpen(context)
    else pushNotice('Commit is unavailable. Check the task checkout and pending Git operations.')
  }
  function paletteGitCommands(fromComposer = false) {
    const notify = (message: string) =>
      setTaskToast(({ version }) => ({ message, version: version + 1, archive: false }))
    const navigation = navigationVersion.current
    if (!fromComposer && ambientGit) {
      const { scope } = ambientGit
      const remote = ambientPane?.remote
      const client = remote ? terminalHosts.client(remote) : connectedClient
      const standalone = remote ? standaloneScope(remote) : daemonIdentity
      let target = { daemon: standalone, cwd: ambientGit.cwd }
      let verifyRoot: (() => Promise<boolean>) | undefined
      if (ambientGit.pane) {
        if (!terminalGitRoot?.root || terminalGitRoot.client !== client || terminalGitRoot.scope !== scope ||
            !terminalGitRoot.current() || ambientProject === null ||
            (ambientProject && (ambientOwner.state !== 'ready' || !ambientOwner.current()))) return null
        try {
          const resolved = bindTerminalGit(localStorage, standalone, ambientGit.cwd, terminalGitRoot, ambientProject)
          if (!resolved) return null
          target = resolved
          verifyRoot = resolved.verifyRoot
        } catch {
          return null
        }
      }
      const owner = target.daemon === ambientProject ? ambientOwnerScope : remote ? standalone : undefined
      return paletteGit(null, client, target.daemon, target.cwd,
        () => navigation === navigationVersion.current && ambientGitRef.current === scope &&
          (!ambientGit.pane || !!terminalGitRoot?.current()) &&
          (!remote || (readAmbientProject() === ambientProject && (!ambientProject || ambientOwner.current()))) &&
          (remote ? terminalHosts.client(remote) : connectedClientRef.current) === client,
        notify, () => {
          if (remote) void remoteWorkspace?.remotes.connect(remote.hostId).catch(() => {})
          else refreshWorkspace.current?.()
        }, () => {
          if (!ambientGit.pane) return
          setPaneFocus(ambientGit.pane)
          setTerminalFocusRequest((current) => current + 1)
        }, owner, autoResolveSync, autoResolveWorktree, commitReminder, desktopPreferences.locale,
        verifyRoot)
    }
    if (selectedTerminalId || (!fromComposer && standaloneDock)) return null
    if (!remoteSelected) {
      const initialTask = viewedTask && { id: viewedTask.id, incognito: Boolean(viewedTask.incognito) }
      const projectPath = allOrdinaryProjects.find((project) => project.id === viewedTask?.project_id)?.path ?? null
      const { matches } = captureTaskCheckout(viewedTask, projectPath)
      return paletteGit(viewedTask, connectedClient, daemonIdentity,
        projectPath,
        (destination) => navigation === navigationVersion.current && connectedClientRef.current === connectedClient &&
          sameGitTaskPrivacy(initialTask, selectedTaskRef.current) &&
          matches(selectedTaskRef.current,
            ordinaryProjectsRef.current.find((project) => project.id === selectedTaskRef.current?.project_id)?.path ?? null, destination),
        notify, (openGit, recovery) => {
          refreshWorkspace.current?.()
          if (openGit) openGitResult(recovery)
        }, () => {
          if (!viewedTask) return
          setComposerFocus((current) => ({
            taskId: viewedTask.id,
            sequence: (current?.sequence ?? 0) + 1,
          }))
        }, undefined, autoResolveSync, autoResolveWorktree, commitReminder, desktopPreferences.locale)
    }
    if (!remoteWorkspace || !remoteRow || remoteRow.status || paletteRemoteOwner.state !== 'ready' || !paletteRemoteOwner.current()) return null
    const { hostId, projectId, sessionId, identity } = remoteRow.target
    const { catalogs, remotes } = remoteWorkspace
    const client = catalogs.clientFor(hostId)
    if (!client || catalogs.identityFor(hostId) !== identity) return null
    const visiting = catalogs.selection.captureVisit(hostId, sessionId, client)
    const initialTask = { id: sessionId, incognito: Boolean(remoteRow.task.incognito) }
    const projectPath = catalogs.hosts[hostId]?.catalog?.projects.find((project) => project.id === projectId)?.path ?? null
    const { matches } = captureTaskCheckout(remoteRow.task as AgentSession, projectPath)
    return paletteGit(remoteRow.task as AgentSession, client, JSON.stringify(['remote', hostId, projectId]),
      projectPath,
      (destination) => {
        const catalog = catalogs.hosts[hostId]?.catalog
        const task = catalog && 'type' in catalog
          ? catalog.sessions.find((session) => session.id === sessionId && session.project_id === projectId)
          : undefined
        return visiting() && catalogs.identityFor(hostId) === identity && paletteRemoteOwner.current() &&
          sameGitTaskPrivacy(initialTask, task) &&
          matches(task as AgentSession | undefined,
            catalog?.projects.find((project) => project.id === projectId)?.path ?? null, destination)
      },
      notify, (openGit, recovery) => {
        if (openGit) openGitResult(recovery)
        void remotes.connect(hostId).catch(() => {})
      }, () => remoteFocus.current?.(), paletteRemoteScope, autoResolveSync, autoResolveWorktree, commitReminder, desktopPreferences.locale)
  }
  const remoteReplies = remoteRow && remoteWorkspace?.catalogs.repliesFor(remoteRow.target.identity)
  useEffect(() => {
    if (remoteSelected && remoteRow && remoteReplies) {
      const task = remoteRow.task as AgentSession
      attentionNavigation.observe(
        { ...task, id: remoteSelected },
        hasUnseenReply(task, remoteReplies.watermarks),
      )
    } else {
      attentionNavigation.observe(
        viewedTask,
        !!viewedTask && hasUnseenReply(viewedTask, unseen$.watermarks),
      )
    }
  }, [attentionNavigation, viewedTask?.id, viewedTask?.status, viewedTask?.last_reply_at, unseen$,
    remoteSelected, remoteRow, remoteReplies])

  const taskProjectPath = selectedTask
    ? projects.find(project => project.id === selectedTask.project_id)?.path
    : undefined
  const gitCwd = selectedTask ? rewindTaskCwd(selectedTask, taskProjectPath) : null
  // Review state belongs to the task's current checkout. Pending Git receipts
  // still use the daemon and path so a branch change cannot hide recovery.
  const localReview = selectedTask && gitCwd && taskPanel
    ? captureTaskCheckout(selectedTask, taskProjectPath ?? null)
    : null
  const openProjectPath = projectOpenPath(
    daemonConfig.kind === 'unconfigured' && !!connectedClient && !remoteSelected && !selectedTerminalId,
    selectedTask,
    selectedTask ? taskProjectPath : focusedProject?.path,
  )
  const terminalRoot = terminalFileRoot(selectedTerminalId, paneGroups, terminals, paneZoom, paneFocus)
  const terminalHost = terminalRoot ? terminals.find(item => item.id === terminalRoot.pane)?.remote : undefined
  const terminalFinderClient = terminalHost ? terminalHosts.client(terminalHost) : connectedClient
  const terminalRootRef = useRef(terminalRoot?.scope)
  terminalRootRef.current = terminalRoot?.scope
  function currentTerminalFinder() {
    return terminalRoot && terminalRootRef.current === terminalRoot.scope && terminalFinderClient?.connected &&
      (terminalHost ? terminalHosts.client(terminalHost) : connectedClientRef.current) === terminalFinderClient
  }
  const localBoss = !remoteSelected && bossPanels && selectedTask?.project_id === bossPanels.identity
    ? bossPanels : null
  const bossWorkspace = localBoss && connectedClient
    ? bossFiles(connectedClient, localBoss.identity, localBoss.scope) : undefined
  const bossDocument = bossWorkspace && panelFile(activeTab, bossWorkspace.owner)
  const bossFinder = typeof fileFinderOpen === 'object'
  const bossFinderCurrent = bossFinder && fileFinderOpen.boss === localBoss?.scope && !!bossWorkspace &&
    !finderProject && !githubPageOpen && !projectFile
  const workspaceFinderCurrent = fileFinderOpen === 'workspace' && (!localBoss || !!finderProject)
  const finderBase =
    !finderProject && !localBoss && selectedTask?.workspace?.kind === 'newWorktree'
      ? (selectedTask.workspace.baseBranch ?? null)
      : undefined
  const finderCwd =
    finderProject?.path ??
    (localBoss ? bossWorkspace?.cwd : gitCwd) ??
    (finderBase !== undefined
      ? (taskProjectPath ?? null)
      : null)
  const allowFilePreview = taskPanel === 'files' || taskPanel === 'git'
  const standaloneFileCwd = !bossDocument && allowFilePreview && fileToOpen?.taskId === selectedTask?.id &&
    fileToOpen?.daemon === daemonIdentity
    ? fileToOpen.standalone
      ? fileToOpen.cwd
      : finderBase !== undefined && fileToOpen.plannedBase === finderBase &&
          fileToOpen.cwd === finderCwd ? finderCwd : null
    : null
  const finderScope = JSON.stringify([
    finderCwd,
    localBoss?.scope,
    finderBase === undefined ? ['working'] : ['base', finderBase],
    finderProject ? [finderProject.scope, finderProject.id] : null,
  ])
  const finderScopeRef = useRef(finderScope)
  finderScopeRef.current = finderScope
  const finderClient = finderProject?.client ?? connectedClient
  const finderCatalog = useRef(taskState)
  finderCatalog.current = taskState
  function finderProjectConnected() {
    if (!finderProject) return false
    if (finderProject.owner.kind === 'local')
      return connectedClientRef.current === finderProject.client && finderProject.client.connected &&
        Boolean(finderCatalog.current?.projects.some(
          (project) => project.id === finderProject.id && project.path === finderProject.path,
        ))
    try {
      const catalogs = workspaceCatalogs.current
      if (!catalogs || catalogs.identityFor(finderProject.owner.hostId) !== finderProject.hostIdentity)
        return false
      if (!catalogs.hosts[finderProject.owner.hostId]?.catalog?.projects.some(
        (project) => project.id === finderProject.id && project.path === finderProject.path,
      )) return false
      return catalogs.routing.clientForProject(finderProject.owner, finderProject.id) ===
        finderProject.client && finderProject.client.connected
    } catch {
      return false
    }
  }
  useEffect(() => {
    if (!connectedClient || phase !== 'connected') {
      finderProjectRequest.current++
      setFinderProjectConnecting(false)
      setFinderProjectPickerOpen(false)
    }
  }, [connectedClient, phase])
  useEffect(() => {
    if (!finderProject || finderProject.owner.kind !== 'remote' || !finderProject.hostIdentity) return
    const catalogs = workspaceCatalogs.current
    if (catalogs?.identityFor(finderProject.owner.hostId) !== finderProject.hostIdentity) return
    if (!finderProjects.some((project) => project.id === finderProject.id &&
      project.path === finderProject.path && JSON.stringify(project.owner) === JSON.stringify(finderProject.owner))) return
    try {
      const client = catalogs.routing.clientForProject(finderProject.owner, finderProject.id)
      if (client !== finderProject.client && client.connected)
        setFinderProject((current) =>
          current && current.hostIdentity === finderProject.hostIdentity && current.client === finderProject.client
            ? { ...current, client }
            : current,
        )
    } catch {
      // Keep the original editor and its unsaved text while the host is offline.
    }
  }, [finderProject, remoteFinderProjects, finderProjects])
  useEffect(() => {
    if (!finderProject) return
    // A removed or repointed remote can still have unsaved text in its editor.
    // Keep that view available on its original client until the user leaves it.
    if (finderProject.owner.kind === 'remote') return
    if (
      finderProjects.some(
        (project) =>
          project.id === finderProject.id &&
          project.path === finderProject.path &&
          JSON.stringify(project.owner) === JSON.stringify(finderProject.owner),
      )
    ) return
    setFileFinderOpen((open) => open === 'terminal' ? open : false)
    setFinderProject(null)
    setProjectFile((file) => file?.terminal ? file : null)
  }, [finderProject, finderProjects])
  useEffect(() => {
    if (fileFinderOpen === 'terminal') {
      if (!currentTerminalFinder()) setFileFinderOpen(false)
    } else if ((bossFinder && !bossFinderCurrent) || (fileFinderOpen === 'workspace' && !workspaceFinderCurrent)) {
      setFileFinderOpen(false)
    } else if (fileFinderOpen && (selectedTerminalId || !(selectedTask || finderProject) ||
        !finderCwd || !finderClient || (finderProject ? !finderProjectConnected() : phase !== 'connected'))) {
      setFileFinderOpen(false)
    }
  }, [fileFinderOpen, selectedTask, selectedTerminalId, terminalRoot?.scope, terminalFinderClient, connectedClient,
    finderProject, finderCwd, finderClient, phase, remoteFinderProjects, bossFinderCurrent, workspaceFinderCurrent])
  const gitBase =
    selectedTask?.workspace?.kind === 'worktree'
      ? (selectedTask.workspace.baseBranch ?? null)
      : null
  useEffect(() => {
    if (
      !connectedClient ||
      !selectedTask ||
      selectedTerminalId ||
      draftTask?.id === selectedTask.id
    )
      return
    return watchTaskRead(unseen$, selectedTask, desktopPreferences.taskReadDelaySeconds)
  }, [
    connectedClient,
    selectedTask?.id,
    selectedTask?.last_reply_at,
    selectedTerminalId,
    draftTask?.id,
    unseen$,
    desktopPreferences.taskReadDelaySeconds,
  ])
  selectedTaskRef.current = selectedTask
  useEffect(() => {
    const task = selectedTaskRef.current
    if (!connectedClient || !task || phase !== 'connected' || draftTask?.id === task.id) {
      live$.clear()
      return
    }
    void live$.open(connectedClient, task)
    return () => live$.clear()
  }, [connectedClient, activeTaskId, selectedTask?.status, phase, live$, draftTask?.id])
  const activeLive = activeTaskId && live.taskId === activeTaskId ? (live.live as LiveTranscript | null) : null
  useEffect(() => {
    if (activeLive) followUps$.observeLive(activeLive.session)
  }, [activeLive, followUps$])
  const savedTranscript = transcript.taskId === selectedTaskId
    ? (transcript.data as SavedTranscript | null)
    : null
  const visibleLive = activeLanding ? null : activeLive
  const { landingActivityId, landingRowKey } = transcriptLanding(
    savedTranscript,
    activeLanding?.messageId,
  )

  const savedPosition = selectedTaskId ? positions.current.get(selectedTaskId) : undefined
  const visibleTranscript = visibleLive ? { kind: 'window' as const, window: visibleLive.window } : savedTranscript
  const savedEntry = transcriptPositionEntryId(savedPosition)
  const restoredInitialPosition = savedPosition?.kind === 'row' && savedEntry
    ? {
        ...savedPosition,
        key: transcriptLanding(visibleTranscript, savedEntry).landingRowKey!,
        revision: visibleTranscript?.kind === 'window' ? visibleTranscript.window.revision : undefined,
      }
    : savedPosition

  const employeeRows = useEmployeePreviews(connectedClient, activeTaskId, activeLive?.session)
  const steers = (
    activeTaskId ? (followUps.previews[activeTaskId] ?? []) : []
  ) as readonly QueuedMessage[]
  const steerPreviews = employeeRows && !activeLanding ? [...steers, ...employeeRows] : steers
  const queuedPreviewIds = new Set(
    (activeTaskId ? (followUps.queues[activeTaskId] ?? []) : [])
      .filter((message) => steerPreviews.some((preview) => preview.id === message.id))
      .map((message) => message.id),
  )
  const transcriptMessageIds = new Set(
    visibleLive
      ? visibleLive.session.messages.map((message) => message.id)
      : savedTranscript?.kind === 'legacy'
        ? savedTranscript.session.messages.map((message) => message.id)
        : (savedTranscript?.window.entries.flatMap((entry) =>
            entry.data.kind === 'message' ? [entry.data.message.id] : [],
          ) ?? []),
  )
  if (
    transcript.taskId === selectedTaskId &&
    transcript.data &&
    connectedClient &&
    phase === 'connected' &&
    !error
  )
    for (const preview of steerPreviews) transcriptMessageIds.add(preview.id)
  const transcriptVisit = navigationVersion.current
  const localAttention = bindAttention(live$, () =>
    !!connectedClient?.connected && connectedClientRef.current === connectedClient &&
    navigationVersion.current === transcriptVisit && selectedTaskRef.current?.id === selectedTaskId &&
    live$.taskId === selectedTaskId && live$.runtimeId === live.runtimeId,
  )
  const userInput =
    live.taskId === selectedTaskId ? (live.userInput as PendingUserInput | null) : null
  const permission =
    live.taskId === selectedTaskId ? (live.permission as PendingPermission | null) : null
  const daemonRequest =
    live.taskId === selectedTaskId ? (live.daemonRequest as PendingPermission | null) : null
  const connectionLabel = {
    unconfigured: 'Not connected',
    connecting: 'Connecting…',
    connected: 'Connected',
    disconnected: 'Disconnected',
    error: 'Connection failed',
  }[phase]

  function startDraft(projectId: string, focus = false, {
    prompt, fixBranch, linkedPrompt, worktree, incognito = false, preset,
  }: {
    prompt?: string
    preset?: AgentSession
    fixBranch?: string | null
    linkedPrompt?: string
    worktree?: Extract<NonNullable<AgentSession['workspace']>, { kind: 'worktree' | 'local' }>
    incognito?: boolean
  } = {}) {
    const existing = incognito ? undefined : Object.values(localCatalog.current.draftTasks).find(
      (draft) => draft.project_id === projectId && !draft.incognito,
    )
    if ((fixBranch !== undefined || worktree) && existing && preparedDrafts.current.has(existing.id))
      throw new Error('The project draft has already started.')
    const preferences = existing
      ? null
      : readComposerPreferences(browserComposerPreferenceStorage(), desktopPreferencesOwner)
    const catalog = localCatalog.current.taskState
    const project = catalog?.projects.find((row) => row.id === projectId)
    const draftBase = existing ?? preset ?? {
      ...newTask(projectId, preferences!.lastProvider),
      auto_route: defaults.pending(desktopPreferences.routing),
      runtime_mode: accessPreferences(selectionScope).initial(projectId),
      workspace: workspaceBaseMemory(
        selectionScope, { project_id: projectId, incognito }, importedWorkspaceBases.current,
      ).initial(
        desktopPreferences.workspace,
        !!project && !isProjectlessPath(project.path, catalog?.projectlessRoot),
        importedWorkspaceModes.current,
      ),
      model: preferences!.lastModel,
      reasoning_effort: preferences!.lastReasoningEffort,
      service_tier: preferences!.lastServiceTier,
      context_window: preferences!.lastContextWindow,
      ...(incognito ? { incognito: true } : {}),
    }
    const workspace = worktree ?? (fixBranch
      ? { kind: 'newWorktree' as const, baseBranch: fixBranch }
      : undefined)
    const draft = workspace ? { ...draftBase, workspace } : draftBase
    if (prompt) {
      if (fixBranch !== undefined) seedGithubFixDraft(drafts$, draft, prompt)
      else seedGithubTaskDraft(drafts$, draft, prompt)
    }
    if (linkedPrompt) {
      const target = composerDraftTarget(draft, projectId)
      const existing = drafts$.drafts[target.id]?.draft.text ?? ''
      drafts$.edit(target, appendDeepLinkPrompt(existing, linkedPrompt))
      void drafts$.save(target).catch(() => {})
    }
    if (sidebarGrouping === 'project')
      setGroupCollapsed(
        projectlessProjects.some((project) => project.id === projectId)
          ? 'projectless'
          : `project:${projectId}`,
        false,
      )
    navigationVersion.current++
    if (existing) {
      if (workspace)
        setDraftTasks((current) => {
          const latest = current[existing.id]
          return latest && !preparedDrafts.current.has(existing.id)
            ? {
                ...current,
                [existing.id]: {
                  ...latest,
                  workspace,
                },
              }
            : current
        })
      setSelectedTaskId(existing.id)
      if (focus)
        setComposerFocus((current) => ({
          taskId: existing.id,
          sequence: (current?.sequence ?? 0) + 1,
        }))
      return
    }
    setDraftTask(draft)
    setSelectedTaskId(draft.id)
    if (focus)
      setComposerFocus((current) => ({ taskId: draft.id, sequence: (current?.sequence ?? 0) + 1 }))
  }

  const sameWorktree = !remoteSelected && selectedTask && draftTask?.id !== selectedTask.id &&
    selectedTask.workspace?.kind === 'worktree' && !selectedTask.workspace.adoptedBy
    ? selectedTask.workspace : null
  const remoteSameWorktree = remoteRow && !remoteRow.status &&
    remoteRow.task.workspace?.kind === 'worktree' && !remoteRow.task.workspace.adoptedBy
    ? remoteRow.task.workspace : null

  const moveTask = remoteSelected ? remoteRow?.task as AgentSession | undefined : viewedTask ?? draftTask
  const moveOwner = remoteRow?.target
  const moveProject = moveTask && moveProjectFor(moveTask, moveOwner)
  const moveClient = remoteSelected ? remoteFinderClient : connectedClient
  const branchCommand = useRef<WorkspaceCommand | null>(null)
  const workspaceCommand = useRef<WorkspaceCommand | null>(null)
  const [movingWorktree, setMovingWorktree] = useState(false)
  const movingDraft = useRef<string | null>(null)

  function moveProjectFor(task: AgentSession, owner?: { hostId: string }) {
    const catalog = owner ? remoteWorkspace?.catalogs.hosts[owner.hostId]?.catalog : taskState
    return catalog?.projects.find((project) => project.id === task.project_id &&
      !isProjectlessPath(project.path, catalog.projectlessRoot))
  }

  const draftProject = selectedTask && draftTask?.id === selectedTask.id &&
    daemonConfig.kind === 'unconfigured' && !remoteSelected && phase === 'connected' &&
    !preparedDrafts.current.has(selectedTask.id) &&
    !uncertainTaskIds.has(selectedTask.id) && !selectedTask.boss_managed && !branchBusy(selectedTask.status)
      ? moveProjectFor(selectedTask) : null
  const draftSyncCwd = draftProject && (selectedTask?.workspace?.kind === 'newWorktree' ? draftProject.path : gitCwd)

  async function changeDraftWorkspace(
    client: WakuClient, task: AgentSession, projectPath: string,
    choice: WorkspaceChoice, preferences: WorkspacePreferences,
  ) {
    if (movingDraft.current) throw new Error('Another draft is changing its workspace.')
    const current = () => {
      const draft = localCatalog.current.draftTasks[task.id]
      const project = localCatalog.current.taskState?.projects.find((row) => row.id === task.project_id)
      return connectedClientRef.current === client && client.connected &&
        draft?.project_id === task.project_id && !!draft.incognito === !!task.incognito &&
        JSON.stringify(draft.workspace ?? null) === JSON.stringify(task.workspace ?? null) &&
        !preparedDrafts.current.has(task.id) && project?.path === projectPath
    }
    if (!current()) throw new Error('The draft or its checkout changed.')
    movingDraft.current = task.id
    try {
      const bases = workspaceBaseMemory(selectionScope, task, importedWorkspaceBases.current)
      const workspace = await chooseDraftWorkspace(client, task, projectPath,
        choice.kind === 'planned' ? { ...choice, base: bases.read() } : choice,
        preferences, current, daemonIdentity)
      if (!current()) {
        const location = workspace.kind === 'worktree' ? ' The checkout is at ' + workspace.path + '.' : ''
        throw new Error('The draft changed during the workspace switch.' + location)
      }
      bases.remember(workspacePreference(choice, workspace))
      const draft = localCatalog.current.draftTasks[task.id]!
      // Fence submission immediately; the selected composer can still hold the
      // old draft object until React commits the next render.
      localCatalog.current = {
        ...localCatalog.current,
        draftTasks: { ...localCatalog.current.draftTasks, [task.id]: { ...draft, workspace } },
      }
      setDraftTasks((rows) => {
        const previous = rows[task.id]
        return previous ? { ...rows, [task.id]: { ...previous, workspace } } : rows
      })
      if (
        task.workspace?.kind === 'worktree' &&
        (workspace.kind !== 'worktree' || workspace.path !== task.workspace.path)
      ) {
        void cleanupDraftCheckout(client, task, {
          projectPath,
          git: {
            daemon: daemonIdentity,
            storage: terminalStorage ?? null,
            rewindScope: terminalCloseScope,
          },
          current: () =>
            connectedClientRef.current === client && !preparedDrafts.current.has(task.id),
          drafts: () => Object.values(localCatalog.current.draftTasks),
          held: (ids, path) => {
            const { terminals, terminalStorage } = draftTerminalGuard.current
            return (
              !terminalStorage ||
              savedTerminalLayoutUses(terminalStorage, terminalCloseScope, ids, path) ||
              terminals.some(
                (item) =>
                  !item.remote &&
                  !item.exited &&
                  (insideWorkspace(item.cwd, path) ||
                    insideWorkspace(item.shell.workingDirectory, path)),
              )
            )
          },
        })
      }
    } finally {
      movingDraft.current = null
    }
  }

  function composerWorkspace(task: AgentSession, draft: boolean, owner?: { hostId: string; identity: object }): WorkspacePickerTarget | undefined {
    const project = moveProjectFor(task, owner)
    if (!project || task.planning || (task.workspace?.kind === 'worktree' && task.workspace.adoptedBy)) return
    return {
      draft,
      preferences: desktopPreferences.workspace,
      path: project.path,
      disabled: movingWorktree || preparedDrafts.current.has(task.id),
      choose: async (choice, preferences) => {
        if (movingWorktree || preparedDrafts.current.has(task.id)) return
        if (!draft) {
          if (choice.kind === 'move') await moveTasksToWorktrees([task], owner, choice.name)
          if (choice.kind === 'branch') {
            const client = owner ? remoteFinderClient : connectedClient
            if (!client) return
            const current = owner ? () => remoteFinderCurrentVisit() && paletteRemoteOwner.current() : () =>
              connectedClientRef.current === client && selectedTaskRef.current?.id === task.id
            const daemon = owner ? paletteRemoteTarget?.daemon : daemonIdentity
            if (!daemon || (owner && paletteRemoteOwner.state !== 'ready'))
              throw new Error('Check the remote checkout in the Git panel before switching branches.')
            try {
              await changeComposerBranch(client, task, project.path, daemon, choice, false, current, owner ? paletteRemoteScope ?? undefined : undefined)
            } finally {
              if (current()) {
                if (owner) void remoteWorkspace?.remotes.connect(owner.hostId).catch(() => {})
                else refreshWorkspace.current?.()
              }
            }
          }
          return
        }
        if (!connectedClient || owner || connectedClientRef.current !== connectedClient) return
        setMovingWorktree(true)
        try {
          await changeDraftWorkspace(connectedClient, task, project.path, choice, preferences)
        } catch (error) {
          setWorkspaceError(error instanceof Error ? error.message : 'Could not change workspace.')
        } finally {
          setMovingWorktree(false)
        }
      },
    }
  }

  async function moveTasksToWorktrees(tasks: readonly AgentSession[], owner?: { hostId: string; identity: object }, name: string | null = null) {
    if (movingWorktree) return
    const workspace = remoteWorkspace
    const client = owner ? workspace?.remotes.clientFor(owner.hostId) : connectedClient
    if (!client?.connected) return
    const current = owner && workspace
      ? () => workspaceCatalogs.current === workspace.catalogs &&
        workspace.remotes.identityFor(owner.hostId) === owner.identity &&
        workspace.remotes.clientFor(owner.hostId) === client
      : () => connectedClientRef.current === client
    setMovingWorktree(true)
    const failures: string[] = []
    try {
      for (const task of tasks) {
        const project = moveProjectFor(task, owner)
        if (!project || !canMoveTaskToWorktree(task)) continue
        try {
          if (!owner && localCatalog.current.draftTasks[task.id])
            await changeDraftWorkspace(client, task, project.path, { kind: 'move', name }, workspaceDefaults)
          else await moveTaskToWorktree(client, task, project.path, current, name)
        } catch (cause) {
          failures.push(cause instanceof Error ? cause.message : 'Could not move the task to a worktree.')
        }
      }
    } finally {
      if (current()) {
        if (failures.length) setWorkspaceError(failures.join('\n'))
        if (owner && workspace) void workspace.remotes.connect(owner.hostId)
        else refreshWorkspace.current?.()
      }
      setMovingWorktree(false)
    }
  }

  function connectedTaskCatalogs() {
    const sources: (ReclaimSource & { hostId?: string })[] = []
    if (connectedClient?.connected) sources.push({
      id: 'local', client: connectedClient, tasks: taskState?.sessions ?? [],
      selected: () => selectedTaskRef.current?.id ?? null,
      current: () => connectedClient.connected && connectedClientRef.current === connectedClient,
    })
    if (remoteWorkspace) {
      const { remotes, catalogs } = remoteWorkspace
      for (const [hostId, host] of Object.entries(catalogs.hosts)) {
        const identity = remotes.identityFor(hostId)
        const client = remotes.clientFor(hostId)
        if (!identity || !client?.connected || host.phase !== 'connected' ||
            !host.catalog || !('type' in host.catalog)) continue
        sources.push({
          id: hostId, hostId, name: host.name, client, tasks: host.catalog.sessions as readonly AgentSession[],
          selected: () => catalogs.selection.state.hostId === hostId ? catalogs.selection.state.sessionId : null,
          current: () => workspaceCatalogs.current === catalogs && remotes.identityFor(hostId) === identity &&
            remotes.clientFor(hostId) === client && client.connected,
        })
      }
    }
    return sources
  }

  function openReclaimSpace() {
    setReclaimSources(connectedTaskCatalogs())
  }

  function startRemoteDraftInSameWorktree(incognito = false, confirmed = false) {
    if (!remoteSameWorktree || !remoteRow || !remoteWorkspace ||
        workspaceCatalogs.current !== remoteWorkspace.catalogs) return
    const { target } = remoteRow
    const selection = remoteWorkspace.catalogs.selection.state
    if (selection.hostId !== target.hostId || selection.sessionId !== target.sessionId) return
    if (incognito && !confirmed && !incognitoDisclosureAcknowledged()) {
      const client = remoteWorkspace.remotes.clientFor(target.hostId)
      if (client?.connected)
        setSameWorktreeDisclosure({
          client, taskId: target.sessionId, path: remoteSameWorktree.path,
          remote: { hostId: target.hostId, identity: target.identity },
        })
      return
    }
    if (!startRemoteProjectDraft(target.hostId, target.identity, target.projectId, {
      source: { sessionId: target.sessionId, path: remoteSameWorktree.path }, incognito,
    })) setWorkspaceError('Could not start a task in this remote worktree.')
  }

  const [sameWorktreeDisclosure, setSameWorktreeDisclosure] = useState<{
    client: WakuClient; taskId: string; path: string
    remote?: { hostId: string; identity: object }
  } | null>(null)

  function startDraftInSameWorktree(incognito = false, confirmed = false) {
    const current = selectedTaskRef.current
    if (!sameWorktree || !selectedTask || current?.id !== selectedTask.id ||
        current.workspace?.kind !== 'worktree' || current.workspace.adoptedBy ||
        current.workspace.path !== sameWorktree.path ||
        connectedClientRef.current !== connectedClient || !connectedClient?.connected) return
    try {
      if (incognito && !confirmed && !incognitoDisclosureAcknowledged()) {
        setSameWorktreeDisclosure({ client: connectedClient, taskId: current.id, path: current.workspace.path })
        return
      }
      startDraft(current.project_id, true, { worktree: current.workspace, incognito })
    } catch (cause) {
      setWorkspaceError(cause instanceof Error ? cause.message : 'Could not start a task in this worktree.')
    }
  }

  const switcherProject = remoteRow?.target ?? activeRemoteDraft
  const switcherKey = selectedTerminalId ? null : switcherProject
    ? JSON.stringify([switcherProject.hostId, switcherProject.projectId])
    : !remoteSelected && selectedTask ? JSON.stringify([null, selectedTask.project_id]) : null
  const draftSwitcher = useDraftProjectSwitcher(switcherKey, desktopPreferences.locale, () => {
    if (!connectedClient?.connected) return
    if (incognitoDisclosureAcknowledged()) void startProjectless(true, undefined, true)
    else setProjectIncognitoDisclosure({
      client: connectedClient, visit: navigationVersion.current, chooseProject: false, projectless: true,
    })
  })

  function projectSources() {
    const sources: ProjectSource[] = []
    if (connectedClient && taskState) sources.push({
      client: connectedClient,
      projects: taskState.projects,
      projectName,
      sessions: taskState.sessions,
      projectlessRoot: taskState.projectlessRoot,
      current: () => connectedClientRef.current === connectedClient && connectedClient.connected,
      refresh: () => refreshWorkspace.current?.(),
    })
    const remotes = remoteWorkspace?.remotes
    if (remotes) for (const [id, host] of Object.entries(remotes.state.hosts)) {
      const client = remotes.clientFor(id)
      const identity = remotes.identityFor(id)
      if (!client || !identity || host.phase !== 'connected' || !host.catalog || !('type' in host.catalog)) continue
      sources.push({
        client,
        host: { id, identity, name: host.name },
        projects: host.catalog.projects,
        projectName,
        sessions: host.catalog.sessions,
        projectlessRoot: host.catalog.projectlessRoot,
        current: () => remotes.identityFor(id) === identity && remotes.clientFor(id) === client && client.connected,
        refresh: () => void remotes.connect(id).catch(() => {}),
      })
    }
    return sources
  }

  async function switchDraftProject(task: AgentSession, store: ProjectDraftStore, option: ProjectOption | null, current: () => boolean) {
    const source = option?.source ?? projectSources().find((row) => !row.host)
    if (!source?.current() || preparedDrafts.current.has(task.id)) throw new Error('The project is unavailable.')
    const version = navigationVersion.current
    const active = () => current() && source.current() && navigationVersion.current === version &&
      !preparedDrafts.current.has(task.id)
    const host = source.host
    const reusable = option || task.incognito ? undefined : reusableChat(
      Object.values(localCatalog.current.draftTasks), projectlessProjects, taskState?.sessions ?? [],
      (id) => preparedDrafts.current.has(id),
    )
    const created = option || reusable ? null : await createProjectlessProject(source.client, active)
    const project = created ?? reusable ?? option?.project
    if (!project || !active()) return
    if (created) {
      setTaskState((state) => state && !state.projects.some((row) => row.id === created.id)
        ? { ...state, projects: [...state.projects, created] } : state)
      source.refresh()
    }
    const destination = host ? remoteDraftStore(host.identity) : drafts$
    const existing = () => task.incognito ? undefined : host
      ? peekRemoteDraftState(host.identity, project.id)
      : Object.values(localCatalog.current.draftTasks).find((row) => row.project_id === project.id && !row.incognito)
    const previous = existing()
    let git = false
    if (option && !previous && task.workspace?.kind === 'newWorktree') {
      const response = await source.client.request({
        type: 'workspace', operation: { type: 'inspectBranchMetadata', cwd: project.path, identity_only: true },
      })
      git = response.type === 'workspace' && response.result.type === 'branchMetadata' && !!response.result.snapshot?.repository
    }
    const next = previous ?? { ...retargetDraft(task, project.id, git), id: crypto.randomUUID() }
    const valid = () => active() && existing() === previous && !preparedDrafts.current.has(next.id)
    await transferProjectDraft(store, task, destination, next, valid, () => {
      if (host) {
        if (!startRemoteProjectDraft(host.id, host.identity, project.id, {
          incognito: !!next.incognito, privateId: next.incognito ? next.id : undefined,
        })) return false
        saveRemoteDraftState(host.identity, next.incognito ? next.id : project.id, next)
        remoteFocus.current?.()
      } else {
        startDraft(project.id, true, { preset: next, incognito: !!next.incognito })
      }
      return true
    })
  }

  async function startProjectless(focus = false, linkedPrompt?: string, incognito = false) {
    if (!connectedClient?.connected || projectlessRequest.current === connectedClient ||
        connectedClientRef.current !== connectedClient) return
    const version = ++navigationVersion.current
    const current = () => connectedClientRef.current === connectedClient && connectedClient.connected
    projectlessRequest.current = connectedClient
    setProjectlessOwner(connectedClient)
    setWorkspaceError(null)
    try {
      const project = await createProjectlessProject(connectedClient, current)
      if (!project || !current()) return
      setTaskState((state) =>
        current() && state && !state.projects.some((item) => item.id === project.id)
          ? { ...state, projects: [...state.projects, project] }
          : state,
      )
      const selected = navigationVersion.current === version
      if (selected) startDraft(project.id, focus, { linkedPrompt, incognito })
      else if (linkedPrompt)
        setWorkspaceError('Could not confirm the draft destination. Open the link again in the intended project.')
      refreshWorkspace.current?.()
      if (selected) return { store: drafts$, projectId: project.id }
    } catch (cause) {
      if (current()) setWorkspaceError(cause instanceof Error ? cause.message : 'Could not create a workspace.')
    } finally {
      if (projectlessRequest.current === connectedClient) {
        projectlessRequest.current = null
        setProjectlessOwner(null)
      }
    }
  }

  async function renameTask(task: AgentSession, title: string) {
    const client = connectedClientRef.current
    if (!client?.connected) throw new Error('The daemon is disconnected.')
    const response = await client.request({
      type: 'updateTaskMetadata',
      updates: [{ session_id: task.id, edit: { type: 'rename', title } }],
    })
    if (
      response.type !== 'taskStateSaved' ||
      !response.sessions.some((item) => item.id === task.id)
    )
      throw new Error('The daemon did not save the task title.')
    if (connectedClientRef.current !== client) throw new Error('The daemon connection changed.')
    refreshWorkspace.current?.()
  }

  async function toggleTaskPin(task: AgentSession, refresh = true) {
    const client = connectedClientRef.current
    if (!client?.connected || pinRequests.current.has(task.id)) return
    pinRequests.current.add(task.id)
    setPendingPins((current) => new Set(current).add(task.id))
    try {
      await applyTaskPin(client, task, sidebarClientId.current, ++sidebarGeneration.current)
      if (refresh && connectedClientRef.current === client) refreshWorkspace.current?.()
      return true
    } catch (cause) {
      if (connectedClientRef.current === client) {
        setWorkspaceError(cause instanceof Error ? cause.message : 'Could not update the task pin.')
        refreshWorkspace.current?.()
      }
    } finally {
      pinRequests.current.delete(task.id)
      setPendingPins((current) => {
        const next = new Set(current)
        next.delete(task.id)
        return next
      })
    }
  }

  async function restoreDormantBatch(tasks: readonly AgentSession[]) {
    for (const task of tasks) {
      if (!connectedClient?.connected || connectedClientRef.current !== connectedClient) return
      await restoreDormantTask(task)
    }
  }

  async function restoreDormantTask(task: AgentSession) {
    const client = connectedClientRef.current
    if (!client?.connected || pinRequests.current.has(task.id) || !isDormant(task)) return
    pinRequests.current.add(task.id)
    setPendingPins((current) => new Set(current).add(task.id))
    try {
      await restoreDormantWorkspace(
        {
          client,
          daemon: daemonIdentity,
          clientId: sidebarClientId.current,
          generation: () => ++sidebarGeneration.current,
          current: () => connectedClientRef.current === client,
        },
        task,
        desktopPreferences.dormantAfterDays,
      )
      if (connectedClientRef.current === client) refreshWorkspace.current?.()
    } catch (cause) {
      if (connectedClientRef.current === client) {
        setWorkspaceError(cause instanceof Error ? cause.message : 'Could not restore the task.')
        refreshWorkspace.current?.()
      }
    } finally {
      pinRequests.current.delete(task.id)
      setPendingPins((current) => {
        const next = new Set(current)
        next.delete(task.id)
        return next
      })
    }
  }

  async function openTaskVisit(requestedId: string, messageId?: string, signal?: AbortSignal, mode: 'visit' | 'inspect' = 'visit') {
    const client = connectedClient
    const requested = taskState?.sessions.find((task) => task.id === requestedId)
    const selected = requested && taskState && !messageId
      ? bossLinkTarget(requested, taskState.sessions, chats) : requested
    if (!client || !selected || signal?.aborted || connectedClientRef.current !== client) return
    if (selected.side_chat_of && taskState) {
      const parent = taskState.sessions.find(row => row.id === selected.side_chat_of)
      if (!parent || parent.archived_at != null || parent.side_chat_of || !ownsSideChat(parent, selected)) return false
      const boss = bossPanelOwner(chats.state.panels, parent.id, chatRows, taskState.sessions)
      const scope = boss?.scope ?? 'task:' + parent.id
      navigationVersion.current++
      if (panelScope !== scope || selectedTaskId !== parent.id || githubPageOpen || projectFile) {
        setFocusedProjectId(null)
        setSearchLanding(null)
        setSelectedTaskId(parent.id)
      }
      revealEmployee(sideChatTab(scope, daemonIdentity, parent, selected, sideLabel, true, messageId))
      return true
    }
    const employee = employeePanelTarget(desktopPreferences.employeeChatsInBossPanel, chats.state.panels,
      chatRows, taskState?.sessions ?? [], selected.id, chats.state.recipients[selected.id]?.identity.name, messageId)
    if (employee) {
      navigationVersion.current++
      if (panelScope !== employee.tab.scope || selectedTaskId !== employee.bossId || githubPageOpen || projectFile) {
        setFocusedProjectId(null)
        setSearchLanding(null)
        setSelectedTaskId(employee.bossId)
      }
      revealEmployee(employee.tab)
      return true
    }
    const inspection = mode === 'inspect' || selected.boss_managed ? localInspectionFor(selected) : undefined
    if (selected.archived_at != null && (selected.friend_peer_id || selected.side_chat_of)) return
    const version = ++navigationVersion.current
    const current = () => !signal?.aborted && navigationVersion.current === version &&
      connectedClientRef.current === client
    const id = selected.id
    if (selected.archived_at != null && !inspection) {
      try {
        const restored = await undoTaskArchive(
          {
            client,
            daemon: daemonIdentity,
            clientId: sidebarClientId.current,
            generation: () => ++sidebarGeneration.current,
            // Finish an accepted workspace restore even if navigation moves on.
            current: () => connectedClientRef.current === client,
          },
          selected,
        )
        if (connectedClientRef.current !== client) return
        setTaskState((previous) =>
          previous
            ? {
                ...previous,
                sessions: previous.sessions.map((item) => (item.id === id ? restored : item)),
              }
            : previous,
        )
        refreshWorkspace.current?.()
      } catch (cause) {
        if (current()) {
          setWorkspaceError(
            cause instanceof Error ? cause.message : 'Could not restore the archived task.',
          )
          refreshWorkspace.current?.()
        }
        return
      }
    }
    if (!current()) return
    if (focusedProjectId !== selected.project_id) setFocusedProjectId(null)
    setSearchLanding(messageId ? { taskId: id, messageId, key: crypto.randomUUID() } : null)
    setSelectedTaskId(id, inspection)
    return true
  }

  function copyTaskDirectories(path: string | null) {
    if (!path) {
      setWorkspaceError('The task working directory is unavailable.')
      return
    }
    void One.Clipboard.setString(path)
      .then((copied) => {
        if (!copied) setWorkspaceError('Could not copy the task working directory.')
      })
      .catch(() => setWorkspaceError('Could not copy the task working directory.'))
  }

  useEffect(() => {
    if (transcriptFindOpen) return
    setTranscriptFind(null)
    setLiveFindLanding(null)
  }, [transcriptFindOpen])

  useEffect(() => {
    if (!transcriptFindOwner || commandPaletteOpen || fileFinderOpen || remoteFinderOpen ||
        finderProjectPickerOpen || projectPickerOpen || imageViewerOpen || daemonSettings ||
        githubPageOpen || focusedTerminalId) return
    const keys = transcriptFindShortcuts(desktopShortcutProfile())
    const onKeyDown = (raw: Event) => {
      const event = raw as KeyboardEvent
      const action = keys.match(event, transcriptFindOpen)
      if (!action) return
      if (remoteTerminalFocused.current || !transcriptFindOwner.client.connected ||
          document.querySelector('dialog[open], [role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]')) {
        keys.reset()
        return
      }
      event.preventDefault()
      if (action === 'find-next' || action === 'find-previous') {
        moveTranscriptMatch.current?.(action === 'find-next' ? 1 : -1)
      } else if (action === 'find') {
        const body = remoteSelected ? remoteTranscriptBody : transcriptBody
        const selection = (
          window as unknown as { getSelection?: () => TranscriptSelection | null }
        ).getSelection?.()
        const seed = selectedTranscriptQuery(
          selection ?? null,
          body.current?.querySelector('[data-annotation-transcript]') ?? null,
        )
        if (transcriptFindOpen && (!seed || seed === transcriptFindInput.current?.value)) {
          transcriptFindInput.current?.focus()
          transcriptFindInput.current?.select()
        } else {
          setTranscriptFind({
            owner: transcriptFindOwner,
            initialQuery: seed ?? lastFind.query,
            revision: (transcriptFind?.revision ?? 0) + 1,
            previousFocus: transcriptFindOpen
              ? transcriptFind.previousFocus
              : document.activeElement as HTMLElement | null,
          })
        }
      }
    }
    document.addEventListener('keydown', onKeyDown)
    window.addEventListener('blur', keys.reset)
    return () => {
      document.removeEventListener('keydown', onKeyDown)
      window.removeEventListener('blur', keys.reset)
    }
  }, [
    daemonSettings,
    githubPageOpen,
    focusedTerminalId,
    transcriptFindOwner,
    transcriptFindOpen,
    transcriptFind,
    lastFind,
    remoteSelected,
    commandPaletteOpen,
    fileFinderOpen,
    remoteFinderOpen,
    finderProjectPickerOpen,
    projectPickerOpen,
    imageViewerOpen,
  ])

  function canToggleFileFinder() {
    if (((!remoteSelected || selectedTerminalId) && (!connectedClient || phase !== 'connected')) ||
        projectPickerOpen || imageViewerOpen) return false
    return !!(fileFinderOpen || remoteFinderOpen || finderProjectPickerOpen || commandPaletteOpen ||
      !document.querySelector('[role="dialog"], [role="alertdialog"], [role="menu"]'))
  }

  function closeTerminalFinder() {
    setFileFinderOpen(false)
    if (currentTerminalFinder()) {
      setTerminalFocusRequest((current) => current + 1)
    }
  }

  // A pending file lookup must not select over a newer panel or overlay.
  const bossFileVisit = useMemo(() => ({}), [
    localBoss?.scope, selectedTask?.id, activeTab?.id, mode, githubPageOpen, projectFile,
    finderProjectPickerOpen, daemonSettings,
  ])
  const bossFileVisitRef = useRef(bossFileVisit)
  bossFileVisitRef.current = bossFileVisit
  function withBossFiles(open: (files: BossWorkspace, current: () => boolean) => void | Promise<void>) {
    if (!localBoss || !selectedTask || !connectedClient) return
    const request = ++finderProjectRequest.current
    const visit = navigationVersion.current
    const generation = terminalHomeGeneration.current
    const current = () => bossFileVisitRef.current === bossFileVisit &&
      request === finderProjectRequest.current && visit === navigationVersion.current &&
      terminalHomeMounted.current && generation === terminalHomeGeneration.current &&
      connectedClientRef.current === connectedClient && connectedClient.connected &&
      selectedTaskRef.current?.id === selectedTask.id && chats.state.panels?.scope === localBoss.scope
    void (async () => {
      if (!current()) return
      const ready = bossWorkspace || await restoreBossFiles(connectedClient, selectedTask, localBoss.identity, current)
      if (!current()) return
      const files = ready && bossFiles(connectedClient, localBoss.identity, localBoss.scope)
      if (!files) return setWorkspaceError('The Boss files folder is unavailable.')
      await open(files, current)
    })().catch(() => {
      if (current()) setWorkspaceError('The Boss files folder is unavailable.')
    })
  }

  function followTranscriptLink(target: string, resolved = false) {
    const local = daemonConfig.kind === 'unconfigured'
    function follow(file: ReturnType<typeof transcriptFileLink>) {
      if (file.kind === 'file') return openTranscriptFile(file)
      if (file.kind === 'reveal') return revealWorkspacePath(file.path)
      if (file.kind === 'blocked') return setWorkspaceError('This file is on the daemon host.')
      void One.Linking.open(target).catch(console.error)
    }
    if (!localBoss || !connectedClient || !transcriptFilePath(target))
      return follow(transcriptFileLink(gitCwd, target, local, resolved))
    withBossFiles(async (files, current) => {
      const link = await bossTranscriptLink(connectedClient, files, target, local, resolved, current)
      if (!link || !current()) return
      if (link.kind !== 'document') return follow(link)
      setPanelTabs(state => openBossFile(state, panelScope, files.owner, link.target))
      setMode(undefined)
    })
  }

  function toggleFileFinder() {
    if (remoteSelected && !selectedTerminalId) {
      if (!remoteFinderCurrentVisit()) {
        setWorkspaceError('The remote task workspace is unavailable.')
        return
      }
      if (!remoteFinderOpen) fileFinderPreviousFocus.current = document.activeElement as HTMLElement | null
      setCommandPaletteOpen(false)
      setRemoteFinderOpen((open) => !open)
      return
    }
    if (finderProjectPickerOpen) {
      finderProjectRequest.current++
      setFinderProjectConnecting(false)
      setFinderProjectPickerOpen(false)
      fileFinderPreviousFocus.current?.focus()
      return
    }
    if (!fileFinderOpen)
      fileFinderPreviousFocus.current = commandPaletteOpen
        ? null
        : (document.activeElement as HTMLElement | null)
    setCommandPaletteOpen(false)
    if (selectedTerminalId) {
      if (fileFinderOpen) closeTerminalFinder()
      else if (currentTerminalFinder()) setFileFinderOpen('terminal')
      else setWorkspaceError('The terminal working directory is unavailable.')
      return
    }
    if (finderProject && !finderProjectConnected()) {
      finderProjectRequest.current++
      setFinderProjectError(null)
      setFinderProjectPickerOpen('files')
      return
    }
    if (!finderProject && localBoss && selectedTask && connectedClient) {
      if (fileFinderOpen) return setFileFinderOpen(false)
      withBossFiles(() => setFileFinderOpen({ boss: localBoss.scope }))
      return
    }
    if (!finderCwd) {
      if (finderProjects.length) {
        finderProjectRequest.current++
        setFinderProjectError(null)
        setFinderProjectPickerOpen('files')
      }
      else setWorkspaceError('Add a project to search its files.')
      return
    }
    setFileFinderOpen((open) => open ? false : 'workspace')
  }

  // A remote draft can be selected before its composer publishes a file finder.
  // Resolve its owner from selection so consecutive links stay on the same host.
  const remoteDestination = !focusedProject && !selectedTerminalId && remoteSelected
    ? remoteWorkspace?.catalogs.selectedRemoteProject()
    : null

  const localDraftProjectId = focusedProject?.id ?? selectedTask?.project_id ??
    (remoteSelected ? undefined : lastDesktopProjectId ?? undefined)

  function newTaskFromSelection(linkedPrompt?: string, incognito = false) {
    if (remoteDestination) {
      const { hostId, identity, projectId } = remoteDestination
      if (!startRemoteProjectDraft(hostId, identity, projectId, { linkedPrompt, incognito }))
        setWorkspaceError('Could not start a task in the remote project.')
      else remoteFocus.current?.()
      return
    }
    const project = focusedProject ?? projects.find((item) => item.id === localDraftProjectId)
    if (linkedPrompt && ((remoteSelected && !focusedProject && !selectedTerminalId) ||
        (localDraftProjectId && !project))) {
      setWorkspaceError('Could not confirm the draft destination. Open the link again in the intended project.')
      return
    }
    if (project && (!isProjectlessPath(project.path, taskState?.projectlessRoot) ||
        (linkedPrompt && draftTask?.project_id === project.id &&
          !preparedDrafts.current.has(draftTask.id) && !remoteSelected)))
      startDraft(project.id, true, { linkedPrompt, incognito })
    else return startProjectless(true, linkedPrompt, incognito)
  }

  function newTaskCommand(terminalId?: string) {
    setDaemonSettings(null)
    const standalone = selectedTerminalId || (terminalId && !remoteSelected && standaloneDock)
    if (!standalone && githubPage !== 'projects') {
      if (remoteSelected && !remoteDestination) return openTaskProjectPicker()
      return newTaskFromSelection()
    }
    let project = browserProject
    if (standalone) {
      const pane = terminalFileRoot(standalone, paneGroups, terminals, paneZoom, terminalId ?? paneFocus)
      const item = pane && terminals.find(row => row.id === pane.pane)
      if (!pane || !item || (terminalId && pane.pane !== terminalId) || !paneClient(item)?.connected)
        return pushNotice('The terminal or daemon connection changed.')
      project = terminalTaskProject(browserProjects, pane.path, item.remote?.hostId)
    }
    if (!project) return openTaskProjectPicker()
    const destination = project.remote ? remoteGithubDestination(project, remoteWorkspace?.catalogs) : localGithub
    try {
      openProjectDraft({ projectId: project.id, cwd: project.path }, destination)
      if (project.remote || focusedProjectId !== project.id) setFocusedProjectId(null)
      if (standaloneDock) setStandaloneDock(null)
      if (project.remote) remoteFocus.current?.()
    } catch (cause) {
      pushNotice(cause instanceof Error ? cause.message : 'Could not start a task.')
    }
  }

  function newIncognitoTaskFromSelection(confirmed = false) {
    if (!connectedClient?.connected) return
    if (!confirmed && !incognitoDisclosureAcknowledged()) {
      setProjectIncognitoDisclosure({ client: connectedClient, visit: navigationVersion.current, chooseProject: false })
      return
    }
    const remote = remoteRow?.target ?? activeRemoteDraft
    if (remote) {
      if (!startRemoteProjectDraft(remote.hostId, remote.identity, remote.projectId, { incognito: true }))
        setWorkspaceError('Could not start a temporary task in the remote project.')
      return
    }
    return newTaskFromSelection(undefined, true)
  }

  const [localLinkUpdates] = useState(() => new Set<LocalTaskUpdate>())
  useEffect(() => {
    if (!taskState) return
    for (const update of localLinkUpdates) update(taskState.sessions, openLocalTranscriptTaskLink)
  }, [taskState, localLinkUpdates])

  const [pendingDesktopLinks, setPendingDesktopLinks] = useState<DesktopLink[]>([])
  const linkDrafts = remoteDestination ? remoteDraftStore(remoteDestination.identity) : drafts$
  const draftLoadStatus = useSnapshot(linkDrafts).status
  const linkProjectId = remoteDestination?.projectId ?? localDraftProjectId
  const linkSelection = useRef<DesktopLink['expectedDraft']>(undefined)
  linkSelection.current = taskState && connectedClient
    ? { store: linkDrafts, projectId: linkProjectId }
    : undefined
  const handleDesktopURL = useCallback((target?: string) => {
    const link = target && desktopDeepLink(target)
    if (!link) return
    revealVisit()
    const destination = linkSelection.current
    setPendingDesktopLinks((pending) => enqueueDesktopLink(pending, link, destination ?? undefined))
  }, [revealVisit])
  useEffect(() => desktopLinks.listen(One.Linking, handleDesktopURL), [handleDesktopURL])
  useEffect(() => {
    if (desktopWindow.state.focused) desktopLinks.focus(handleDesktopURL)
  }, [desktopWindow.state.focused, handleDesktopURL])
  const desktopOpenURL = useMemo(() => desktopLinks.desktopCallback(handleDesktopURL), [handleDesktopURL])
  useAppEvent('openURL', desktopOpenURL)
  const pendingDesktopLink = pendingDesktopLinks[0]
  const processingDesktopLink = useRef<typeof pendingDesktopLink | null>(null)
  const desktopLookup = useRef<AbortController | null>(null)
  useEffect(() => () => {
    desktopLookup.current?.abort()
    desktopLookup.current = null
    if (processingDesktopLink.current?.kind === 'task') processingDesktopLink.current = null
  }, [pendingDesktopLink])
  useEffect(() => {
    if (!pendingDesktopLink || processingDesktopLink.current === pendingDesktopLink ||
        !taskState || !connectedClient || projectlessPending) return
    if (pendingDesktopLink.kind === 'new-task' && pendingDesktopLink.prompt) {
      const destination = { store: linkDrafts, projectId: linkProjectId }
      const readiness = linkedDraftReadiness(
        destination, draftLoadStatus, pendingDesktopLink.expectedDraft,
      )
      if (pendingDesktopLink.expectedDraft === undefined) {
        setPendingDesktopLinks((pending) =>
          pending[0] === pendingDesktopLink ? bindWaitingPrompts(pending, destination) : pending,
        )
        return
      }
      if (readiness === 'wait') return
      if (readiness !== 'ready') {
        setWorkspaceError(readiness === 'changed' || pendingDesktopLink.expectedDraft === null
          ? 'Could not confirm the draft destination. Open the link again in the intended project.'
          : 'Could not load drafts. Open the link again when drafts are available.')
        setPendingDesktopLinks((pending) => pending[0] === pendingDesktopLink ? pending.slice(1) : pending)
        return
      }
    }
    if (pendingDesktopLink.kind === 'task' && pendingDesktopLink.taskId &&
        !remoteWorkspace && !remoteStartupFailed &&
        !taskState.sessions.some((task) => task.id === pendingDesktopLink.taskId)) return
    processingDesktopLink.current = pendingDesktopLink
    // A launch URL may arrive after the saved overlay has already mounted.
    dismissRestoredSettings()
    const lookup = pendingDesktopLink.kind === 'task' ? new AbortController() : null
    desktopLookup.current = lookup
    void (async () => {
      let opened: Awaited<ReturnType<typeof openDesktopTaskLink>>
      try {
        if (pendingDesktopLink.kind === 'new-task')
          opened = await newTaskFromSelection(pendingDesktopLink.prompt)
        else opened = await openDesktopTaskLink(pendingDesktopLink, lookup?.signal)
      } catch (cause) {
        if (!lookup?.signal.aborted)
          setWorkspaceError(cause instanceof Error ? cause.message : 'Could not open the desktop link.')
      } finally {
        if (!lookup?.signal.aborted)
          setPendingDesktopLinks((pending) => finishDesktopLink(pending, pendingDesktopLink, opened))
      }
    })()
  }, [
    pendingDesktopLink, taskState, connectedClient, draftLoadStatus, projectlessPending,
    remoteWorkspace, remoteStartupFailed, remoteSelected, linkDrafts, linkProjectId,
  ])

  async function openDesktopTaskLink(link: { taskId?: string; messageId?: string }, signal?: AbortSignal) {
    if (!link.taskId || taskState?.sessions.some((task) => task.id === link.taskId)) {
      return openLocalTranscriptTaskLink(link, signal)
    }

    if (!remoteWorkspace) {
      return openLocalTranscriptTaskLink(link, signal)
    }
    const { catalogs, remotes } = remoteWorkspace
    const owners = new Map(Object.keys(catalogs.hosts).map((id) => [id, catalogs.identityFor(id)]))
    const remoteMatches = () => Object.entries(catalogs.hosts).flatMap(([hostId, host]) => {
      const identity = catalogs.identityFor(hostId)
      const catalog = host.catalog
      if (!identity || identity !== owners.get(hostId) || !catalog) return []
      if (!('type' in catalog)) {
        const cached = catalog.sessions.find(row => row.id === link.taskId)
        return cached ? [{ ...remoteTaskVisit(hostId, identity, cached), cached: true }] : []
      }
      const task = catalog.sessions.find(row => row.id === link.taskId)
      if (!task) return []
      const owner = chatHosts.find(row => row.hostId === hostId && row.identity === identity)
      const linked = !link.messageId && owner && ownsChatHost(remotes, owner)
        ? bossLinkTarget(task, catalog.sessions, owner.chats) : task
      return [{ ...remoteTaskVisit(hostId, identity, linked), cached: false }]
    })
    let matches = remoteMatches()
    if (!matches.length) {
      const visit = navigationVersion.current
      const local = await waitForLinkedTask(remotes, link.taskId, signal, localLinkUpdates)
      if (signal?.aborted || navigationVersion.current !== visit || workspaceCatalogs.current !== catalogs ||
          connectedClientRef.current !== connectedClient) return
      if (local) return local(link, signal)
      matches = remoteMatches()
    }
    if (matches.length > 1) {
      setWorkspaceError('This task link matches tasks on multiple remote hosts.')
      return
    }
    let target = matches[0]
    if (!target) {
      return openLocalTranscriptTaskLink(link, signal)
    }
    if (target.cached) {
      const { hostId, identity } = target
      const visit = navigationVersion.current
      const current = () => !signal?.aborted && navigationVersion.current === visit &&
        workspaceCatalogs.current === catalogs && connectedClientRef.current === connectedClient &&
        catalogs.identityFor(hostId) === identity
      try {
        await remotes.connect(hostId, true)
      } catch {
        if (current()) setWorkspaceError('Could not connect to this remote task.')
        return
      }
      if (!current()) return
      const confirmed = remoteMatches()
      if (confirmed.length > 1) {
        setWorkspaceError('This task link matches tasks on multiple remote hosts.')
        return
      }
      const match = confirmed[0]
      if (!match || match.cached || match.identity !== identity) {
        setWorkspaceError(remotes.clientFor(hostId)
          ? desktopText(desktopPreferences.locale, 'errors.task_link_unknown')
          : 'Could not connect to this remote task.')
        return
      }
      target = match
    }
    setFocusedProjectId(null)
    if (await openRemoteTask(target, link.messageId, signal))
      return { store: remoteDraftStore(target.identity), projectId: target.projectId }
  }

  async function openLocalTranscriptTaskLink({ taskId, messageId }: {
    taskId?: string
    messageId?: string
  }, signal?: AbortSignal) {
    const task = taskId && taskState?.sessions.find((item) => item.id === taskId)
    if (!task) {
      setWorkspaceError(desktopText(desktopPreferences.locale, 'errors.task_link_unknown'))
      return
    }
    if (await openTaskVisit(task.id, messageId, signal))
      return { store: drafts$, projectId: task.project_id }
  }

  const paletteAttention = commandPaletteOpen
    ? remoteAttention(remoteWorkspace?.catalogs, remoteDates.targets)
    : undefined
  function attentionTarget(mode: 'preview' | 'next' | 'park') {
    const remote = paletteAttention ?? remoteAttention(remoteWorkspace?.catalogs, remoteDates.targets)
    const local = new Map(taskState?.sessions.map((task) => [task.id, task]))
    const tasks = visibleSidebarIds(true).flatMap((id) => {
      const task = remote.tasks.get(id) ?? local.get(id)
      return task && !draftTasks[id] ? [task] : []
    })
    return attentionNavigation.next(
      tasks,
      [...projects, ...remote.projects],
      { ...unseen.watermarks, ...remote.watermarks },
      remoteSelected ?? selectedTaskId,
      desktopPreferences,
      mode,
    )
  }

  function markRemoteUnread() {
    if (!remoteRow || !remoteSelected || !remoteReplies ||
      remoteWorkspace?.catalogs.identityFor(remoteRow.target.hostId) !== remoteRow.target.identity) return
    attentionNavigation.forget(remoteSelected)
    remoteReplies.markUnread(remoteRow.task as AgentSession)
    showTaskToast(1, 'marked as unread')
  }

  function markUnread(tasks: readonly AgentSession[], notify = true) {
    if (!tasks.length) return
    for (const task of tasks) attentionNavigation.forget(task.id)
    unseen$.markManyUnread(tasks)
    if (notify) showTaskToast(tasks.length, 'marked as unread')
  }

  const queueArchiveCleanup = useArchiveCleanup(
    terminalCloseScope,
    daemonIdentity,
    connectedClient,
    taskState,
    selectedTaskId,
    terminals,
    terminalStorage,
    checkpoints.ensure,
    setWorkspaceError,
  )
  const archive = useTaskArchive(
    connectedClient,
    taskState?.sessions,
    taskToast.archive && !recoveryWarnings.length,
    daemonIdentity,
    sidebarClientId.current,
    () => ++sidebarGeneration.current,
    () => followUps$,
    queueArchiveCleanup,
    (saved, undo, remote, sweep, count) => {
      if (!undo && !sweep && saved.length) taskHistory.removeTasks(saved.map(task => task.id), remote)
      if (remote) {
        if (saved.length && !sweep && !undo) showTaskToast(count, 'archived')
        return
      }
      refreshWorkspace.current?.()
      if (!saved.length) return
      const changed = new Map(saved.map((task) => [task.id, task]))
      setTaskState((state) =>
        state
          ? { ...state, sessions: state.sessions.map((task) => changed.get(task.id) ?? task) }
          : state,
      )
      const selected = selectedTaskRef.current
      if (!undo && selected && changed.has(selected.id) && !selectedTerminalRef.current) {
        const rows = visibleSidebarIds()
        const index = rows.indexOf(selected.id)
        const next = [...rows.slice(index + 1), ...rows.slice(0, Math.max(index, 0)).reverse()]
          .find((id) => !changed.has(id) && (!sweep || !taskState?.sessions.some((task) => task.id === id && isDormant(task))))
        navigationVersion.current++
        if (next) setSelectedTaskId(next)
        else newTaskFromSelection()
      }
      setBatch(emptySelection)
      if (!sweep && !undo) showTaskToast(count, 'archived')
    },
  )

  async function undoArchive(source: 'toast' | 'palette') {
    const version = navigationVersion.current
    const result = await archive.undo?.()
    if (!result || connectedClientRef.current !== connectedClient) return
    const { saved, requested, remoteOwner } = result
    if (remoteOwner && workspaceCatalogs.current?.identityFor(remoteOwner.hostId) !== remoteOwner.identity)
      return
    setTaskToast(current => {
      if (current.version !== taskToast.version || (current.message && !current.archive)) return current
      const message = saved.length > 1
        ? desktopText(desktopPreferences.locale, 'session.unarchived_many', { count: saved.length })
        : ''
      return { message, version: current.version + 1, archive: false }
    })
    const task = archiveUndoDestination(source, requested, saved)
    if (task && version === navigationVersion.current) visitRestoredTask(task, remoteOwner)
  }

  const archivedSources = useMemo(
    () => daemonSettings ? connectedTaskCatalogs() : [],
    [daemonSettings, connectedClient, taskState?.sessions, remoteWorkspace, allRemoteRows, remoteProjectCatalogs],
  )
  async function unarchiveFromPalette(row: PaletteArchive) {
    try {
      const target = await resolvePaletteArchive(row, connectedTaskCatalogs, remoteWorkspace?.remotes)
      await changeArchived(target, 'restore')
    } catch (cause) {
      if (connectedClientRef.current === connectedClient)
        setWorkspaceError(cause instanceof Error ? cause.message : 'Could not restore the archived task.')
    }
  }
  async function changeArchived(
    { source, task }: Pick<ArchivedRow, 'source' | 'task'>,
    action: 'restore' | 'remove',
  ) {
    if (!source.current()) throw new Error('The archive connection changed.')
    const host = source.hostId
    const identity = host ? remoteWorkspace?.catalogs.identityFor(host) : undefined
    if (host && !identity) throw new Error('The remote connection changed.')
    if (action === 'restore') {
      const remote = host && identity && remoteWorkspace
        ? remoteWorkspace.catalogs.archives.forTask(remoteTaskVisit(host, identity, task)) : undefined
      if (!await archive.restore(task, remote)) throw new Error('Could not restore the archived task.')
      if (source.current()) setTaskToast(({ version }) => ({
        version: version + 1,
        archive: false,
        message: desktopText(desktopPreferences.locale, 'session.unarchived'),
        restored: { hostId: host, client: source.client, projectId: task.project_id, taskId: task.id },
      }))
      return
    }
    try {
      await removeArchivedTask({
        client: source.client, current: source.current,
        clientId: sidebarClientId.current, generation: () => ++sidebarGeneration.current,
      }, task)
      if (!source.current()) return
      archive.forgetRemoved(task, identity ?? undefined)
      taskHistory.removeTasks([task.id], host && identity ? { hostId: host, identity } : undefined)
      if (host) {
        if (source.selected() === task.id) remoteWorkspace?.catalogs.selection.clear()
      } else {
        setTaskState(state => state && ({
          ...state, sessions: state.sessions.filter(row => row.id !== task.id && row.side_chat_of !== task.id),
        }))
        if (source.selected() === task.id) setSelectedTask(null)
      }
    } finally {
      if (source.current()) {
        if (host) await remoteWorkspace?.remotes.connect(host)
        else refreshWorkspace.current?.()
      }
    }
  }

  const cancellingEmployee = useRef(false)
  async function archiveRosterRow(row: MemberRow, host?: RemoteChatHost) {
    const { employee, task, id } = row
    const client = host ? host.client : connectedClient
    const owner = host ? host.chats : chats
    const current = () => host
      ? !!remoteWorkspace && workspaceCatalogs.current === remoteWorkspace.catalogs &&
        ownsChatHost(remoteWorkspace.remotes, host)
      : connectedClientRef.current === client
    if (archive.working || cancellingEmployee.current) return
    if (!client?.connected || !current()) return pushNotice(desktopText(desktopPreferences.locale, 'errors.daemon_disconnected'))
    function dismiss() {
      const key = JSON.stringify([host?.hostId ?? null, id])
      setDismissedEmployees(previous => new Set(previous).add(key))
      try {
        dismissEmployee(localStorage, dismissalKey(desktopPreferencesOwner), key)
      } catch {
        pushNotice('Could not save the employee sidebar preference.')
      }
    }
    if (employee?.expired) {
      const latest = owner.state.roster?.employees.find(member => member.sessionId === id)
      if (latest?.expired && latest.identity.id === employee.identity.id) dismiss()
      return
    }
    if (employee && employee.state !== 'queued') return
    const stop = employee ? async () => {
      cancellingEmployee.current = true
      try {
        await cancelQueuedEmployee(client, employee, current)
        dismiss()
      } finally {
        cancellingEmployee.current = false
        if (current()) owner.refresh()
      }
    } : undefined
    if (!task) {
      try {
        await stop?.()
      } catch (cause) {
        pushNotice(cause instanceof Error ? cause.message : 'Could not cancel the queued employee.')
      }
      return
    }
    const scope: RosterArchive = employee
      ? { type: 'cancelled', employeeId: employee.identity.id } : { type: 'plan' }
    if (host) retireRemoteTask(task, remoteTaskVisit(host.hostId, host.identity, task), false, scope, stop)
    else await archive.archiveRoster(task, scope, undefined, stop)
  }

  function archiveRemoteTask(task: AgentSession, target: Parameters<WorkspaceCatalogs['archives']['forTask']>[0]) {
    retireRemoteTask(task, target, false)
  }

  function sweepRemoteTask(task: AgentSession, target: Parameters<WorkspaceCatalogs['archives']['forTask']>[0]) {
    retireRemoteTask(task, target, true)
  }

  function retireRemoteTask(task: AgentSession, target: Parameters<WorkspaceCatalogs['archives']['forTask']>[0],
    sweep: boolean, roster?: RosterArchive, before?: () => Promise<void>) {
    if (!remoteWorkspace) return
    const { catalogs } = remoteWorkspace
    const version = navigationVersion.current
    const id = JSON.stringify([target.hostId, target.sessionId])
    const rows = remoteSelected === id ? visibleSidebarIds(true) : []
    const index = rows.indexOf(id)
    const candidates = index < 0 ? rows : [...rows.slice(index + 1), ...rows.slice(0, index).reverse()]
    const next = candidates.find((candidate) => {
      if (!sweep) return true
      const row = remoteDates.targets.get(candidate)?.task ?? taskState?.sessions.find((item) => item.id === candidate)
      return !row || !sidebarTaskDormant(row as AgentSession, Math.floor(Date.now() / 1000), desktopPreferences.dormantAfterDays)
    })
    const operation = sweep
      ? archive.sweepRemote(task, catalogs.archives.forTask(target, { days: desktopPreferences.dormantAfterDays }), desktopPreferences.dormantAfterDays)
      : roster ? archive.archiveRoster(task, roster, catalogs.archives.forTask(target), before)
      : archive.archiveRemote(task, catalogs.archives.forTask(target))
    void operation.then((saved) => {
      if (!saved || remoteSelected !== id || navigationVersion.current !== version ||
        selectedTerminalRef.current ||
        catalogs.identityFor(target.hostId) !== target.identity) return
      const selected = catalogs.selection.state
      if (selected.sessionId) {
        if (!sweep || selected.hostId !== target.hostId || selected.sessionId !== target.sessionId) return
        catalogs.selection.clear()
      }
      if (!next) return void newTaskFromSelection()
      const remote = remoteDates.targets.get(next)
      if (remote) return selectRemoteTask(remote.target)
      navigationVersion.current++
      setSelectedTaskId(next)
    })
  }

  function showTaskToast(count: number, action: string) {
    const message = action === 'archived'
      ? desktopText(desktopPreferences.locale, count === 1 ? 'session.archived' : 'session.archived_many', { count })
      : count === 1 ? `Task ${action}.` : `${count} tasks ${action}.`
    setTaskToast(({ version }) => ({ message, version: version + 1, archive: action === 'archived' }))
  }

  async function toggleBatchPins(tasks: readonly AgentSession[], notify = false) {
    const client = connectedClientRef.current
    if (!client?.connected || tasks.some((task) => pinRequests.current.has(task.id))) return
    const { pin, changed } = await applySidebarPins(tasks, async (task) => {
      if (client !== connectedClientRef.current || !client.connected) return
      return toggleTaskPin(task, false)
    })
    if (changed && client === connectedClientRef.current) {
      refreshWorkspace.current?.()
      if (notify) showTaskToast(changed, pin ? 'pinned' : 'unpinned')
    }
  }

  function goToNextUnread(park = false) {
    if (park && batchTasks.length) return
    if (park && viewedTask && attentionNavigation.shouldMarkOnDeparture(viewedTask.id))
      markUnread([viewedTask])
    if (park && remoteSelected && attentionNavigation.shouldMarkOnDeparture(remoteSelected))
      markRemoteUnread()
    const target = attentionTarget(park ? 'park' : 'next')
    if (!target) return newTaskFromSelection()
    const remote = remoteDates.targets.get(target)
    if (remote) return selectRemoteTask(remote.target)
    navigationVersion.current++
    setSelectedTaskId(target)
  }
  const nextUnreadRef = useRef(goToNextUnread)
  nextUnreadRef.current = goToNextUnread
  const pasteSubmitWords = desktopPreferences.pasteSubmitEnabled ? desktopPreferences.pasteSubmitWords : null
  function capturePasteAdvance() {
    const version = navigationVersion.current
    return () => {
      if (navigationVersion.current === version && !selectedTerminalRef.current)
        nextUnreadRef.current()
    }
  }
  const openPastedTextPanel: OpenPastedTextPanel = (client, source, current, restoreFocus) => {
    if (!client.connected || !current()) return
    const version = navigationVersion.current
    setProjectFile(null)
    const id = crypto.randomUUID()
    setPanelTabs(state => openPastedTab(state, {
      id, kind: 'paste', scope: panelScope, client, source, restoreFocus,
      current: () => client.connected && navigationVersion.current === version && current(),
    }))
    setMode(undefined)
  }

  function navigateWorkspace(action: NavigationAction) {
    if (isTaskAction(action)) return runTaskShortcut(action)
    if (action === 'back' || action === 'next') {
      moveHistory(action === 'back' ? -1 : 1)
      return true
    }
    const id = visibleSidebarIds(true)[Number(action.slice('sidebar.'.length)) - 1]
    if (!id) return false
    const remote = remoteDates.targets.get(id)
    if (remote) selectRemoteTask(remote.target)
    else {
      navigationVersion.current++
      setSelectedTaskId(id)
    }
    return true
  }

  function runTaskShortcut(action: TaskAction | 'copy-directory') {
    if (phase !== 'connected' || !connectedClient?.connected || connectedClientRef.current !== connectedClient)
      return false
    if (action === 'previous-turn' || action === 'next-turn') {
      const binding = turnHandle.current
      if (!binding || binding.owner !== pageScope || selectedTerminalId || focusedTerminalId ||
          remoteTerminalFocused.current || daemonSettings || githubPageOpen || projectFile ||
          showWatch) return false
      binding.move(action)
      return true
    }
    const remote = !!remoteSelected && !selectedTerminalId
    const destination = taskShortcutTarget(
      action, batch.ids.size, batchTasks,
      action === 'copy-directory' && !selectedTerminalId ? draftTask ?? viewedTask : viewedTask,
      remote,
      remote ? !!remoteTerminalFocused.current : !!focusedTerminalId,
    )
    if (!destination) return false
    if (destination === 'next' || destination === 'park') {
      goToNextUnread(destination === 'park')
      return true
    }
    if (action === 'archive' && !archive.working) {
      const host = destination === 'remote' ? selectedChatHost : undefined
      const task = destination === 'remote' ? remoteRow?.task : destination.length === 1 ? destination[0] : undefined
      if (task?.planning && task.boss_managed) {
        if (destination === 'remote' && (!host || remoteRow?.status)) return false
        const roster = host ? remoteMembers.get(host.hostId) : localMembers
        const row = roster?.rows.find(item => item.group === 'planning' && item.id === task.id)
        if (!row) return false
        void archiveRosterRow(row, host)
        return true
      }
    }
    if (action === 'copy-directory') {
      if (destination !== 'remote') {
        copyTaskDirectories(taskDirectoryText(destination, projectsById))
      } else if (activeRemoteDraft?.current()) {
        copyTaskDirectories(activeRemoteDraft.scope.cwd)
      } else if (remoteRow && remoteWorkspace) {
        copyTaskDirectories(remoteWorkspace.catalogs.remoteTaskDirectory(remoteRow.target))
      } else return false
      return true
    }
    if (destination === 'remote') {
      if (!remoteRow || !remoteWorkspace) return false
      const { target, task } = remoteRow
      const { catalogs } = remoteWorkspace
      if (catalogs.identityFor(target.hostId) !== target.identity) return false
      if (action === 'unread') markRemoteUnread()
      else if (action === 'pin') {
        void catalogs.changeRemotePlacement(target, task.metadata_revision ?? 0, { kind: 'pin' })
          .then(result => {
            if (result) showTaskToast(1, result)
          })
          .catch(error => {
            setWorkspaceError(error instanceof Error ? error.message : 'Could not update the task pin.')
          })
      } else if (action === 'archive' && !remoteRow.status && archivableTask(task as AgentSession))
        archiveRemoteTask(task as AgentSession, target)
      else return false
      return true
    }
    if (action === 'unread') markUnread(destination)
    else if (action === 'pin') void toggleBatchPins(destination, true)
    else if (action === 'archive' && destination.every(archivableTask)) archive.archive(destination)
    else return false
    return true
  }

  const fileKeys = useRef<ReturnType<typeof fileShortcuts> | null>(null)
  const checkKeys = useRef<ReturnType<typeof doubleCheckKeys> | null>(null)
  const matchComposer = useRef<ReturnType<typeof composerMatcher> | null>(null)
  useEffect(() => {
    const keys = fileShortcuts(desktopShortcutProfile())
    fileKeys.current = keys
    const bindings = desktopComposerShortcuts()
    const reset = () => {
      keys.reset()
      checkKeys.current = doubleCheckKeys(desktopShortcutProfile())
      matchComposer.current = composerMatcher(bindings, () =>
        !!document.querySelector('[role="dialog"], [role="menu"], [role="listbox"]'),
      )
    }
    reset()
    window.addEventListener('blur', reset)
    return () => window.removeEventListener('blur', reset)
  }, [pageScope, connectedClient])
  useEffect(() => {
    const onKeyDown = (raw: Event) => {
      const event = raw as unknown as KeyboardEvent
      if (
        event.defaultPrevented ||
        event.isComposing ||
        phase !== 'connected' ||
        !connectedClient ||
        imageViewerOpen ||
        projectPickerOpen ||
        commandPaletteOpen
      ) {
        fileKeys.current?.reset()
        return
      }
      if (!selectedTerminalId && (remoteSelected || selectedTask)) {
        const match = annotationFocusRequested(raw) ? 'focus' : matchComposer.current?.(event, pageScope)
        if (match) {
          event.preventDefault()
          if (match === 'prefix' || event.repeat) return
          focusComposerCommand()
          return
        }
      }
      if (document.querySelector('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]')) {
        fileKeys.current?.reset()
        return
      }
      if (panelTask && !selectedTerminalId && !focusedTerminalId && !remoteTerminalFocused.current &&
          !daemonSettings && !githubPageOpen && !projectFile && !fileFinderOpen && !remoteFinderOpen &&
          !finderProjectPickerOpen) {
        const match = checkKeys.current?.match(event, pageScope)
        if (match) {
          event.preventDefault()
          if (match !== 'prefix' && !event.repeat)
            runDoubleCheck(!!(event.target as HTMLElement | null)?.closest?.('[data-chat-panel]'))
          return
        }
      }
      const action = fileKeys.current?.match(event)
      if (!action) return
      event.preventDefault()
      if (action === 'prefix') return
      if (action === 'newProject') return openProjectPicker()
      if (action === 'newTaskIn') return openTaskProjectPicker()
      if (!selectedTerminalId && !githubPageOpen && !daemonSettings && draftSwitcher.open(projectSources(), event)) return
      newTaskCommand()
    }
    document.addEventListener('keydown', onKeyDown)
    return () => document.removeEventListener('keydown', onKeyDown)
  })

  function applySidebarHistory(next: SidebarHistory, resetScroll: boolean) {
    if (next === sidebarHistory) return
    setSidebarHistory(next)
    writeSidebarHistory(desktopPreferencesOwner, next)
    if (resetScroll) {
      sidebarScroll.current?.record(0)
      if (sidebarContent.current) sidebarContent.current.scrollTop = 0
    }
  }

  const firstDate = displayedDates.findIndex(group => group.tasks.length > 0)
  const firstProject = projectGroups.find(group => group !== 'remote')
  const optionsGroup = displayedRush.length ? 'rushed' : displayedPins.length ? 'pinned'
    : sidebarGrouping === 'date'
      ? firstDate >= 0 ? 'date:' + firstDate : displayedDormant.length ? 'dormant' : null
      : firstProject === 'chats' ? 'projectless' : firstProject ? 'project:' + firstProject.id : null
  const sidebarOptions = phase === 'connected' && (
    <SidebarHistoryMenu
      history={sidebarHistory}
      change={change => applySidebarHistory(changeSidebarHistory(sidebarHistory, change, projectGroups), true)}
      add={() => openProjectPicker()}
    />
  )

  function renderGroupToggle(group: string, label: string, heading = true, rosterGroup?: EmployeeGroup) {
    const collapsed = (rosterGroup ? rosterFolds : collapsedGroups).has(group)
    const dateHeading = heading && group.startsWith('date:')
    const options = group === optionsGroup ? sidebarOptions : null
    const id = group === 'projectless' ? 'chats'
      : group.startsWith('project:') ? group.slice('project:'.length) : null
    const content = (
      <>
        <svg
          width="12"
          height="12"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <path d={collapsed ? 'm9 6 6 6-6 6' : 'm6 9 6 6 6-6'} />
        </svg>
        {label}
      </>
    )
    const className = `${heading && !dateHeading ? 'project-name' : ''} ${styles.dormantHeader}`
    const toggleGroup = () => {
      if (rosterGroup && collapsed && finished.includes(rosterGroup))
        setExpandedFinished(groups => groups.includes(rosterGroup) ? groups : [...groups, rosterGroup])
      setGroupCollapsed(group, !collapsed)
    }
    const toggle = id && sidebarHistory.projectOrdering === 'manual' && sidebarGrouping === 'project' ? (
      <ManualProjectToggle
        drag={projectDrag}
        id={id}
        label={label}
        expanded={!collapsed}
        className={className}
        toggle={toggleGroup}
        move={destination => applySidebarHistory(
          moveSidebarGroup(sidebarHistory, projectGroups, id, destination), false,
        )}
      >
        {content}
      </ManualProjectToggle>
    ) : (
      <button
        type="button"
        className={className}
        aria-expanded={!collapsed}
        onKeyDown={event => {
          if (!sidebarDisclosureKey(event.key, !collapsed)) return
          event.preventDefault()
          event.stopPropagation()
          toggleGroup()
        }}
        onClick={toggleGroup}
      >
        {content}
      </button>
    )
    if (!heading) return options ? <>{toggle}{options}</> : toggle
    if (dateHeading) return (
      <SidebarGroupHeading className={`project-name ${styles.projectHeading}`}>
        {toggle}{options}
      </SidebarGroupHeading>
    )
    return options ? <div className={styles.projectHeading}>{toggle}{options}</div> : toggle
  }

  function renderOlderButton(group: 'pinned' | 'dormant', hidden: number) {
    if (!hidden) return null
    return (
      <button
        type="button"
        className={styles.olderButton}
        onClick={() => setOlderExpanded((current) => ({ ...current, [group]: true }))}
      >
        <svg
          width="12"
          height="12"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0" />
          <circle cx="12" cy="12" r="3" />
        </svg>
        {hidden === 1 ? 'See 1 older task' : `See ${hidden} older tasks`}
      </button>
    )
  }

  function openWatch(target: WatchTarget, accepted = false) {
    if (!connectedClient?.connected || connectedClientRef.current !== connectedClient) return
    const next = selectWatch(watching, connectedClient, target)
    if (!next || (!watching?.targets.includes(next.selected) &&
      taskState?.sessions.some(task => task.id === target.sessionId))) {
      pushNotice('This session ID is already in use by another task.')
      return
    }
    if (!accepted && !watching?.targets.includes(next.selected)) {
      if (pendingWatch?.target.sessionId !== target.sessionId) {
        setOpeningWatch({ client: connectedClient, target })
      }
      return
    }
    setOpeningWatch(undefined)
    setDaemonSettings(null)
    navigationVersion.current++
    setFocusedProjectId(null)
    setSelectedTaskId(null)
    setWatch(next)
  }

  function renderSidebarTask(task: AgentSession, index: number, tasks: readonly AgentSession[], grouped = true, branch: string | null = null) {
    const batchSelected = batch.ids.has(task.id)
    const targets = batchSelected ? batchTasks : [task]
    const root = task.spawn_group_root ?? task.id
    const project = projectsById.get(task.project_id)
    const detail = sidebarTaskDetail(task, project ? {
      name: localProjectLabel(project),
      projectless: isProjectlessPath(project.path, taskState?.projectlessRoot),
      branch,
    } : null, grouped)
    const connected = (neighbor: AgentSession | undefined) =>
      desktopPreferences.sidebarGroupRelatedTasks &&
      neighbor != null &&
      (neighbor.spawn_group_root ?? neighbor.id) === root
    return (
      <TaskRow
        key={task.id}
        task={task}
        detail={detail}
        modelClient={connectedClient}
        draftStore={drafts$}
        showDraft={desktopPreferences.sidebarComposerDrafts}
        draftColor={desktopPreferences.sidebarDraftPreviewColor}
        pullRequestPath={project && !isProjectlessPath(project.path, taskState?.projectlessRoot) ? project.path : null}
        showPullRequests={desktopPreferences.sidebarPullRequests}
        selected={!selectedTerminalId && selectedTaskId === task.id}
        batchSelected={batchSelected}
        targetCount={targets.length}
        allPinned={batchSelected ? batchPinned : task.pinned_at != null}
        onBatchSelect={(range) => {
          const rows = range ? visibleSidebarIds().filter((id) => !draftTasks[id]) : undefined
          setBatch((current) => selectSidebarRow(current, task.id, selectedTaskId, rows))
        }}
        onShiftPin={() => void toggleTaskPin(task)}
        unread={hasUnseenReply(task, unseen.watermarks)}
        relatedAbove={connected(tasks[index - 1])}
        relatedBelow={connected(tasks[index + 1])}
        rush={{
          label: desktopText(desktopPreferences.locale, 'rush.toggle'),
          enabled: rushed.has(task.id),
          toggle: () => toggleRush(task),
        }}
        onRename={(title) => renameTask(task, title)}
        onCopyDirectory={() => copyTaskDirectories(taskDirectoryText(targets, projectsById))}
        moveCount={targets.filter((item) => canMoveTaskToWorktree(item) && moveProjectFor(item)).length}
        onMoveToWorktree={!movingWorktree && connectedClient?.connected
          ? () => void moveTasksToWorktrees(targets) : undefined}
        onReclaim={connectedClient?.connected && targets.some((item) =>
          reclaimCandidate(item, selectedTaskId, Math.floor(sidebarNow / 1000)))
          ? openReclaimSpace : undefined}
        onArchive={
          !archive.working && targets.every(archivableTask) ? () => archive.archive(targets) : undefined
        }
        onMarkUnread={() => markUnread(targets, false)}
        onTogglePin={() => void toggleBatchPins(targets)}
        onRowPin={() => void toggleTaskPin(task)}
        onSweep={!archive.working && archivableTask(task) ? () => archive.sweep([task], desktopPreferences.dormantAfterDays) : undefined}
        dormancyMenu={batchSelected ? {
          sweepCount: batchDormancy.sweep.length,
          restoreCount: batchDormancy.restore.length,
          sweep: () => archive.sweep(batchDormancy.sweep, desktopPreferences.dormantAfterDays),
          restore: () => void restoreDormantBatch(batchDormancy.restore),
        } : undefined}
        onRowArchive={!archive.working && archivableTask(task) ? () => archive.archive([task]) : undefined}
        pinPending={archive.working || (batchSelected ? batchPending : pendingPins.has(task.id))}
        dormant={isDormant(task)}
        onRestore={() => void restoreDormantTask(task)}
        onSelect={() => {
          setBatch(emptySelection)
          navigationVersion.current++
          setSelectedTaskId(task.id)
        }}
      />
    )
  }

  async function checkTaskFork(task: AgentSession, rush?: RushForkVisit) {
    const recovery = rush?.recovery ?? forkRecovery
    const client = connectedClientRef.current
    const marker = recovery.pending
    if (!client?.connected || !marker || checkingForks.current.has(task.id)) return
    const navigation = navigationVersion.current
    const privateAtStart = Boolean(task.incognito)
    let disconnected = false
    const unsubscribe = client.subscribeConnectionState((state) => {
      if (state !== 'connected') disconnected = true
    })
    checkingForks.current.add(task.id)
    setCheckingForkIds(new Set(checkingForks.current))
    const current = () => {
      try {
        return !disconnected && client.connected && connectedClientRef.current === client &&
          navigationVersion.current === navigation &&
          (rush ? rush.current() :
            selectedTaskRef.current?.id === task.id &&
            Boolean(selectedTaskRef.current?.incognito) === privateAtStart &&
            !selectedTerminalRef.current) &&
          recovery.matches(marker)
      } catch {
        return false
      }
    }
    try {
      if (!current()) return
      const found = await findRecordedFork(client, task.id, marker)
      if (!current()) return
      setForkNotices((previous) => ({
        ...previous,
        [task.id]: found ? foundForkNotice(found) : 'No matching fork was found yet; it may still be running.',
      }))
      if (found) refreshWorkspace.current?.()
    } catch (cause) {
      if (current()) setForkNotices((previous) => ({
        ...previous,
        [task.id]: cause instanceof Error ? cause.message : 'Could not check the fork.',
      }))
    } finally {
      unsubscribe()
      checkingForks.current.delete(task.id)
      setCheckingForkIds(new Set(checkingForks.current))
    }
  }

  async function forkTaskResponse(
    task: AgentSession,
    turnCount: number,
    turnId: string,
    historyGeneration: number,
    rush?: RushForkVisit,
  ) {
    const recovery = rush?.recovery ?? forkRecovery
    const client = connectedClientRef.current
    if (
      !client?.connected ||
      !recovery.ready ||
      recovery.pending ||
      forkingTasks.current.has(task.id) ||
      rewindRunning.current.has(task.id)
    )
      return
    try {
      if (!rewindFlow || rewindFlow.pending(task.id)) return
    } catch (cause) {
      setWorkspaceError(cause instanceof Error ? cause.message : 'Could not read rewind state.')
      return
    }
    if (!followUps$.allowsComposerSend(task.id, client) || !followUps$.beginExclusive(task.id, 'fork')) {
      setForkNotices((current) => ({
        ...current,
        [task.id]: 'Wait for the current task operation before forking.',
      }))
      return
    }
    forkingTasks.current.add(task.id)
    setForkingTaskIds(new Set(forkingTasks.current))
    setForkNotices((current) => {
      const next = { ...current }
      delete next[task.id]
      return next
    })
    const navigation = navigationVersion.current
    const privateAtStart = Boolean(task.incognito)
    const currentVisit = () =>
      connectedClientRef.current === client &&
      client.connected &&
      navigationVersion.current === navigation &&
      (rush ? rush.current() :
        selectedTaskRef.current?.id === task.id &&
        Boolean(selectedTaskRef.current?.incognito) === privateAtStart &&
        !selectedTerminalRef.current)
    let receipt: string | undefined
    try {
      const result = await forkResponse(
        client,
        task.id,
        { turnId, turnCount, historyGeneration },
        currentVisit,
        task.workspace?.kind === 'worktree'
          ? task.workspace.path
          : projects.find((project) => project.id === task.project_id)?.path,
        () => (receipt = recovery.begin()),
      )
      if (receipt) recovery.clear(receipt)
      if (connectedClientRef.current !== client) return
      setTaskState((current) =>
        current && current.sessions.some((item) => item.id === result.session.id)
          ? current
          : current
            ? { ...current, sessions: [...current.sessions, result.session] }
            : current,
      )
      refreshWorkspace.current?.()
      if (result.warning)
        setForkNotices((current) => ({
          ...current,
          [result.session.id]:
            `Task forked, but its checkpoints could not all be copied: ${result.warning}`,
        }))
      if (currentVisit()) {
        navigationVersion.current++
        setSelectedTaskId(result.session.id)
        rush?.dismiss()
      }
    } catch (cause) {
      setForkNotices((current) => ({
        ...current,
        [task.id]: `Could not confirm the fork. Check the task list before retrying. ${cause instanceof Error ? cause.message : ''}`,
      }))
    } finally {
      followUps$.endExclusive(task.id)
      forkingTasks.current.delete(task.id)
      setForkingTaskIds(new Set(forkingTasks.current))
    }
  }

  async function beginRewind(target: RewindTarget) {
    const client = connectedClientRef.current
    if (
      !client?.connected ||
      forkingTasks.current.has(target.taskId) ||
      rewindPreparing.current.has(target.taskId) ||
      rewindRunning.current.has(target.taskId)
    )
      return
    if (!rewindFlow) {
      setWorkspaceError('Rewind storage is unavailable.')
      return
    }
    try {
      if (rewindFlow.pending(target.taskId)) {
        setRewindPending(rewindFlow.pending(target.taskId))
        return
      }
      rewindPreparing.current.add(target.taskId)
      const navigation = navigationVersion.current
      const prepared = await inspectMessageRewind(client, target)
      if (
        connectedClientRef.current !== client ||
        selectedTaskRef.current?.id !== target.taskId ||
        selectedTerminalRef.current ||
        navigationVersion.current !== navigation
      )
        return
      setRewindEdits((current) => ({
        ...current,
        [target.taskId]: {
          target,
          originalMessageVersion: rewindMessageVersion(prepared.message),
          text: atomPayloadContent(
            prepared.message.display_content ?? prepared.message.content,
            prepared.message.atoms,
          ),
          busy: false,
          error: null,
        },
      }))
    } catch (cause) {
      if (selectedTaskRef.current?.id === target.taskId)
        setWorkspaceError(cause instanceof Error ? cause.message : 'Could not prepare rewind.')
    } finally {
      rewindPreparing.current.delete(target.taskId)
    }
  }

  async function submitRewind(taskId: string) {
    const client = connectedClientRef.current
    const edit = rewindEdits[taskId]
    if (
      !client?.connected ||
      !rewindFlow ||
      !edit ||
      rewindRunning.current.has(taskId) ||
      forkingTasks.current.has(taskId)
    )
      return
    if (!drafts$.beginSend(taskId, 'rewind')) return
    if (!fenceRemoteRewind(followUps$, taskId)) {
      drafts$.endSend(taskId)
      setWorkspaceError('Wait for the current follow-up to finish before rewinding.')
      return
    }
    const navigation = navigationVersion.current
    const current = () =>
      connectedClientRef.current === client &&
      client.connected &&
      client.checkedRewindAvailable &&
      selectedTaskRef.current?.id === taskId &&
      !selectedTerminalRef.current &&
      navigationVersion.current === navigation
    rewindRunning.current.add(taskId)
    setRewindEdits((current) => ({ ...current, [taskId]: { ...edit, busy: true, error: null } }))
    try {
      const result = await rewindFlow.execute(
        client,
        edit.target,
        edit.text,
        edit.originalMessageVersion,
        async (session, prompt, attachments, replacement, assertReady) => {
          await sendPrompt(
            client,
            session,
            prompt,
            async () => {
              if (selectedTaskRef.current?.id === taskId) await live$.open(client, session)
            },
            undefined,
            undefined,
            attachments,
            true,
            replacement,
            undefined,
            assertReady,
          )
          if (!session.incognito)
            recordPrompt(client, session.id, submittedPrompt(desktopPreferences.locale, prompt))
        },
        current,
        { daemon: daemonIdentity },
      )
      refreshWorkspace.current?.()
      if (result.kind === 'complete') {
        if (current()) refreshAfterRewind(client, taskId)
        setRewindEdits((current) => {
          const next = { ...current }
          delete next[taskId]
          return next
        })
        if (result.warning)
          setForkNotices((current) => ({
            ...current,
            [taskId]: `Rewind completed with a checkpoint cleanup warning: ${result.warning}`,
          }))
      } else {
        if (current() && !activeLanding && !latestLanding.current) void transcript$.retry(client)
        setRewindEdits((current) => ({
          ...current,
          [taskId]: {
            ...edit,
            busy: false,
            error: result.message,
          },
        }))
        if (selectedTaskRef.current?.id === taskId) setRewindPending(rewindFlow.pending(taskId))
      }
    } catch (cause) {
      try {
        if (selectedTaskRef.current?.id === taskId) setRewindPending(rewindFlow.pending(taskId))
      } catch {
        // The error below remains visible if recovery state cannot be read.
      }
      setRewindEdits((current) => ({
        ...current,
        [taskId]: {
          ...edit,
          busy: false,
          error: cause instanceof Error ? cause.message : 'Could not rewind the task.',
        },
      }))
    } finally {
      rewindRunning.current.delete(taskId)
      drafts$.endSend(taskId)
      try {
        if (!rewindFlow.pending(taskId)) unfenceRemoteRewind(followUps$, taskId)
      } catch {
        // Keep follow-ups fenced if the recovery journal cannot be read.
      }
    }
  }

  function createTerminal(cwd: string, owner?: string, dock = false, options?: {
    launchDirectory?: string
    remote?: DesktopTerminal['remote']
    command?: CustomCommand
    background?: boolean
    syncCommand?: boolean
  }) {
    const { launchDirectory = cwd, command, background = false } = options ?? {}
    if (!background) setStandaloneDock(null)
    terminalHomeGeneration.current++
    const terminal = {
      id: crypto.randomUUID(),
      cwd,
      launchDirectory,
      remote: options?.remote,
      owner,
      title: command?.name?.trim() || 'Terminal',
      customTitle: command?.name?.trim() || undefined,
      command,
      backgroundCommand: background,
      commandPreview: background ? proxy({ text: '' }) : undefined,
      syncCommand: options?.syncCommand,
      openedAt: Date.now(),
      error: null,
      exited: false,
      shell: initialTerminalShell(launchDirectory, !!command),
    }
    setTerminals((current) => [...current, terminal])
    if (background) {
      const name = command ? commandLabel(command) : 'Command'
      setTaskToast(({ version }) => ({
        version: version + 1, runId: terminal.id, preview: terminal.commandPreview, archive: false,
        message: desktopText(desktopPreferences.locale, 'commands.running', { name }),
      }))
      return
    }
    setTerminalsExpanded(true)
    if (owner) {
      if (sideTerminalScopes.has('task:' + owner) && pageScope === 'task:' + owner) {
        terminalRequest.current = pageScope
        setMode(undefined)
      }
      setTerminalByTask((current) => ({ ...current, [owner]: terminal.id }))
      setTerminalPanelVisible(true)
      setSelectedTerminalId(null)
    } else if (dock) {
      setTerminalPanelVisible(false)
      setSelectedTerminalId(null)
      setStandaloneDock(terminal.id)
    } else setSelectedTerminalId(terminal.id)
  }

  async function runSavedTerminalCommand(expected: CustomCommand) {
    const client = connectedClient
    if (!client?.connected) return
    const navigation = navigationVersion.current
    if (remoteSelected) {
      if (!taskPanelAvailable || !panelIdentity || !remoteRow || remoteRow.status ||
          remoteRow.target.identity !== panelIdentity || remoteRow.task.boss_managed ||
          !paletteRemoteTarget || paletteRemoteTarget.cwd !== remoteTaskFileScope?.cwd) return
      const cwd = paletteRemoteTarget.cwd
      const owner = remoteRow.task.id
      const current = () => navigationVersion.current === navigation &&
        connectedClientRef.current === client && remoteFinderCurrentVisit()
      try {
        await launchSavedCommand(client, expected, current, command => {
          const dock = remoteDock(panelIdentity, owner, cwd)
          const pane = dock.runSavedCommand(command)
          if (!pane) return
          setTaskToast(({ version }) => ({
            version: version + 1, remotePage: pageScope, runId: pane.id, archive: false,
            preview: dock.commandPreview(pane.id),
            message: desktopText(desktopPreferences.locale, 'commands.running', { name: commandLabel(command) }),
          }))
        })
      } catch (cause) {
        if (current()) setWorkspaceError(cause instanceof Error ? cause.message : 'Could not run the saved command.')
      }
      return
    }
    const task = selectedTask
    const cwd = gitCwd
    if (!task || !cwd) return
    const checkout = paletteTaskCheckout(task, projectsById.get(task.project_id)?.path ?? null)
    if (!checkout) return
    const current = () => {
      const selected = selectedTaskRef.current
      return navigationVersion.current === navigation && connectedClientRef.current === client &&
        client.connected && checkout === paletteTaskCheckout(
          selected, selected ? projectsRef.current.get(selected.project_id)?.path ?? null : null,
        )
    }
    try {
      await launchSavedCommand(client, expected, current, command =>
        createTerminal(cwd, task.id, false, { command, background: true }))
    } catch (cause) {
      if (current())
        setWorkspaceError(cause instanceof Error ? cause.message : 'Could not run the saved command.')
    }
  }

  function createTaskTerminalTab(terminal: (typeof terminals)[number]) {
    if (!terminal.owner || terminal.detached || !terminalIsVisible(terminal) || terminalToClose ||
      !connectedClient?.connected) return
    createTerminal(terminal.cwd, terminal.owner, false, {
      launchDirectory: terminal.shell.workingDirectory || terminal.cwd,
    })
    setTerminalFocusRequest((current) => current + 1)
  }

  const removingProjects = useRef(new Set<string>())
  async function removeProject(target: RemovalTarget) {
    const { remote, client } = target
    const source = connectedTaskCatalogs().find((row) =>
      row.hostId === remote?.hostId && row.client === client)
    const owner = remote ? remoteDraftOwner(remote.identity) : desktopPreferencesOwner
    const key = JSON.stringify([owner, target.projectId])
    if (removingProjects.current.has(key)) return
    if (!source?.current() || !target.current()) {
      pushNotice('The project or its connection changed. Choose the project again.')
      return
    }
    removingProjects.current.add(key)
    const store = remote ? remoteDraftStore(remote.identity) : drafts$
    try {
      const { projectId, ids } = await removeCatalogProject(target, (tasks) => {
        if (!source.current()) throw new Error('The project connection changed.')
        const forks = remoteWorkspace?.catalogs.forks
        for (const id of tasks) {
          if (remote ? forks?.state.pending[forks.key(remote.identity, id)] : forkingTasks.current.has(id))
            throw new Error(desktopText(desktopPreferences.locale, 'session.response_fork_in_progress'))
        }
      })
      // The project may already have left the live catalog when the ack arrives.
      // Only the original connection can retire its client-side drafts and selection.
      if (!source.current()) return
      if (remote && remoteWorkspace) {
        const selection = remoteWorkspace.catalogs.selection
        if (selection.state.hostId === remote.hostId &&
          (selection.state.draftProjectId === projectId || ids.has(selection.state.sessionId ?? '')))
          selection.clear()
        forgetRemoteProjectDrafts(remote.identity, projectId)
      } else {
        for (const draft of Object.values(localCatalog.current.draftTasks)) {
          if (draft.project_id === projectId) ids.add(draft.id)
        }
        setTaskState(state => state && withoutRemovedProject(state, projectId))
        setDraftTasks(rows => Object.fromEntries(Object.entries(rows).filter(([, task]) =>
          task.project_id !== projectId)))
        setSelectedTask(id => id && ids.has(id) ? null : id)
        setFocusedProjectId(id => id === projectId ? null : id)
        for (const id of ids) {
          inputDrafts.current.delete(id)
          preparedDrafts.current.delete(id)
        }
      }
      for (const id of Object.keys(store.drafts)) {
        if (!ids.has(id) && id !== 'new:' + projectId && !id.startsWith('new-private:' + projectId + ':')) continue
        const slot = store.drafts[id]!
        store.clearSubmitted({ id, incognito: slot.incognito,
          draftProjectId: ids.has(id) ? undefined : projectId }, slot.version)
      }
      try {
        forgetProjectDrafts(localStorage, owner, projectId)
      } catch {
        pushNotice('The project was removed, but some saved drafts could not be cleared.')
      }
    } catch (cause) {
      if (source.current()) pushNotice(cause instanceof Error ? cause.message : 'Could not remove the project.')
    } finally {
      removingProjects.current.delete(key)
      if (source.current()) {
        if (remote && remoteWorkspace)
          void remoteWorkspace.remotes.connect(remote.hostId).catch(() => pushNotice('Could not refresh remote projects.'))
        else refreshWorkspace.current?.()
      }
    }
  }

  function recentTaskIds() {
    try {
      return selectionScope ? recentTasks(localStorage, selectionScope,
        daemonConfig.kind === 'unconfigured' ? readMacDesktopState : undefined) : []
    } catch {
      return []
    }
  }

  function captureShortcutFocus(terminalId?: string) {
    if (terminalId) return captureTerminalFocus(terminalActions.current, terminalId)
    const focus = document.activeElement as HTMLElement | null
    return () => {
      if (focus && !focus.closest('[role="dialog"]') && document.body?.contains(focus)) focus.focus()
    }
  }

  async function runTranscriptBlock(
    task: AgentSession, client: WakuClient, command: CustomCommand, code: string, message: Message,
  ) {
    if (selectedTaskRef.current !== task || remoteSelected) return
    const attempt = ++codeRunAttempt.current
    const visit = navigationVersion.current
    const matches = (row?: AgentSession) => row?.id === task.id &&
      row.project_id === task.project_id && row.history_generation === task.history_generation
    const current = () => attempt === codeRunAttempt.current && navigationVersion.current === visit &&
      connectedClientRef.current === client && client.connected && matches(selectedTaskRef.current)
    const unavailable = () => pushNotice(desktopText(desktopPreferences.locale, 'code_block.no_local_workspace'))
    const launch = (path: string) => {
      if (!current()) return
      codeRunAttempt.current++
      createTerminal(path, task.side_chat_of ?? task.id, false, { command })
      setTerminalFocusRequest((value) => value + 1)
    }
    if (!current()) return
    const chat = chats.state.rows.find(row => row.identity?.id === task.project_id)
    const cached = cachedManagedProject(client, task.project_id)
    if (!chat && !cached && (!task.boss_managed || gitCwd)) {
      return gitCwd ? launch(gitCwd) : unavailable()
    }
    try {
      // A windowed transcript can omit the report that triggered this reply.
      const response = await client.request({ type: 'hydrateSession', sessionId: task.id })
      if (!current()) return
      const session = response.type === 'session' ? response.session : null
      if (!session || !matches(session)) return unavailable()
      const source = session.messages.find(row => row.id === message.id && row.turn_id === message.turn_id)
      if (!source) return unavailable()
      // Restored conversations may predate the current client connection.
      const workspace = cachedManagedProject(client, task.project_id) ??
        await managedProject(client, task, current)
      if (!current()) return
      if (!workspace && !chat) return unavailable()
      const roots = [...ordinaryProjectsRef.current]
      if (workspace && !roots.some(row => row.id === workspace.id)) roots.push(workspace)
      const destination = codeRunDirectory(
        roots, localCatalog.current.taskState?.sessions ?? [], codeTurnTasks(source, session.messages),
        source.display_content ?? source.content, code, localHomePath.current, workspace?.path ?? gitCwd,
        (path, directory) => {
          if (!directory) return FileManager.default.fileExistsAtPath(path)
          const info = FileManager.default.fileExistsAtPathIsDirectory(path)
          return info.$ret && info.$out.isDirectory
        },
      )
      if ('directory' in destination) return launch(destination.directory)
      setScriptPicker({
        client, visit, restoreFocus: captureShortcutFocus(), recent: recentTaskIds(),
        code: {
          current,
          candidates: destination.candidates,
          choose(project) {
            if (!current()) return
            setScriptPicker(null)
            if (!ordinaryProjectsRef.current.some(row => row.id === project.id && row.path === project.path))
              return unavailable()
            launch(project.path)
          },
        },
      })
    } catch {
      if (current()) unavailable()
    }
  }

  function openProjectScripts(terminalId?: string) {
    if (daemonConfig.kind !== 'unconfigured' || !connectedClient?.connected || !allOrdinaryProjects.length) {
      pushNotice(desktopText(desktopPreferences.locale, 'command_palette.run_script_remote'))
      return
    }
    setScriptPicker({
      recent: recentTaskIds(),
      client: connectedClient,
      visit: navigationVersion.current,
      restoreFocus: captureShortcutFocus(terminalId),
    })
  }
  useEffect(() => {
    if (resumePicker && resumePicker.visit !== navigationVersion.current) setResumePicker(null)
  })

  function openProviderResume() {
    const visit = navigationVersion.current
    const workspace = remoteWorkspace
    const sources = connectedTaskCatalogs().map((source): ProviderResumeSource => {
      if (source.hostId === undefined || !workspace) return {
        ...source,
        selected: selectedTask,
        open(task, project) {
          setResumePicker(null)
          if (task.archived_at != null) {
            void openTaskVisit(task.id)
            return
          }
          setTaskState((current) => current && ({
            ...current,
            projects: project && !current.projects.some((row) => row.id === project.id)
              ? [...current.projects, project] : current.projects,
            sessions: current.sessions.some((row) => row.id === task.id)
              ? current.sessions : [...current.sessions, task],
          }))
          navigationVersion.current++
          setFocusedProjectId(null)
          setSelectedTaskId(task.id)
          setComposerFocus((current) => ({ taskId: task.id, sequence: (current?.sequence ?? 0) + 1 }))
          refreshWorkspace.current?.()
        },
      }
      const hostId = source.hostId
      const identity = workspace.remotes.identityFor(hostId)
      return {
        ...source,
        selected: remoteRow?.target.hostId === hostId ? remoteRow.task as AgentSession : undefined,
        async open(task, _project, current) {
          await workspace.remotes.connect(hostId)
          if (!identity || !current()) return
          setResumePicker(null)
          setFocusedProjectId(null)
          await openRemoteTask(remoteTaskVisit(hostId, identity, task))
          remoteFocus.current?.()
        },
      }
    })
    if (sources.length) setResumePicker({ sources, visit })
  }
  useEffect(() => {
    if (scriptPicker && (scriptPicker.client !== connectedClient ||
        scriptPicker.visit !== navigationVersion.current ||
        (scriptPicker.code && !scriptPicker.code.current()))) setScriptPicker(null)
  })

  async function runProjectScript(project: FinderProject, script: ProjectScript | string, location: ScriptLocation) {
    if (!scriptPicker) return
    const { client, visit } = scriptPicker
    setScriptPicker(null)
    setCommandPaletteOpen(false)
    const current = () => connectedClientRef.current === client && client.connected &&
      navigationVersion.current === visit &&
      localCatalog.current.taskState?.projects.some((row) => row.id === project.id && row.path === project.path)
    if (!current()) return
    try {
      if (typeof script === 'string') {
        createTerminal(project.path, undefined, false, { command: projectScriptCommand(script) })
      } else {
        const [entries, available] = await Promise.all([
          listScriptWorktrees(client, project.path),
          scriptDirectoryAvailable(client, project.path, location),
        ])
        if (!current()) return
        // A checkout can change hands while the daemon enumerates worktrees.
        const locations = scriptLocations(
          entries, project, remoteSelected ? undefined : selectedTaskRef.current, localCatalog.current.taskState?.sessions ?? [],
        )
        if (!available || !locations.some((row) => row.path === location.path && row.owner === location.owner && row.name === location.name))
          throw new Error('The script checkout changed. Choose its location again.')
        createTerminal(location.path, location.owner, false, { command: projectScriptCommand(script) })
        if (selectionScope) try {
          scriptHistory.current = rememberScript(localStorage, selectionScope, scriptHistory.current, project.id, script)
        } catch {
          pushNotice('Could not save recent project scripts.')
        }
      }
      setDaemonSettings(null)
      setTerminalFocusRequest((generation) => generation + 1)
    } catch (cause) {
      if (current()) setWorkspaceError(cause instanceof Error ? cause.message : 'Could not run the script.')
    }
  }

  function selectTerminal(pane: (typeof terminals)[number], groups = sidebarTerminals) {
    const { anchor, task, focus } = terminalSelection(groups, pane)
    setGithubPage(null)
    workspaceCatalogs.current?.selection.clear()
    setPaneZoom(null)
    setPaneFocus(focus)
    setTerminalFocusRequest((current) => current + 1)
    setStandaloneDock(null)
    terminalHomeGeneration.current++
    if (task) {
      const owner = 'task:' + task
      if (sideTerminalScopes.has(owner)) {
        terminalRequest.current = owner
        setPanelModes(current => ({...current, [owner]: undefined}))
      }
      setSelectedTaskId(task)
      setTerminalByTask((current) => ({ ...current, [task]: anchor.id }))
      setTerminalPanelVisible(true)
    } else setSelectedTerminalId(anchor.id)
  }

  function toggleTaskTerminal() {
    if (selectedTerminalId) return
    if (standaloneDock) {
      const docked = terminals.find((item) => item.id === standaloneDock)
      if (docked && focusedTerminalId && frames.has(focusedTerminalId)) hideDockedTerminal(docked)
      else setTerminalFocusRequest((current) => current + 1)
      return
    }
    if (
      !connectedClient ||
      !selectedTask ||
      !gitCwd ||
      draftTask?.id === selectedTask.id ||
      selectedTask.boss_managed
    )
      return
    terminalHomeGeneration.current++
    if (terminalPanelVisible && taskTerminal) {
      if (sideTerminalScopes.has(pageScope) && !showSideTerminal) {
        const target = pageTabs.find(tab => tab.kind === 'terminal' && frames.has(tab.id))
        if (target) selectPanelTab(target)
        return
      }
      if (focusedTerminalId && frames.has(focusedTerminalId)) {
        if (showSideTerminal) setMode(null)
        setTerminalPanelVisible(false)
        setComposerFocus((current) => ({
          taskId: selectedTask.id,
          sequence: (current?.sequence ?? 0) + 1,
        }))
      } else setTerminalFocusRequest((current) => current + 1)
      return
    }
    const existing = terminals.findLast(item => taskPanelTerminals.anchors.has(item.id))
    if (existing) {
      if (!taskPanelTerminals.tabs.has(existing.id)) return selectTerminal(existing)
      if (sideTerminalScopes.has(pageScope)) {
        terminalRequest.current = pageScope
        setMode(undefined)
      }
      setTerminalByTask((current) => ({ ...current, [selectedTask.id]: existing.id }))
      setTerminalPanelVisible(true)
      setSelectedTerminalId(null)
    } else createTerminal(gitCwd, selectedTask.id)
  }

  const nativeProjectPicker = useRef(false)
  function openProjectPicker(mode: ProjectPickerMode = 'project') {
    const client = connectedClient
    if (!client?.connected || projectPickerOpen || nativeProjectPicker.current) return
    setProjectPickerOpen(mode === 'project' ? true : mode)
    // A local file URL is meaningless on an externally configured daemon.
    if (daemonConfig.kind !== 'unconfigured') return
    nativeProjectPicker.current = true
    const visit = navigationVersion.current
    const current = () => connectedClientRef.current === client && navigationVersion.current === visit
    const prompt = desktopText(desktopPreferences.locale, 'project.add_project')
    void pickProjectFolder(client, mode, () => pickMacProjectFolder(prompt), current)
      .then((project) => {
        if (!project || !current() || !client.connected) return
        setTaskState((state) => state && !state.projects.some(row => row.id === project.id)
          ? { ...state, projects: [...state.projects, project] } : state)
        if (focusedProject && focusedProject.id !== project.id) setFocusedProjectId(null)
        startDraft(project.id, true, { incognito: mode === 'incognito' })
        refreshWorkspace.current?.()
      })
      .catch(() => {
        if (current()) setWorkspaceError('Could not open the project folder.')
      })
      .finally(() => {
        nativeProjectPicker.current = false
        setProjectPickerOpen(false)
      })
  }

  function openTaskProjectPicker(incognito = false, confirmed = false) {
    if (!connectedClient?.connected) return
    if (incognito && !confirmed && !incognitoDisclosureAcknowledged()) {
      setProjectIncognitoDisclosure({ client: connectedClient, visit: navigationVersion.current, chooseProject: true })
      return
    }
    setTaskPickerIncognito(incognito)
    setTaskDirectories(null)
    openFinderProjectPicker('task')
  }

  function openTerminalProjectPicker() {
    if (!connectedClient?.connected) return
    if (!finderProjects.length) {
      createAnotherTerminal(true)
      return
    }
    openFinderProjectPicker('terminal')
  }

  function openFinderProjectPicker(purpose: 'task' | 'terminal') {
    finderProjectRequest.current++
    setFinderProjectConnecting(false)
    setFinderProjectError(null)
    const activeElement = document.activeElement as HTMLElement | null
    fileFinderPreviousFocus.current = activeElement?.closest('[role="dialog"]')
      ? null
      : activeElement
    setFinderProjectPickerOpen(purpose)
  }

  function worktreeDelivery(scope: LandingOwner['scope']) {
    const { client } = scope
    const visit = navigationVersion.current
    const local = connectedClientRef.current === client
    const remote = !local && remoteWorkspace
    const hostId = remote && Object.keys(remote.catalogs.hosts).find(
      (id) => remote.catalogs.clientFor(id) === client,
    )
    const identity = remote && hostId && remote.catalogs.identityFor(hostId)
    if (!local && (!hostId || !identity)) return null
    const current = () => visit === navigationVersion.current && scope.current() &&
      (local ? connectedClientRef.current === client : !!remote && !!hostId &&
        remote.catalogs.identityFor(hostId) === identity && remote.catalogs.clientFor(hostId) === client)
    const delivery: OwnerDelivery = {
      freshFallback: desktopPreferences.autoResolveInChat,
      queue: (id) => local ? followUps$ : remote && hostId && identity
        ? remote.catalogs.followUps.watch(hostId, identity, id) : null,
      observe: async (task) => {
        if (!current()) return
        if (local && selectedTaskRef.current?.id === task.id) await live$.open(client, task)
        else if (remote && remote.catalogs.selection.state.sessionId === task.id)
          await remote.catalogs.selection.live.open(client, task)
      },
    }
    return { local, remote, hostId, identity, current, delivery }
  }

  function remindLandOwner(owner: LandingOwner) {
    const context = worktreeDelivery(owner.scope)
    if (!context) return
    const { current, delivery } = context
    // The land succeeded regardless of whether this optional follow-up can be delivered.
    void remindAfterLanding({ ...owner, scope: { ...owner.scope, current } }, localStorage, delivery, desktopPreferences.locale)
      .catch(() => {})
  }

  const resolveFriendAlert: ResolveSyncAlert = async (alert, isCurrent) => {
    const client = connectedClient
    if (!client) throw new Error('The daemon is offline.')
    const version = navigationVersion.current
    const current = () => connectedClientRef.current === client && navigationVersion.current === version
    const preferences = readComposerPreferences(browserComposerPreferenceStorage(), desktopPreferencesOwner)
    const saved: { task?: AgentSession } = {}
    try {
      await startFriendResolution(client, alert, preferences, () => current() && isCurrent(), task => {
        saved.task = task
      })
    } catch (cause) {
      if (!saved.task) throw cause
      if (current()) pushNotice('Could not confirm the resolution prompt. Check the task before retrying.')
    }
    const { task } = saved
    if (!task || !current() || !isCurrent()) {
      if (task && connectedClientRef.current === client) refreshWorkspace.current?.()
      return
    }
    setTaskState(state => state && !state.sessions.some(row => row.id === task.id)
      ? { ...state, sessions: [...state.sessions, task] } : state)
    setDaemonSettings(null)
    navigationVersion.current++
    setFocusedProjectId(null)
    setSelectedTaskId(task.id)
    refreshWorkspace.current?.()
  }

  async function recoverSyncConflict(conflict: AutomaticConflict, source: 'new' | 'saved', reviewLanding?: () => void) {
    function manual() {
      if ('landingTaskId' in conflict && reviewLanding) reviewLanding()
      else if ('landingTaskId' in conflict) openGitResult('landing')
      else if ('baseTaskId' in conflict) openGitResult('sync')
      else setSyncConflict(conflict)
    }
    setTaskToast(({ version }) => ({ message: '', version, archive: false }))
    const preferOwner = desktopPreferences.autoResolveLandConflicts &&
      ('landingTaskId' in conflict || 'baseTaskId' in conflict)
    if (!automaticResolution(preferOwner || desktopPreferences.autoResolveInChat, source)) {
      manual()
      return
    }
    const { scope } = conflict
    const context = worktreeDelivery(scope)
    if (!context) return manual()
    const { local, remote, hostId, identity, current, delivery } = context
    const owner = local ? desktopPreferencesOwner : JSON.stringify(['remote', hostId])
    const preferences = readComposerPreferences(browserComposerPreferenceStorage(), owner)
    const started: { resolution?: ResolutionTask } = {}
    try {
      await startSyncResolution({ ...conflict, scope: { ...scope, current } }, localStorage,
        preferences, (resolution) => { started.resolution = resolution }, preferOwner ? delivery : undefined,
        desktopPreferences.locale)
      if (!started.resolution && current()) {
        if ('baseTaskId' in conflict)
          pushNotice(desktopText(desktopPreferences.locale, 'git_panel.auto_resolving_rebase_in_chat', { base: conflict.destination }))
        else if ('landingTaskId' in conflict && conflict.panelBase)
          pushNotice(desktopText(desktopPreferences.locale, 'git_panel.auto_resolving_in_chat', { base: conflict.panelBase }))
        if (local) refreshWorkspace.current?.()
        else if (remote && hostId) void remote.remotes.connect(hostId).catch(() => {})
      }
    } catch (cause) {
      if (!current()) return
      pushNotice(cause instanceof Error ? cause.message : 'Could not start the conflict resolution task.')
      if (!started.resolution) manual()
    }
    if (!started.resolution || !current()) return
    const { project, task } = started.resolution
    if (remote && hostId && identity) {
      try {
        await remote.remotes.connect(hostId)
        if (current()) await openRemoteTask({ hostId, identity, projectId: project.id, sessionId: task.id })
      } catch {
        if (current()) pushNotice('Could not open the remote conflict resolution task.')
      }
      return
    }
    setTaskState((state) => state && ({
      ...state,
      projects: state.projects.some(row => row.id === project.id) ? state.projects : [...state.projects, project],
      sessions: state.sessions.some(row => row.id === task.id) ? state.sessions : [...state.sessions, task],
    }))
    navigationVersion.current++
    setFocusedProjectId(null)
    setSelectedTaskId(task.id)
    refreshWorkspace.current?.()
  }

  async function prepareSyncDraft(
    { scope, target }: PickerConflict,
    prompt: string,
    current: () => boolean,
    recheck: () => Promise<void>,
  ) {
    const { client } = scope
    const project = await addProject(client, target.cwd, true, current)
    if (!current() || project.path !== target.cwd || project.kind === 'friends')
      throw new Error('The selected sync checkout changed.')
    const draftTarget = composerDraftTarget({ id: project.id }, project.id)
    if (client === connectedClientRef.current) {
      function checkDraft() {
        const existing = Object.values(localCatalog.current.draftTasks).find(
          (draft) => draft.project_id === project.id && !draft.incognito,
        )
        if (!current() || client !== connectedClientRef.current)
          throw new Error('The selected sync checkout changed.')
        if (existing && (preparedDrafts.current.has(existing.id) ||
            (existing.workspace && existing.workspace.kind !== 'local')))
          throw new Error('The project draft is bound to another checkout. Finish it before resolving here.')
      }
      checkDraft()
      await saveResolutionDraft(drafts$, draftTarget, prompt, async () => {
        await recheck()
        checkDraft()
      })
      checkDraft()
      setTaskState((state) => state && !state.projects.some((row) => row.id === project.id)
        ? { ...state, projects: [...state.projects, project] } : state)
      startDraft(project.id, true)
      refreshWorkspace.current?.()
      return
    }
    const remote = remoteWorkspace
    const host = remote && Object.keys(remote.catalogs.hosts).find(
      (id) => remote.catalogs.clientFor(id) === client,
    )
    const identity = host && remote?.catalogs.identityFor(host)
    if (!remote || !host || !identity) throw new Error('The remote checkout is unavailable.')
    await remote.remotes.connect(host)
    const sameProject = () => current() && remote.catalogs.identityFor(host) === identity &&
      remote.catalogs.clientFor(host) === client &&
      remote.catalogs.hosts[host]?.catalog?.projects.some(
        (row) => row.id === project.id && row.path === target.cwd,
      )
    if (!sameProject()) throw new Error('The remote checkout changed.')
    await saveResolutionDraft(remoteDraftStore(identity), draftTarget, prompt, async () => {
      await recheck()
      if (!sameProject()) throw new Error('The remote checkout changed.')
    })
    if (!sameProject() || !startRemoteProjectDraft(host, identity, project.id))
      throw new Error('Could not open the remote checkout draft.')
    remoteFocus.current?.()
  }

  function startRemoteProjectDraft(hostId: string, identity: object, projectId: string, options?:
    Parameters<WorkspaceCatalogs['startRemoteDraft']>[3],
  ) {
    if (!remoteWorkspace?.catalogs.startRemoteDraft(hostId, identity, projectId, options)) return false
    navigationVersion.current++
    setBatch(emptySelection)
    setSelectedTerminalId(null)
    setSelectedTask(null)
    setWorkspaceError(null)
    return true
  }

  function createAnotherTerminal(dock = false) {
    const selected = terminals.find((terminal) => terminal.id === (terminalRoot?.pane ?? selectedTerminalId))
    if (selected?.remote && !paneClient(selected)) {
      setWorkspaceError('The remote host is unavailable.')
      return
    }
    const home = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
    const cwd = selected
      ? selected.shell.workingDirectory || selected.launchDirectory || selected.cwd
      : gitCwd ?? (daemonConfig.kind !== 'external' ? home : null)
    if (!cwd) {
      if (selected?.remote) setWorkspaceError('The remote working directory is unavailable.')
      else if (connectedClient) void createHomeTerminal(connectedClient, dock)
      return
    }
    createTerminal(cwd, undefined, dock, { remote: selected?.remote })
  }

  async function createHomeTerminal(client: WakuClient, dock = false) {
    if (terminalHomePending.current === terminalHomeGeneration.current) return
    const generation = ++terminalHomeGeneration.current
    terminalHomePending.current = generation
    try {
      const cwd = await terminalHome(client)
      if (
        !terminalHomeMounted.current ||
        generation !== terminalHomeGeneration.current ||
        terminalClient.current !== client ||
        !client.connected
      )
        return
      createTerminal(cwd, undefined, dock)
    } catch (cause) {
      if (terminalHomeMounted.current && generation === terminalHomeGeneration.current)
        setWorkspaceError(
          cause instanceof Error ? cause.message : 'Could not determine the daemon home directory.',
        )
    } finally {
      if (terminalHomePending.current === generation) terminalHomePending.current = null
    }
  }

  const sidebarTerminals = useMemo(() => terminalRows(terminals, paneGroups), [terminals, paneGroups])
  const taskPanelTerminals = useMemo(
    () => taskTerminalPanel(sidebarTerminals, selectedTaskId, gitCwd),
    [sidebarTerminals, selectedTaskId, gitCwd],
  )
  const taskTerminal = selectedTaskId ? taskPanelTerminals.tabs.get(terminalByTask[selectedTaskId]) : undefined
  const [servers, setServers] = useState<ServerNotice[]>([])
  useEffect(() => {
    setServers(queue => {
      const live = queue.filter(server => terminals.some(item => item.id === server.id))
      return live.length === queue.length ? queue : live
    })
  }, [terminals])
  const toastTerminal = taskToast.runId ?? taskToast.failedId
  const taskToastVisible = !!taskToast.message && (taskToast.remotePage
    ? taskToast.remotePage === pageScope
    : !toastTerminal || (!remoteSelected && !selectedTerminalId && terminals.some(item =>
      item.id === toastTerminal && item.owner === selectedTask?.id && !item.detached &&
      (!!taskToast.failedId || (item.backgroundCommand && !item.error)),
    )))
  useEffect(() => {
    if (!toastTerminal) return
    const dismiss = () => setTaskToast(current => current.version === taskToast.version
      ? { version: current.version, message: '', archive: false } : current)
    if (!taskToastVisible) return dismiss()
    if (!taskToast.runId) return
    const timer = setTimeout(dismiss, 2500)
    return () => clearTimeout(timer)
  }, [toastTerminal, taskToast.runId, taskToast.version, taskToastVisible])
  const openHint = useWorkspaceShortcutHint('openServer')
  const tabHint = useWorkspaceShortcutHint('openServerTab')
  const restoreHint = useWorkspaceShortcutHint('viewRestored')
  const restored = !archive.failure && !archive.preparing && !recoveryWarnings.length && taskToastVisible
    ? taskToast.restored : undefined
  function viewRestoredTask() {
    if (!restored) return
    const task = restoredTask(connectedTaskCatalogs(), restored)
    const host = restored.hostId
    const identity = host && remoteWorkspace?.catalogs.identityFor(host)
    setTaskToast(current => current.version === taskToast.version
      ? { version: current.version, message: '', archive: false } : current)
    if (!task || (host && !identity)) return
    visitRestoredTask(task, host && identity ? { hostId: host, identity } : undefined)
  }
  function visitRestoredTask(task: AgentSession, remote?: { hostId: string; identity: object }) {
    setDaemonSettings(null)
    if (remote) {
      setFocusedProjectId(null)
      return selectRemoteTask(remoteTaskVisit(remote.hostId, remote.identity, task))
    }
    if (focusedProject && !inFocusedProject(task)) setFocusedProjectId(null)
    navigationVersion.current++
    setSelectedTaskId(task.id)
  }
  const serverVisible = !archive.failure && !archive.preparing && !recoveryWarnings.length && !taskToastVisible
  const server = serverVisible ? servers[0] : servers[servers.length - 1]
  function dismissServer() {
    setServers(queue => queue.filter(item => item !== server))
  }
  useEffect(() => {
    if (!panelTabs.tabs.length) return
    const live = new Set(terminals.map(item => `terminal:${item.id}`))
    if (taskState) {
      for (const task of taskState.sessions) live.add(`task:${task.id}`)
      for (const id of Object.keys(draftTasks)) live.add(`task:${id}`)
    }
    if (localRoster.panels) live.add(localRoster.panels.scope)
    for (const host of chatHosts) {
      const owner = host.chats.state.panels
      if (owner) live.add(owner.scope)
    }
    const stale = panelTabs.tabs.filter(tab =>
      (tab.scope.startsWith('boss:') || tab.scope.startsWith('terminal:') || (taskState && tab.scope.startsWith('task:'))) &&
      tab.scope !== panelScope && !live.has(tab.scope),
    )
    if (stale.length) {
      setPanelTabs(state => stale.reduce(removePanelTab, state))
      setMaximizedTabs(state => stale.reduce((next, tab) => setMaximizedTab(next, tab.scope), state))
      setPanelModes(current => {
        const next = { ...current }
        for (const tab of stale) if (tab.scope.startsWith('boss:')) delete next[tab.scope]
        return next
      })
    }
  }, [panelTabs.tabs, panelScope, terminals, taskState, draftTasks, chatHosts, localRoster.panels])
  function openBrowserTab(url = '') {
    setDaemonSettings(null)
    activateTab({kind: 'browser', id: crypto.randomUUID(), url, scope: panelScope})
  }
  function openServer(inTab = false) {
    if (!server || !terminals.some(item => item.id === server.id)) return
    dismissServer()
    if (inTab) return openBrowserTab(server.url)
    if (!NSWorkspace.shared.open(server.url)) {
      setTaskToast(({ version }) => ({ message: 'Could not open URL.', version: version + 1, archive: false }))
    }
  }

  function recoverSavedTerminals(location: RemoteTerminalLocation) {
    if (!terminalStorage || !remoteWorkspace) return
    try {
      const moves = [...savedRemoteTerminalMoves(terminalStorage, location, remoteWorkspace.remotes)]
      const layout = { terminals: [...terminals], groups: [...paneGroups] }
      for (const move of moves) {
        if (!moveRemoteTerminals(move, layout)) break
        layout.terminals.push(...move.detached)
        layout.groups.push(...move.groups)
      }
    } catch {
      setWorkspaceError('Could not restore terminals from earlier remote checkouts.')
    }
  }

  function moveRemoteTerminals(move: RemoteTerminalMove, layout = { terminals, groups: paneGroups }) {
    const { host, client } = move
    if (!client.connected || terminalHosts.client(host) !== client) return
    const queue = terminalHosts.queue(host)
    if (!terminalStorage || !taskState || terminalDrag.current || terminalLayoutReadOnly.current ||
        !queue.isDurable() || [...move.ids].some(queue.isPending)) {
      setWorkspaceError('Could not move remote terminals. Their original checkout still owns them.')
      return
    }
    try {
      retainedTerminals.current = persistRemoteTerminalMove(terminalStorage, terminalCloseScope, {
        ...layout, selected: selectedTerminalId, expanded: terminalsExpanded,
      }, taskState.sessions, move)
    } catch {
      setWorkspaceError('Could not save the moved remote terminals. Their original checkout still owns them.')
      return
    }
    for (const pane of move.detached) {
      try {
        const id = pane.scrollbackId ?? pane.id
        const text = terminalHistory(move.scope, id).read()
        if (text) terminalHistory(standaloneScope(host), id).save(text.replace(/\r?\n$/, ''))
      } catch {
        setWorkspaceError('Could not copy the remote terminal history.')
      }
    }
    move.commit()
    setTerminals(current => [...current, ...move.detached])
    setPaneGroups(current => [...current, ...move.groups])
    for (const id of move.retire) {
      if (!queue.stage(id))
        setWorkspaceError('Could not save the pending terminal close; keep the app open until it reconnects.')
      queue.release(id)
    }
    return true
  }

  function restoreMissingTerminal(terminal: DesktopTerminal) {
    const oldId = terminal.id
    if (terminalCloseIntents.current.has(oldId)) return
    const replacement =
      paneClient(terminal)?.connected && taskState && !terminalToClose?.includes(oldId) &&
        !fileEditors.terminalChanges([oldId]).length
        ? relaunchTerminal(terminal, taskState.sessions, taskState.projects)
        : null
    if (!replacement) {
      setTerminals((items) => items.map((item) =>
        item.id === oldId ? { ...item, exited: true, error: 'Terminal process exited.' } : item,
      ))
      return
    }
    const update = (id: string | null) => id === oldId ? replacement.id : id
    setTerminals((items) => items.map((item) => item.id === oldId ? replacement : item))
    setPaneGroups((groups) => groups.map((tree) => replacePaneId(tree, oldId, replacement.id)))
    setSelectedTerminalId(update)
    setStandaloneDock(update)
    setPaneZoom(update)
    setPaneFocus(update)
    if (terminal.owner) {
      const owner = terminal.owner
      setTerminalByTask((current) => current[owner] === oldId
        ? { ...current, [owner]: replacement.id }
        : current,
      )
    }
  }

  function reviewTerminalFile(ids: string[]) {
    const pending = fileEditors.terminalChanges(ids)[0]
    if (!pending) return false
    const { scope, target } = pending
    const pane = terminals.find(item => 'terminal:' + item.id === scope.taskId)
    if (!pane || (pane.owner && !pane.detached)) return false
    const client = paneClient(pane)
    if (!client || scope.daemon !== (pane.remote ? standaloneScope(pane.remote) : daemonIdentity))
      return false
    selectTerminal(pane)
    setProjectFile({
      id: crypto.randomUUID(), projectId: scope.taskId, cwd: scope.cwd, target,
      terminal: { anchor: pane.id, pane: pane.id, client, privateTask: scope.privateTask, remote: pane.remote },
    })
    return true
  }

  function closeTerminal(ids: string[], approved: ReturnType<typeof fileEditors.terminalChanges> = []) {
    const id = ids[0]
    const row = confirmedTerminalRow(sidebarTerminals, ids)
    if (!row) {
      setTerminalClose(null)
      setWorkspaceError('The terminal group changed. Review it before closing.')
      return
    }
    if (!fileEditors.releaseTerminalFiles(ids, approved)) {
      setTerminalClose(null)
      setWorkspaceError(desktopText(desktopPreferences.locale, 'terminal.close_file_changed'))
      reviewTerminalFile(ids)
      return
    }
    setProjectFile(file => file?.terminal && ids.includes(file.terminal.pane) ? null : file)
    for (const target of ids) {
      if (row.members.some((item) => item.id === target && item.deferred)) continue
      terminalCloseIntents.current.add(target)
      const item = row.members.find((entry) => entry.id === target)
      if (item && retainedTerminals.current.has(target)) {
        try {
          terminalHistory(item.remote ? standaloneScope(item.remote) : terminalCloseScope, item.scrollbackId ?? target).remove()
        } catch {
          setWorkspaceError('Could not remove the closed terminal’s history.')
        }
      }
      const queue = item ? paneCloseQueue(item) : terminalCloseQueue
      if (!queue.stage(target))
        setWorkspaceError(
          'Could not save the pending terminal close; keep the app open until it reconnects.',
        )
      if (item?.remote && !paneClient(item)) {
        terminalCloseIntents.current.delete(target)
        queue.release(target)
      }
    }
    if (terminalStorage && terminalLayoutReadOnly.current) {
      try {
        forgetClosedLayoutPanes(terminalStorage, terminalCloseScope,
          row.members.filter(item => ids.includes(item.id)), row.members)
      } catch {
        setWorkspaceError('The closed terminal could reappear because its saved tab could not be removed.')
      }
    }
    const terminal = terminals.find((item) => item.id === id)
    const remaining = withoutTerminal(terminals, row.members, ids)
    setTerminals(remaining)
    const survivor = row.members.find((item) => !ids.includes(item.id))?.id
    setPaneGroups((groups) => ids.reduce(removePane, groups))
    if (paneZoom && (ids.includes(paneZoom) || (visibleIds.length === 2 && visibleIds.includes(id))))
      setPaneZoom(null)
    if (survivor && terminal && terminalIsVisible(terminal)) {
      setPaneFocus(survivor)
      setTerminalFocusRequest((current) => current + 1)
    }
    if (standaloneDock && ids.includes(standaloneDock)) setStandaloneDock(survivor ?? null)
    if (selectedTerminalId && ids.includes(selectedTerminalId)) {
      const fallback = terminal?.owner && !terminal.detached
        ? null
        : remaining.findLast((item) => !item.owner || item.detached)?.id
      setSelectedTerminalId(survivor ?? fallback ?? null)
      if (!survivor && !fallback && selectedTask) setComposerFocus(current => ({
        taskId: selectedTask.id, sequence: (current?.sequence ?? 0) + 1,
      }))
    } else if (!survivor && selectedTask && ids.some(item => frames.has(item)) &&
        (standaloneDock || (!sideTerminal && !remaining.some(item => item.owner === selectedTask.id && !item.detached)) ||
          (showSideTerminal && pageTabs.length === 1))) {
      setComposerFocus(current => ({
        taskId: selectedTask.id, sequence: (current?.sequence ?? 0) + 1,
      }))
    }
    if (terminal?.owner && !terminal.detached && ids.includes(terminalByTask[terminal.owner])) {
      const owner = terminal.owner
      const replacement = remaining.find((item) => item.id === survivor) ??
        remaining.findLast((item) => item.owner === owner && !item.detached)
      setTerminalByTask((current) => {
        const next = { ...current }
        if (replacement) next[owner] = replacement.id
        else delete next[owner]
        return next
      })
    }
    setTerminalClose(null)
  }

  function requestCloseTerminal(id: string) {
    const terminal = terminals.find((item) => item.id === id)
    if (!terminal) return
    const files = fileEditors.terminalChanges([id])
    if (files.length || terminalCloseReason([terminal], !!paneClient(terminal)?.connected))
      setTerminalClose({ ids: [id], files })
    else closeTerminal([id])
  }

  function openTerminals(cycle = true) {
    if (!connectedClient) return
    setTerminalsExpanded(true)
    if (sidebarTerminals.length) {
      const index = sidebarTerminals.findIndex((row) =>
        row.members.some((terminal) => terminal.id === surfaceId),
      )
      if (cycle && index >= 0 && sidebarTerminals.length === 1) {
        setTerminalsExpanded(false)
        return
      }
      const next = index < 0 ? sidebarTerminals.length - 1 :
        cycle ? (index + 1) % sidebarTerminals.length : index
      selectTerminal(sidebarTerminals[next].anchor)
      return
    }
    const localHome = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
    if (daemonConfig.kind === 'external') {
      void createHomeTerminal(connectedClient)
      return
    }
    const cwd = localHome
    if (!cwd) {
      setWorkspaceError('Could not determine a directory for the terminal.')
      return
    }
    createTerminal(cwd)
  }

  const closingTerminal = terminals.find((item) => item.id === terminalToClose?.[0])
  const surfaceId = selectedTerminalId ?? standaloneDock ??
    (terminalPanelVisible ? taskTerminal?.id ?? null : null)
  const surface = terminals.find((item) => item.id === surfaceId)
  const visibleGroup = surface && (selectedTerminalId || standaloneDock ||
    (!surface.detached && surface.owner === selectedTaskId && surface.cwd === gitCwd))
    ? paneGroup(paneGroups, surface.id) : null
  const visibleIds = visibleGroup ? paneIds(visibleGroup) : []
  const zoomed = selectedTerminalId && paneZoom && visibleIds.includes(paneZoom) ? paneZoom : null
  const frames = visibleGroup ? paneFrames(zoomed ?? visibleGroup) : new Map<string, never>()
  function terminalDropAt(x: number, y: number) {
    for (const element of document.querySelectorAll('[data-terminal-drop]')) {
      const bounds = element.getBoundingClientRect()
      if (x >= bounds.left && x < bounds.right && y >= bounds.top && y < bounds.bottom)
        return element.getAttribute('data-terminal-drop')
    }
    return null
  }
  function startTerminalDrag(
    id: string,
    previousFocus = document.activeElement as HTMLElement | null,
    release?: () => void,
  ) {
    const row = sidebarTerminals.find(({ anchor }) => anchor.id === id)
    if (!row || terminalDrag.current || terminalToClose || !connectedClient?.connected) return false
    terminalDrag.current = {
      source: id, members: row.members.map((item) => item.id), navigation: navigationVersion.current,
      preview: null, panel: terminalPanelVisible, previousFocus, release,
      origin: captureTerminalPreview(sidebarTerminals, {
        selected: selectedTerminalId, dock: standaloneDock, zoom: paneZoom, focus: paneFocus,
      }),
    }
    setTerminalDragRevision(value => value + 1)
    return true
  }
  function moveTerminalDrag(x: number, y: number) {
    const drag = terminalDrag.current
    if (!drag || drag.navigation !== navigationVersion.current) return
    const hovered = document.elementFromPoint(x, y)?.closest('[data-terminal-row]')
      ?.getAttribute('data-terminal-row')
    if (hovered && hovered !== drag.source && hovered !== drag.preview) {
      const target = sidebarTerminals.find(({ anchor }) => anchor.id === hovered)
      if (target && !target.members.some((item) => drag.members.includes(item.id))) {
        drag.preview = hovered
        setSelectedTerminalId(null)
        setStandaloneDock(hovered)
        setTerminalPanelVisible(false)
        setPaneZoom(null)
        setPaneFocus(hovered)
      }
    }
    const hit = terminalDropAt(x, y)
    const target = sidebarTerminals.find(({ members }) => members.some((item) => item.id === hit))
    const limit = selectedTerminalId || standaloneDock ? paneLimit : taskPaneLimit
    const valid = target && target.anchor.remote?.transport === terminals.find(row => row.id === drag.source)?.remote?.transport &&
      joinPaneGroups(paneGroups, target.anchor.id, drag.source, limit) ? hit : null
    setTerminalDrop((current) => current === valid ? current : valid)
  }
  function endTerminalDrag(x: number, y: number, cancel: boolean) {
    const drag = terminalDrag.current
    terminalDrag.current = null
    setTerminalDrop(null)
    if (!drag) return
    drag.release?.()
    setTerminalDragRevision((value) => value + 1)
    const current = drag.navigation === navigationVersion.current
    const source = sidebarTerminals.find(({ anchor }) => anchor.id === drag.source)
    const targetId = !cancel && current ? terminalDropAt(x, y) : null
    const target = sidebarTerminals.find(({ members }) => members.some((item) => item.id === targetId))
    const limit = selectedTerminalId || standaloneDock ? paneLimit : taskPaneLimit
    const unchanged = sameDragGroup(source, drag.members)
    const joined = source && target && source.anchor.remote?.transport === target.anchor.remote?.transport &&
      unchanged && !terminalToClose && connectedClient?.connected
      ? joinPaneGroups(paneGroups, target.anchor.id, source.anchor.id, limit)
      : null
    if (joined && source && target) {
      setTerminals((items) => moveTerminalGroupAfter(items, drag.members, target.members.map((item) => item.id)))
      setPaneGroups(joined)
      setPaneZoom(null)
      setPaneFocus(drag.source)
      setTerminalFocusRequest((value) => value + 1)
      return
    }
    if (!cancel && current && source && target &&
      !target.members.some((item) => drag.members.includes(item.id)) &&
      source.members.length + target.members.length > limit)
      setWorkspaceError(desktopText(desktopPreferences.locale, 'terminal.split_at_max', { max: limit }))
    if (drag.preview && current) {
      const restored = restoreTerminalPreview(sidebarTerminals, drag.origin)
      setSelectedTerminalId(restored.selected)
      setStandaloneDock(restored.dock)
      setTerminalPanelVisible(drag.panel)
      setPaneZoom(restored.zoom)
      setPaneFocus(restored.focus)
    }
    if (current) requestAnimationFrame(() => {
      if (!terminalDrag.current && navigationVersion.current === drag.navigation &&
          drag.previousFocus && document.body?.contains(drag.previousFocus)) drag.previousFocus.focus()
    })
  }
  // Losing the source row can bypass pointerup and lostpointercapture.
  // Always release the persistence guard, even after navigation.
  useLayoutEffect(() => {
    const drag = terminalDrag.current
    if (!drag) return
    const source = sidebarTerminals.find(row => row.anchor.id === drag.source)
    if (drag.navigation !== navigationVersion.current || !sidebarVisible ||
        (!terminalsExpanded && !source?.anchor.pinned) || !sameDragGroup(source, drag.members) ||
        (drag.preview && !sidebarTerminals.some(row => row.anchor.id === drag.preview)) ||
        !connectedClient?.connected || terminalToClose) return endTerminalDrag(0, 0, true)
    const cancel = () => {
      if (terminalDrag.current === drag) endTerminalDrag(0, 0, true)
    }
    window.addEventListener('blur', cancel)
    return () => window.removeEventListener('blur', cancel)
  })
  function keyboardTerminalJoin(id: string) {
    const element = document.querySelector('[data-terminal-drop]')
    if (!element || !startTerminalDrag(id)) return
    const bounds = element.getBoundingClientRect()
    endTerminalDrag(bounds.left + bounds.width / 2, bounds.top + bounds.height / 2, false)
  }
  useEffect(() => {
    if (!visibleIds.length) return
    setTerminals((items) => {
      if (!items.some((item) => visibleIds.includes(item.id) && item.unreadCompletion)) return items
      return items.map((item) =>
        visibleIds.includes(item.id) && item.unreadCompletion
          ? { ...item, unreadCompletion: false }
          : item,
      )
    })
  }, [visibleIds.join(',')])
  const ambientGit = ambientGitCheckout(
    selectedTerminalId ?? standaloneDock,
    zoomed ?? (paletteTerminalId && frames.has(paletteTerminalId) ? paletteTerminalId :
      paneFocus && frames.has(paneFocus) ? paneFocus : surfaceId),
    terminals,
    !remoteSelected && !selectedTaskId && !draftTask
      ? allOrdinaryProjects.find((project) => project.id === focusedProjectId)
      : undefined,
  )
  ambientGitRef.current = ambientGit?.scope ?? null
  const ambientPane = ambientGit?.pane ? terminals.find(item => item.id === ambientGit.pane) : undefined
  const ambientClient = ambientPane?.remote ? terminalHosts.client(ambientPane.remote) : connectedClient
  const terminalGitWatcher = useRef<{ pane: string; completed: () => void } | null>(null)
  const [terminalGitRoot, setTerminalGitRoot] = useState<TerminalGitRoot | null>(null)
  useEffect(() => {
    if (!ambientGit?.pane || !ambientClient) {
      setTerminalGitRoot(null)
      return
    }
    const pane = ambientGit.pane
    const watcher = watchTerminalGitRoot(ambientClient, ambientGit.scope, ambientGit.cwd, setTerminalGitRoot)
    let timer: ReturnType<typeof setTimeout> | undefined
    terminalGitWatcher.current = {
      pane,
      completed() {
        // Let a following shell cwd marker switch watchers before probing the old directory.
        clearTimeout(timer)
        timer = setTimeout(() => {
          void watcher.refresh().then((unchanged) => {
            if (unchanged) invalidateTaskWorkspace(ambientClient, 'terminal:' + pane)
          }).catch(() => {
            // Keep the last display. Mutations independently verify their root.
          })
        }, 150)
      },
    }
    return () => {
      clearTimeout(timer)
      terminalGitWatcher.current = null
      watcher.stop()
    }
  }, [ambientClient, ambientGit?.scope, ambientGit?.cwd, ambientGit?.pane])
  const ambientHost = ambientPane?.remote
  function readAmbientProject() {
    if (!ambientHost) return undefined
    if (!terminalGitRoot || terminalGitRoot.client !== ambientClient ||
        terminalGitRoot.scope !== ambientGit?.scope || !terminalGitRoot.current()) return null
    if (!terminalGitRoot.root) return undefined
    const host = remoteWorkspace?.remotes.state.hosts[ambientHost.hostId]
    const catalog = host?.catalog
    if (host?.phase !== 'connected' || !catalog || !('type' in catalog)) return null
    return remoteTerminalGitDaemon(ambientHost.hostId, terminalGitRoot.root, catalog)
  }
  const ambientProject = useMemo(readAmbientProject, [
    ambientHost, ambientClient, ambientGit?.scope, terminalGitRoot, remoteWorkspace, allRemoteRows,
  ])
  const ambientOwnerScope = ambientHost ? JSON.stringify(['remote', ambientHost.transport]) : null
  const ambientOwner = useRemoteGitOwner(
    ambientProject && terminalGitRoot ? JSON.stringify([ambientProject, terminalGitRoot.root]) : null,
    ambientOwnerScope,
  )
  const privateTerminal = useMemo(() => !!ambientPane?.owner && !terminalHistoryAllowed(ambientPane.owner, [
    ...(taskState?.sessions ?? []), ...Object.values(draftTasks),
  ]), [ambientPane?.owner, taskState?.sessions, draftTasks])
  const terminalGitAvailable = desktopPreferences.gitPanel && !!selectedTerminalId && !githubPageOpen && !projectFile &&
    !!ambientGit?.pane && !!terminalGitRoot && terminalGitRoot.client === ambientClient &&
    terminalGitRoot.scope === ambientGit.scope && terminalGitRoot.current() &&
    ambientProject !== null && (!ambientProject || (ambientOwner.state === 'ready' && ambientOwner.current()))
  const standaloneGit = ambientHost ? standaloneScope(ambientHost) : daemonIdentity
  const terminalDraft = useMemo(createTerminalGitDraft, [
    selectedTerminalId, ambientGit?.pane, ambientClient, standaloneGit, taskPanel, desktopPreferences.gitPanel, privateTerminal,
  ])
  useEffect(() => {
    if (!selectedTerminalId || taskPanel !== 'git') return
    return ambientClient?.subscribeConnectionState(state => {
      if (state !== 'connected') terminalDraft.clear()
    })
  }, [selectedTerminalId, taskPanel, ambientClient, terminalDraft])
  const [terminalGitRevision, setTerminalGitRevision] = useState(0)
  const refreshTerminalGit = useCallback(() => setTerminalGitRevision(value => value + 1), [])
  const [terminalPanelTarget, setTerminalPanelTarget] = useState<{
    visit: TerminalGitRoot
    project?: string
    daemon: string
    cwd: string
    draft: TerminalGitDraft
    owner: typeof terminalDraft
    verifyRoot: TerminalGitRoot['verifyRoot']
    recovered?: () => boolean
  } | null>(null)
  useEffect(() => {
    if (!terminalGitAvailable || taskPanel !== 'git' || !terminalGitRoot || !ambientGit?.pane ||
        ambientProject === null) {
      setTerminalPanelTarget(null)
      return
    }
    try {
      const target = bindTerminalGit(localStorage, standaloneGit, ambientGit.cwd, terminalGitRoot, ambientProject)
      if (!target) throw new Error()
      const draft = terminalDraft.resolve(target, terminalGitRoot.root)
      setTerminalPanelTarget({ ...target, visit: terminalGitRoot, project: ambientProject, draft, owner: terminalDraft })
    } catch {
      setTerminalPanelTarget(null)
      setMode(null)
      setWorkspaceError('Another Git operation needs attention.')
    }
  }, [terminalGitAvailable, taskPanel, terminalGitRoot, ambientGit?.scope, ambientProject, standaloneGit, terminalDraft, terminalGitRevision])
  const terminalPanel = terminalGitAvailable && taskPanel === 'git' && terminalPanelTarget &&
    terminalPanelTarget.owner === terminalDraft && terminalPanelTarget.visit === terminalGitRoot &&
    terminalPanelTarget.project === ambientProject
    ? terminalPanelTarget : null
  const terminalFiles = terminalPanel && ambientGit?.pane
    ? terminalFileScope(ambientGit.pane, ambientHost, daemonIdentity, terminalPanel.cwd, privateTerminal)
    : null
  useEffect(() => {
    if (!terminalPanel || !panelShortcutFocus.current) return
    // A later cd or split change must not take focus from the shell.
    panelShortcutFocus.current = null
    taskPanelElement()?.focus()
  }, [terminalPanel])
  function focusStandaloneTerminal() {
    if (ambientGit?.pane) terminalActions.current.get(ambientGit.pane)?.restoreFocus()
  }
  const split = frames.size > 1
  // Imported sidebar records do not own a PTY until first shown. Once
  // mounted, keep the shell alive while another surface is selected.
  useEffect(() => {
    if (!visibleIds.length || !terminals.some((item) => item.deferred && frames.has(item.id))) return
    setTerminals((items) => items.map((item) =>
      item.deferred && frames.has(item.id) ? { ...item, deferred: false } : item,
    ))
  }, [terminals, paneGroups, surfaceId, zoomed, visibleGroup])

  function splitTerminal(terminal: (typeof terminals)[number], down: boolean) {
    if (!terminalIsVisible(terminal) || terminalToClose || !surface || !paneClient(terminal)?.connected) return
    const id = crypto.randomUUID()
    const limit = selectedTerminalId || standaloneDock ? paneLimit : taskPaneLimit
    const groups = splitPane(paneGroups, terminal.id, id, down, limit)
    if (groups === paneGroups) {
      setWorkspaceError(desktopText(desktopPreferences.locale, 'terminal.split_at_max', { max: limit }))
      return
    }
    const directory = splitDirectory(terminals, paneGroups, terminal.id) || terminal.cwd
    setTerminals((items) => [...items, {
      id, owner: terminal.owner, detached: terminal.detached, cwd: terminal.cwd, remote: terminal.remote, openedAt: Date.now(),
      launchDirectory: directory, title: 'Terminal', error: null, exited: false,
      shell: { workingDirectory: directory, running: false, lastExit: null },
    }])
    setPaneGroups(groups)
    setPaneZoom(null)
    setPaneFocus(id)
    setTerminalEscapeArm(null)
  }

  function paneMenu(terminal: (typeof terminals)[number]) {
    return <TerminalPaneMenu
      grouped={visibleIds.length > 1}
      full={visibleIds.length >= (selectedTerminalId || standaloneDock ? paneLimit : taskPaneLimit)}
      maximized={zoomed === terminal.id}
      standalone={!!selectedTerminalId}
      split={(down) => splitTerminal(terminal, down)}
      toggle={() => toggleTerminalMaximize(terminal)}
      moveOut={() => {
        setPaneGroups((groups) => removePane(groups, terminal.id))
        selectTerminal(terminal, [])
      }}
      unsplit={() => {
        setPaneGroups((groups) => groups.filter((group) => group !== visibleGroup))
        selectTerminal(terminal, [])
      }}
    />
  }

  function toggleTerminalMaximize(terminal: (typeof terminals)[number]) {
    if (!terminalIsVisible(terminal) || terminalToClose) return
    terminalHomeGeneration.current++
    setTerminalEscapeArm(null)
    setPaneFocus(terminal.id)
    if (selectedTerminalId && visibleIds.length > 1) {
      setPaneZoom(zoomed === terminal.id ? null : terminal.id)
    } else if (selectedTerminalId === terminal.id) {
      setSelectedTerminalId(null)
      if (terminal.owner && !terminal.detached) {
        setTerminalByTask((current) => ({ ...current, [terminal.owner!]: terminal.id }))
        setTerminalPanelVisible(true)
      } else {
        setTerminalPanelVisible(false)
        setStandaloneDock(terminal.id)
      }
    } else {
      setStandaloneDock(null)
      setSelectedTerminalId(terminal.id)
    }
    setTerminalFocusRequest((current) => current + 1)
  }

  function terminalIsVisible(terminal: (typeof terminals)[number]) {
    return frames.has(terminal.id) && (!sideTerminal || (showSideTerminal && !remoteSelected))
  }

  function hideDockedTerminal(terminal: (typeof terminals)[number]) {
    setTerminalEscapeArm(null)
    if (showSideTerminal) setMode(null)
    const standalone = !!standaloneDock && terminalIsVisible(terminal)
    if (standalone) setStandaloneDock(null)
    else setTerminalPanelVisible(false)
    const taskId = standalone ? selectedTaskId : terminal.owner
    if (!taskId) return
    setComposerFocus((current) => ({
      taskId,
      sequence: (current?.sequence ?? 0) + 1,
    }))
  }

  const sideTerminal = sideTerminalScopes.has(pageScope) && !selectedTerminalId &&
    (remoteSelected ? remoteDockSurface === 'side' : !standaloneDock && !!frames.size)
  const showSideTerminal = sideTerminal && activeTab?.kind === 'terminal' && !githubPageOpen && !projectFile
  const terminalHeaderKeys = useTerminalHeaderKeys()
  const dockEscape = terminalEscapeGroup(terminals, visibleIds, terminalEscapeArm)
  useEffect(() => {
    if (terminalEscapeArm && (!dockEscape.deadline || selectedTerminalId || (sideTerminal && !showSideTerminal)))
      setTerminalEscapeArm(null)
  }, [dockEscape.deadline, terminalEscapeArm, selectedTerminalId, sideTerminal, showSideTerminal])
  const sideWidthLimit = filesWidthLimit(workspaceWidth, sidebarVisible ? sidebarWidth : 0)
  const expandedWidth = panelExpanded ? maximizedPanelWidth(workspaceWidth, sidebarVisible ? sidebarWidth : 0) : 0
  const terminalWidth = expandedWidth || Math.min(sideWidthLimit, desktopFilesWidth ?? 320)
  const taskPanelAvailable = !selectedTerminalId && !githubPageOpen && !projectFile &&
    (remoteSelected ? !!paletteRemoteTarget : !!(gitCwd && connectedClient && selectedTask))

  // Boss chat owns its managed tabs. Employee tasks and standalone
  // terminals still have their own checkouts and Git controls.
  const gitToggleEnabled = !bossPanels && panelShortcutAvailable(
    'git', desktopPreferences.gitPanel, taskPanelAvailable || terminalGitAvailable, pageTabs.length,
  )
  const rightToggleEnabled = panelShortcutAvailable(
    'right', desktopPreferences.gitPanel, taskPanelAvailable, pageTabs.length,
  )
  const panelTask = remoteSelected ? remoteRow?.task : selectedTask
  const planningTask = !selectedTerminalId && panelTask?.boss_managed && panelTask.archived_at == null &&
    panelTask.planning?.finalizedAt == null && panelTask.planning?.planFile &&
    (!remoteSelected || remoteRow?.target.identity === panelIdentity) ? panelTask : null
  const planPath = planningTask?.planning?.planFile ?? null
  function openLinkedPlanFile(path: string, location?: PlanLocation) {
    if (!planPath || planVisit !== navigationVersion.current) return
    setPanelTabs(state => openPlanFile(state, panelScope, planPath, path, location))
    setMode(undefined)
  }
  const planVisit = navigationVersion.current
  async function handoffPlan(client: WakuClient) {
    if (!planningTask) return
    const target = remoteRow?.target
    // A finalized plan disappears from the remote sidebar before the
    // approval reply can arrive. Keep the original host identity and visit.
    const current = () => {
      if (planVisit !== navigationVersion.current || selectedTerminalRef.current) return false
      if (!target) return connectedClientRef.current === client &&
        selectedTaskRef.current?.id === planningTask.id
      return !!remoteWorkspace && workspaceCatalogs.current === remoteWorkspace.catalogs &&
        remoteWorkspace.remotes.identityFor(target.hostId) === target.identity &&
        remoteWorkspace.remotes.clientFor(target.hostId) === client
    }
    try {
      const chat = await openPlanBoss(client, planningTask, current)
      if (!chat || !current()) return
      if (target && remoteWorkspace) {
        await remoteWorkspace.remotes.connect(target.hostId)
        if (!current()) return
        await openRemoteTask({ ...target, projectId: chat.project_id, sessionId: chat.id })
      } else {
        // Existing chats arrive as list projections. Preserve resident detail.
        setTaskState(state => state && !state.sessions.some(row => row.id === chat.id)
          ? { ...state, sessions: [...state.sessions, chat] } : state)
        navigationVersion.current++
        setSelectedTaskId(chat.id)
        refreshWorkspace.current?.()
      }
    } catch {
      if (current()) setWorkspaceError('The plan was finalized, but the Boss chat could not be opened.')
    }
  }
  const { document: planDocument, displayed, approval, refresh: planRefresh } = usePlanApproval(
    planningTask ? (remoteSelected ? remoteFinderClient ?? null : connectedClient) : null,
    planningTask?.id ?? null,
    planPath,
    planPrompt.prompt,
    () => {
      setPanelTabs(state => {
        const next = syncPlanTab(state, panelScope, planPath, true)
        return { ...next, selected: { ...next.selected, [panelScope]: 'plan:' + panelScope } }
      })
      setProjectFile(null)
      setMode(undefined)
    },
    handoffPlan,
  )
  const planSent = useMemo(() => planningTask && approvalSent(planningTask as AgentSession, approval.prompt),
    [planningTask, approval.prompt])
  const panelClient = remoteSelected ? remoteFinderClient : connectedClient
  const pullProjectPath = remoteSelected
    ? remoteRow && remoteRow.target.identity === panelIdentity && !remoteRow.status
      ? remoteWorkspace?.catalogs.hosts[remoteRow.target.hostId]?.catalog?.projects.find(project => project.id === remoteRow.target.projectId)?.path
      : undefined
    : taskState?.projects.find(project => project.id === panelTask?.project_id)?.path
  const pullControl = desktopPreferences.sidebarPullRequests && panelTask && !panelTask.boss_managed &&
    panelClient && pullProjectPath && !selectedTerminalId && !githubPageOpen && !projectFile ? (
      <TaskPullRequest key={pageScope} task={panelTask as AgentSession} client={panelClient} cwd={pullProjectPath}
        open={entry => activateTab(taskPullRequestTab(panelScope, panelTask.project_id, pullProjectPath, entry))} />
    ) : null
  const localGithub: GithubDestination = {
    client: connectedClient,
    current: item => !!connectedClient?.connected && connectedClientRef.current === connectedClient &&
      !!localCatalog.current.taskState?.projects.some(project => project.id === item.projectId && project.path === item.cwd),
  }
  const panelGithub: GithubDestination = remoteSelected ? {
    client: remoteFinderClient ?? null,
    remote: remoteRow?.target,
    current: item => remoteRow?.target.projectId === item.projectId && remoteFinderCurrentVisit() &&
      !!remoteWorkspace?.catalogs.hosts[remoteRow.target.hostId]?.catalog?.projects.some(
        project => project.id === item.projectId && project.path === item.cwd,
      ),
  } : localGithub
  function openProjectDraft(
    item: Pick<InboxDetail, 'projectId' | 'cwd'>,
    destination: GithubDestination,
    github?: { prompt: string; fixBranch?: string | null },
  ) {
    if (!destination.current(item)) throw new Error('The project or daemon connection changed.')
    const target = destination.remote
    if (!target) return startDraft(item.projectId, true, github)
    if (!startRemoteProjectDraft(target.hostId, target.identity, item.projectId, { github }))
      throw new Error('Could not open the remote project draft.')
    setGithubPage(null)
  }
  function startGithubTask(item: InboxDetail, fixChecks: boolean, destination: GithubDestination) {
    openProjectDraft(item, destination, { prompt: githubTaskPrompt(item, fixChecks) })
  }
  async function fixGithubTask(item: InboxDetail, repo: string, current: () => boolean, destination: GithubDestination) {
    const { client, remote } = destination
    const projectCurrent = () => current() && destination.current(item)
    if (!client || !projectCurrent() || item.kind !== 'pullRequest')
      throw new Error('The project or daemon connection changed.')
    const store = remote ? remoteDraftStore(remote.identity) : drafts$
    if (!['ready', 'disabled'].includes(store.status)) throw new Error('The project draft is still loading.')
    const prompt = githubFixPrompt(item.detail)
    const fetched = await fetchGithubFixBranch(client, item, repo, projectCurrent)
    if (!projectCurrent()) return
    const note = fetched.error
      ? `\n\nNote: ${fetched.error}; checking out the pull request branch was left to you (\`gh pr checkout ${item.detail.summary.number}\`).`
      : ''
    openProjectDraft(item, destination, { prompt: prompt + note, fixBranch: fetched.branch })
  }
  const wireframeCwd = remoteSelected ? remoteTaskFileScope?.cwd : gitCwd
  const experiments = useDesktopExperiments(connectedClient)
  const { enabled: wireframesEnabled, requests: wireframes, revision: wireframeRevision } =
    useWireframeRequests(connectedClient, remoteWorkspace, experiments.wireframes)
  const [requestedPlan, setRequestedPlan] = useState<{
    client: WakuClient; session: string; path: string; reveal: () => boolean
  } | null>(null)
  const wireframeFeedback = panelTask && panelClient && panelTask.archived_at == null ? {
      focus() {
        if (planVisit !== navigationVersion.current) return
        if (remoteSelected) remoteFocus.current?.()
        else setComposerFocus(current => ({
          taskId: panelTask.id, sequence: (current?.sequence ?? 0) + 1,
        }))
      },
      async stage(text: string, focus: boolean) {
        const client = panelClient
        if (!client) throw new Error('The planning task changed.')
        const target = remoteRow?.target
        const active = () => planVisit === navigationVersion.current && (target
          ? !!remoteFinderVisit?.()
          : selectedTaskRef.current?.id === panelTask.id && !selectedTerminalRef.current)
        const current = () => {
          if (!client.connected) return false
          if (target) {
            if (!remoteWorkspace || workspaceCatalogs.current !== remoteWorkspace.catalogs ||
                remoteWorkspace.remotes.identityFor(target.hostId) !== target.identity ||
                remoteWorkspace.remotes.clientFor(target.hostId) !== client) return false
            const catalog = remoteWorkspace.catalogs.hosts[target.hostId]?.catalog
            const latest = catalog && 'type' in catalog
              ? catalog.sessions.find(item => item.id === panelTask.id) : undefined
            return canStageWireframeFeedback(panelTask, latest, active(), focus)
          }
          if (connectedClientRef.current !== client) return false
          const latest = localCatalog.current.taskState?.sessions.find(item => item.id === panelTask.id)
          return canStageWireframeFeedback(panelTask, latest, active(), focus)
        }
        const store = target ? remoteDraftStore(target.identity) : drafts$
        await stageWireframeFeedback(client, store, panelTask, text, current, active())
        if (focus && current()) this.focus()
      },
    } : undefined
  const fileWireframes = wireframesEnabled && panelClient && wireframeCwd && panelTask && wireframeFeedback &&
    !panelTask.boss_managed && !selectedTerminalId && panelTask.workspace?.kind !== 'newWorktree'
    ? { client: panelClient, session: panelTask.id, cwd: wireframeCwd, feedback: wireframeFeedback }
    : null
  const planAnnotations = planningTask && wireframeFeedback && approval.client && !approval.pending && !approval.finalized && !planSent ? {
      session: planningTask.id,
      store: remoteRow ? remoteDraftStore(remoteRow.target.identity) : drafts$,
      ...wireframeFeedback,
      async commit(passage: AnnotationPassage, comment: string | null) {
        const target = remoteRow?.target
        const current = target && remoteWorkspace
          ? remoteFinderVisit?.() && remoteWorkspace.remotes.identityFor(target.hostId) === target.identity &&
            remoteWorkspace.remotes.clientFor(target.hostId) === approval.client
          : !remoteSelected && selectedTaskRef.current?.id === planningTask.id &&
            connectedClientRef.current === approval.client
        if (!current || planVisit !== navigationVersion.current || passage.file?.path !== planPath)
          throw new Error('The planning task changed. Select the passage again.')
        const store = target ? remoteDraftStore(target.identity) : drafts$
        await savePlanPassage(store, planningTask, passage, comment)
      },
    } : undefined
  const planWireframeRequest = requestedPlan && requestedPlan.client === panelClient &&
    requestedPlan.session === panelTask?.id && requestedPlan.path === planPath ? requestedPlan.reveal : undefined
  const planReady = useMemo(() => planHasContent(planDocument), [planDocument])
  useEffect(() => {
    if (panelTask && (planReady || pageTabs.some(tab => tab.kind === 'plan')))
      setPanelTabs(state => syncPlanTab(state, panelScope, planPath, planReady))
  }, [panelScope, panelTask?.id, planPath, planReady])
  const panelCwd = remoteSelected ? paletteRemoteTarget?.cwd : gitCwd
  const [savedReviews] = useState(() => new Map<string, TaskReviews>())
  const reviewCheckout = panelCwd && !selectedTerminalId && panelTask &&
    pageTabs.some(tab => tab.kind === 'git' || tab.kind === 'review')
    ? JSON.stringify([remoteSelected ? paletteRemoteTarget?.daemon : daemonIdentity, panelCwd]) : null
  const reviewRevision = reviewCheckout && paletteTaskCheckout(
    panelTask as AgentSession, remoteSelected ? paletteRemoteTarget?.projectPath ?? null : taskProjectPath ?? null,
  )
  const reviewTabOpen = pageTabs.some(tab => tab.kind === 'review')
  const reviewTreeVisit = useMemo(createReviewTreeVisit, [
    panelScope, panelClient, reviewCheckout, reviewRevision, reviewTabOpen,
  ])
  const reviews = useMemo(() => {
    if (!reviewCheckout || !reviewRevision || !panelClient || !panelTask) return null
    return taskCommitReviews(savedReviews.get(panelScope), panelScope, reviewRevision,
      { client: panelClient, checkout: reviewCheckout, task: panelTask })
  }, [panelScope, panelClient, reviewCheckout, reviewRevision])
  useLayoutEffect(() => pruneTaskReviews(savedReviews, panelTabs.tabs), [panelTabs.tabs])
  useLayoutEffect(() => {
    if (!reviews || !reviewCheckout || !panelTask) return
    savedReviews.set(panelScope, reviews)
    return registerCommitReviews({
      client: reviews.client, checkout: reviewCheckout, task: panelTask,
    }, reviews.reviews)
  }, [reviews, panelScope, reviewCheckout])
  const panelStorageScope = remoteSelected ? paletteRemoteScope : selectionScope
  const panelTaskId = !selectedTerminalId && panelTask && panelTaskEligible(panelTask) &&
    (remoteSelected ? remoteRow?.target.identity === panelIdentity : !draftTask)
      ? panelTask.id : null
  const layoutOwner = useMemo<PanelOwner | null>(() => {
    if (!panelTaskId || !panelStorageScope || !panelCwd || !terminalStorage) return null
    return {
      scope: pageScope, task: panelTaskId, storageScope: panelStorageScope, treeScope: panelStorageScope,
      cwd: panelCwd, local: !remoteSelected && daemonConfig.kind === 'unconfigured',
    }
  }, [panelTaskId, panelStorageScope, panelCwd, terminalStorage, pageScope, remoteSelected])
  const [loadedPanel, setLoadedPanel] = useState<PanelOwner | null>(null)
  const panelWrites = useRef(new Map<string, string | null>())
  useEffect(() => {
    if (!layoutOwner || !terminalStorage) return
    const owner = layoutOwner
    const key = panelLayoutKey(owner)
    if (!panelWrites.current.has(JSON.stringify([key, pageScope]))) {
      try {
        const saved = readPanelLayout(terminalStorage, owner, legacyPanels.current, (id, legacy) => {
          // The remote dock validates its own restored PTYs after resolving its transport.
          if (remoteSelected) return id
          return taskPanelTerminals.restore(id, legacy)
        }, desktopPreferences.gitPanel, id => {
          const child = panelSessions.find(row => row.id === id)
          if (!panelTask || !child || !ownsSideChat(panelTask, child)) return
          return sideChatTab(pageScope, chatDaemon, panelTask, child, sideLabel, false)
        })
        panelWrites.current.set(JSON.stringify([key, pageScope]), null)
        if (saved && !pageTabs.length && !(pageScope in panelModes)) {
          setPanelTabs(current => restorePanelTabs(current, pageScope, saved))
          setMode(saved.mode)
          if (saved.maximized) setMaximizedTabs(state => setMaximizedTab(state, pageScope, saved.maximized))
          if (saved.tabs.some(tab => tab.kind === 'terminal'))
            setSideTerminalScopes(scopes => new Set(scopes).add(pageScope))
        }
      } catch {
        setWorkspaceError('Could not restore the saved right panel.')
        return
      }
    }
    setLoadedPanel(owner)
  }, [layoutOwner, terminalStorage])
  useEffect(() => {
    if (!wireframesEnabled) {
      setRequestedPlan(null)
      return
    }
    if (!panelTask || panelTask.archived_at != null || !panelClient?.connected ||
        selectedTerminalId || githubPageOpen || projectFile || daemonSettings) return
    if (remoteSelected && (!remoteFinderVisit?.() || remoteRow?.target.identity !== panelIdentity)) return
    if (!planPath && (!fileWireframes || (remoteSelected && !remoteFinderCurrentVisit()))) return
    const path = wireframes.take(panelClient, panelTask.id)
    if (!path) return
    const id = crypto.randomUUID()
    if (planPath && wireframeDestination(path, planPath) === 'plan') {
      setRequestedPlan({ client: panelClient, session: panelTask.id, path: planPath, reveal: wireframeReveal() })
      setPanelTabs(state => {
        const next = syncPlanTab(state, panelScope, planPath, true)
        return { ...next, selected: { ...next.selected, [panelScope]: 'plan:' + panelScope } }
      })
      setMode(undefined)
    } else if (fileWireframes && wireframeCwd) {
      const target: GitFileTarget = { path, root: wireframeCwd, source: 'worktree', wireframeRequest: id }
      if (remoteSelected) openRemoteWorkspaceFile(target)
      else {
        setFileToOpen({ id, taskId: panelTask.id, cwd: wireframeCwd, daemon: daemonIdentity, target })
        openFilesPanel(panelScope, 'link')
      }
    }
  }, [wireframesEnabled, wireframeRevision, wireframes, panelClient, panelTask?.id, panelTask?.archived_at,
    selectedTerminalId, githubPageOpen, projectFile, daemonSettings, remoteSelected, panelIdentity, wireframeCwd, panelScope, planPath])
  useEffect(() => {
    if (!layoutOwner || loadedPanel !== layoutOwner || mode === 'files' || !terminalStorage || terminalDrag.current) return
    const key = panelLayoutKey(layoutOwner)
    const encoded = encodePanelLayout(layoutOwner, pageTabs, selectedTab?.id, mode, maximized)
    const visit = JSON.stringify([key, layoutOwner.scope])
    const previous = panelWrites.current.get(visit)
    if (previous === encoded || (previous === null && !pageTabs.length && mode === undefined)) return
    try {
      terminalStorage.setItem(key, encoded)
      panelWrites.current.set(visit, encoded)
    } catch {
      setWorkspaceError('Could not save the right panel layout.')
    }
  }, [layoutOwner, loadedPanel, terminalStorage, pageTabs, selectedTab?.id, mode, maximized, terminalDragRevision])

  const remoteTabId = remoteSelected && activeTab?.kind === 'terminal' ? activeTab.id : null
  const syncRemoteTabs = useCallback((
    rows: TerminalTab[], selected: string | null, reveal: boolean, restoring: boolean,
  ) => {
    const requested = (reveal || terminalRequest.current === pageScope) && !!selected
    const dockable = selected && rows.some(row => row.members.includes(selected))
    // Removing an oversized group must not activate the neighboring terminal over it.
    const removed = !restoring && remoteTabId && !rows.some(row => row.members.includes(remoteTabId))
    if (requested || (removed && selected && !dockable)) {
      const next = dockable ? undefined : null
      setPanelModes(current => current[pageScope] === next ? current : {...current, [pageScope]: next})
    }
    if (requested) terminalRequest.current = null
    setPanelTabs(current => syncTerminalTabs(current, pageScope, rows, requested ? selected : null, restoring))
  }, [pageScope, remoteTabId])
  useEffect(() => {
    if (remoteSelected || !sideTerminalScopes.has(pageScope) || !selectedTaskId || !gitCwd) return
    // Wait for the ownership pass to replace the old pane IDs before syncing tabs.
    if (terminals.some(pane => pane.owner === selectedTaskId && terminalCloseIntents.current.has(pane.id))) return
    const rows = taskPanelTerminals.rows.map(({ anchor, members }) => ({
      id: anchor.id, label: anchor.customTitle || anchor.title,
      commandIcon: anchor.command?.icon ?? anchor.commandIcon, members: members.map(item => item.id),
    }))
    const selected = terminalPanelVisible ? terminalByTask[selectedTaskId] : null
    const requested = terminalRequest.current === pageScope && !!selected
    if (requested) terminalRequest.current = null
    setPanelTabs(current => syncTerminalTabs(current, pageScope, rows, requested ? selected : null))
  }, [pageScope, remoteSelected, sideTerminalScopes, selectedTaskId, gitCwd, sidebarTerminals, terminalPanelVisible, terminalByTask])

  // Closing a browser or review can reveal a different shell than the last focused one.
  useEffect(() => {
    if (remoteSelected || activeTab?.kind !== 'terminal') return
    if (selectedTaskId && taskPanelTerminals.tabs.has(activeTab.id)) {
      setTerminalByTask(current => current[selectedTaskId] === activeTab.id ? current :
        {...current,[selectedTaskId]:activeTab.id})
      setTerminalPanelVisible(true)
      setTerminalFocusRequest(current => current + 1)
    }
  }, [pageScope, activeTab?.id])
  function selectPanelTab(tab: PanelTab) {
    if (tab.kind === 'terminal' && activeTab?.id === tab.id) {
      if (remoteSelected) remoteTerminal.current?.({ type: 'select', id: tab.id })
      else {
        const terminal = taskPanelTerminals.tabs.get(tab.id)
        if (!terminal) return
        selectTerminal(terminal)
      }
    }
    activateTab(tab)
  }
  function requestCloseGroup(id: string) {
    const group = sidebarTerminals.find(row => row.members.some(item => item.id === id))
    if (!group) return
    const ids = group.members.map(item => item.id)
    const files = fileEditors.terminalChanges(ids)
    if (files.length || terminalCloseReason(group.members, !!paneClient(group.anchor)?.connected)) {
      terminalCloseOrigin.current = focusedTerminalId && ids.includes(focusedTerminalId)
        ? focusedTerminalId : id
      setTerminalClose({ ids, files })
    } else closeTerminal(ids)
  }
  function closeTab(tab: PanelTab) {
    if (tab.kind === 'sideChat') {
      void removeSideTab(tab)
      return
    }
    if (tab.kind === 'terminal') {
      if (remoteSelected) remoteTerminal.current?.({ type: 'closeGroup', id: tab.id })
      else requestCloseGroup(tab.id)
      return
    }
    if (tab.kind === 'files') {
      setFileToOpen(null)
      setRemoteFileRequest(null)
    }
    if (tab.kind === 'git' && activeTab?.id === tab.id && pageTabs.length > 1) {
      // Closing Git from the composer must not pull focus into its neighbor.
      if (taskPanelElement()?.contains(document.activeElement))
        panelShortcutFocus.current ??= { scope: panelScope, previous: null }
      else panelShortcutFocus.current = null
    }
    setPanelTabs(current => closePanelTab(current, tab))
    if (tab.kind === 'paste' && activeTab?.id === tab.id && pageTabs.length === 1 && tab.current())
      tab.restoreFocus()
  }
  function closeWorkspacePanel() {
    if (activeTab && (activeTab.kind === 'files' || activeTab.kind === 'review')) closeTab(activeTab)
    else setTaskPanel(null)
  }
  function chooseSurface(choice: PanelChoice) {
    if (choice === 'browser') return openBrowserTab()
    if (choice === 'terminal') {
      terminalRequest.current = pageScope
      setMode(undefined)
      setSideTerminalScopes(scopes => new Set(scopes).add(pageScope))
      if (remoteSelected) remoteTerminal.current?.('new')
      else if (gitCwd && selectedTask) createTerminal(gitCwd, selectedTask.id)
    } else setTaskPanel(choice === 'files' ? 'files' : 'right')
  }

  function focusPanelTask() {
    if (remoteSelected) remoteFocus.current?.()
    else if (selectedTask) setComposerFocus(current => ({
      taskId: selectedTask.id, sequence: (current?.sequence ?? 0) + 1,
    }))
  }
  function focusComposerCommand() {
    if (selectedTerminalId || githubPageOpen) return
    setDaemonSettings(null)
    if (!visiblePanelPrompt()?.focusUnlessFocused()) focusPanelTask()
  }
  const terminalSwitch = useRef<TerminalTaskSwitch | null>(null)
  function workspaceShortcut(action: WorkspaceShortcut, terminalId?: string) {
    if (isTerminalPicker(action)) {
      const picker = terminalPicker(action)
      if (terminalId && taskAvailable && !showWatch && !projectFile && !rushPage &&
          !transcriptFindOpen && !userInput && !permission && !daemonRequest && activePrompt()) {
        const command = picker.kind === 'branch' ? branchCommand : workspaceCommand
        command.current?.terminal(picker.step, terminalId)
      }
      return
    }
    if (isTerminalAccess(action)) {
      if (terminalId && taskAvailable && !showWatch && !projectFile && !rushPage &&
          !transcriptFindOpen && !userInput && !permission && !daemonRequest)
        activePrompt()?.terminalAccess(action, terminalId)
      return
    }
    if (isTerminalSwitch(action)) {
      if (terminalId && !scriptPicker && promptTemplateBody === null)
        terminalSwitch.current?.(terminalSwitchActions[action], terminalId, captureShortcutFocus(terminalId))
      return
    }
    if (action === 'toggleProjects' && pageSwitcher.isOpen()) {
      return pageSwitcher.cycle(projectVisitOrder(undefined, switchTasks, recentTaskIds()).keys())
    }
    if (commandPaletteOpen || scriptPicker || projectPickerOpen ||
        promptTemplateBody !== null || finderProjectPickerOpen || imageViewerOpen || terminalToClose ||
        document.querySelector('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]')) return
    if (action === 'viewRestored') return viewRestoredTask()
    if (action === 'toggleAutomations')
      return githubPage === 'automations' ? closeGithubPage() : openAutomations(terminalId)
    if (action === 'inbox') return toggleInbox(terminalId)
    if (action === 'toggleProjects' || action === 'viewIssue') {
      if (daemonSettings) return
      if (action === 'viewIssue') {
        if (lastIssue) viewCreatedIssue(lastIssue, terminalId)
        return
      }
      if (browserProject) return pageSwitcher.cycle(projectVisitOrder(undefined, switchTasks, recentTaskIds()).keys())
      return openProjects(terminalId)
    }
    if (action === 'fps') return setFpsVisible(visible => !visible)
    if (action === 'sidebar') return toggleSidebar()
    if (fileFinderOpen || remoteFinderOpen) return
    if (action === 'newTask' || action === 'newTaskIn' || action === 'newProject') {
      if (phase !== 'connected' || !connectedClient?.connected) return
      if (action === 'newTaskIn') return openTaskProjectPicker()
      if (action === 'newProject') return openProjectPicker()
      return newTaskCommand(terminalId)
    }
    if (action === 'focusComposer') return focusComposerCommand()
    if (action === 'run-script') return openProjectScripts(terminalId)
    if (daemonSettings && !(action === 'save' && projectFile && previewOwner)) return
    if (action === 'settings') {
      if (workspaceCatalogs.current) setDaemonSettings({ page: 'general' })
      return
    }
    if (action === 'usage' || action === 'modelPicker') {
      if (!terminalId || !taskAvailable || showWatch || projectFile || rushPage) return
      if (action === 'usage') activePrompt()?.toggleUsage(captureShortcutFocus(terminalId))
      else activeModelCommand()?.open()
      return
    }
    if (isTerminalNavigation(action)) {
      if (desktopSelectionReady && connectedClient && taskState) navigateWorkspace(action)
      return
    }
    if (action === 'copy-directory') {
      runTaskShortcut(action)
      return
    }
    if (action === 'save' || action === 'sync-branch') {
      const openSync = () => {
        syncPreviousFocus.current = captureShortcutFocus(terminalId)
        setPaletteTerminalId(terminalId ?? null)
        setCommandPaletteOpen('sync')
      }
      if (action === 'sync-branch') return openSync()
      return routeSaveShortcut(openSync, { plan: planVisible, terminal: !!terminalId, report: pushNotice })
    }
    if (action === 'git' ? gitToggleEnabled : rightToggleEnabled) toggleTaskPanel(action)
  }

  function toggleTaskPanel(next: TaskPanel) {
    if (next === 'right' && !selectedTab && goalsTab && mode !== 'chooser') {
      selectPanelTab(goalsTab)
      return
    }
    if (next === 'right' && selectedTab &&
        (!activeTab || (activeTab.kind === 'terminal' && !showSideTerminal)) && mode !== 'chooser') {
      if (!activeTab && (selectedTab.kind === 'git' || selectedTab.kind === 'review' || selectedTab.kind === 'files'))
        panelShortcutFocus.current = { scope: panelScope, previous: document.activeElement as HTMLElement | null }
      selectPanelTab(selectedTab)
      return
    }
    const panel = taskPanelElement()
    const focused = panel?.contains(document.activeElement)
    if (next === 'git') {
      // Legacy standalone layouts take focus on the first shortcut.
      // The Git tab toggles immediately, even from the composer.
      if (mode === 'git' && !selectedTerminalId && panel && !focused) {
        panelShortcutFocus.current = { scope: panelScope, previous: document.activeElement as HTMLElement | null }
        panel.focus()
        return
      }
      setReviewRequest(null)
      setFileToOpen(null)
      setRemoteFileRequest(null)
    }
    if (taskPanel === next || (next === 'right' && (activeTab || rightPanelOpen(taskPanel)))) {
      if (focused) {
        const previous = panelShortcutFocus.current?.previous
        if (selectedTerminalId) focusStandaloneTerminal()
        else if (previous && document.body?.contains(previous)) previous.focus()
        else if (remoteSelected) remoteFocus.current?.()
        else if (selectedTask) setComposerFocus((current) => ({
          taskId: selectedTask.id,
          sequence: (current?.sequence ?? 0) + 1,
        }))
      }
      setTaskPanel(null)
    } else {
      if (!focused || !panelShortcutFocus.current)
        panelShortcutFocus.current = { scope: panelScope, previous: focused ? null : document.activeElement as HTMLElement | null }
      setTaskPanel(next === 'right' ? 'chooser' : next)
    }
  }

  const previewRemote = projectFile?.terminal?.remote
  const previewOwner = projectFile?.terminal
    ? { client: (previewRemote && terminalHosts.client(previewRemote)) || projectFile.terminal.client,
        scope: previewRemote ? standaloneScope(previewRemote) : daemonIdentity,
        treeScope: previewRemote ? previewRemote.transport : selectionScope,
        taskId: projectFile.projectId,
        privateTask: projectFile.terminal.privateTask ||
          (projectFile.terminal.pane === ambientPane?.id && privateTerminal) }
    : projectFile && finderProject && projectFile.projectId === finderProject.id && projectFile.cwd === finderProject.path
      ? { client: finderProject.client, scope: finderProject.scope,
          treeScope: finderProject.owner.kind === 'local' ? selectionScope : finderTreeScope,
          taskId: 'project:' + projectFile.projectId, privateTask: false }
      : null

  const [rushPage, setRushPage] = useState<RushTarget | null>(null)
  // Explicit dismissal cancels remote navigation. A successful selection also
  // unmounts Rush, so unmount alone must not cancel the requested action.
  const rushVisit = useMemo(() => new AbortController(), [rushPage])
  const rushAttention = useMemo(() => createRushAttention(setRushPage), [])
  useEffect(() => () => rushAttention.clear(), [rushAttention])
  const rushBlocked = !!(commandPaletteOpen || scriptPicker || projectPickerOpen ||
    promptTemplateBody !== null || finderProjectPickerOpen || imageViewerOpen || terminalToClose ||
    fileFinderOpen || remoteFinderOpen || daemonSettings || archive.working)
  const rushTargets = useMemo(() => {
    const targets: RushTarget[] = []
    if (connectedClient && (rushed.size || rushPage)) {
      for (const task of taskState?.sessions ?? []) {
        const enabled = rushed.has(task.id)
        if ((enabled || task.id === rushPage?.key) && sidebarTaskVisible(task))
          targets.push({ key: task.id, task, client: connectedClient, identity: connectedClient, enabled })
      }
    }
    if (remoteWorkspace && (remoteRushed.size || rushPage)) {
      for (const row of remoteRows) {
        const key = remoteRushKey(row.target)
        const enabled = remoteRushed.has(key)
        if (row.status || (!enabled && key !== rushPage?.key)) continue
        const client = remoteWorkspace.catalogs.clientFor(row.target.hostId)
        if (client) targets.push({ key, task: row.task as AgentSession, client, identity: row.target.identity, enabled })
      }
    }
    return targets
  }, [rushed, taskState, connectedClient, remoteWorkspace, remoteRows, remoteRushed, rushPage])
  const rushSelection = selectedTerminalId || projectFile || githubPageOpen ? null : remoteSelected ?? selectedTaskId
  useEffect(() => {
    rushAttention.observe(rushTargets, rushSelection, rushBlocked)
  }, [rushAttention, rushTargets, rushSelection, rushBlocked])
  const rushTarget = rushPage && rushTargets.find(target => target.key === rushPage.key &&
    target.client === rushPage.client && target.identity === rushPage.identity)
  const rushRemote = rushTarget && remoteDates.targets.get(rushTarget.key)
  const [rushQueue, setRushQueue] = useState<{ page: RushTarget; queue: typeof followUps$ } | null>(null)
  useEffect(() => {
    if (!rushPage || !rushRemote || !remoteWorkspace) return
    const { hostId, identity, sessionId } = rushRemote.target
    const queue = remoteWorkspace.catalogs.followUps.watch(hostId, identity, sessionId)
    if (queue) setRushQueue({ page: rushPage, queue })
    return () => setRushQueue(null)
  }, [rushPage, rushRemote?.target.identity, remoteWorkspace])
  const [rushAction, setRushAction] = useState<{
    pending: NonNullable<ReturnType<typeof prepareRushAction>>
    navigation: number
  } | null>(null)
  useEffect(() => {
    if (!rushAction) return
    setRushAction(null)
    if (rushAction.navigation !== navigationVersion.current || !taskPanelAvailable) return
    const action = rushAction.pending.take(rushSelection, panelClient, panelTask, panelCwd)
    if (!action || !panelTask || !panelClient || !panelCwd) return
    if (action.kind === 'paste')
      return openPastedTextPanel(panelClient, action.attachment, rushAction.pending.current, focusPanelTask)
    if (action.kind === 'review') return openTaskReview(action.request)
    if (action.kind === 'file') return openTranscriptFile(action)
    if (action.kind === 'work') return activateTab(backgroundTab(panelScope, action.runtimeId, action.item))
    if (remoteSelected) {
      if (panelIdentity && remoteRow?.target.identity === panelIdentity && !panelTask.boss_managed)
        remoteDock(panelIdentity, panelTask.id, panelCwd).runCommand(action.command)
    } else if (selectedTask && daemonConfig.kind === 'unconfigured') {
      void runTranscriptBlock(selectedTask, panelClient, action.command, action.code, action.message)
    }
  }, [rushAction, rushSelection, panelClient, panelTask, panelCwd, taskPanelAvailable])
  function renderRushPage() {
    if (!rushPage || !rushTarget || rushSelection === rushTarget.key) return null
    const { task, client } = rushTarget
    const host = rushRemote?.target
    const catalogs = remoteWorkspace?.catalogs
    const queue = host ? rushQueue?.page === rushPage && rushQueue.queue : followUps$
    if (!queue) return null
    const project = host ? catalogs?.hosts[host.hostId]?.catalog?.projects.find(row => row.id === host.projectId)
      : projectsById.get(task.project_id)
    const sessions = (() => {
      if (!host) return taskState?.sessions
      const catalog = remoteWorkspace?.remotes.state.hosts[host.hostId]?.catalog
      return catalog && 'type' in catalog ? catalog.sessions : null
    })()
    const current = () => host
      ? !!catalogs && workspaceCatalogs.current === catalogs &&
        catalogs.identityFor(host.hostId) === host.identity && catalogs.clientFor(host.hostId) === client
      : connectedClientRef.current === client
    const rushCatalog = () => {
      if (!current()) return null
      if (!host) return localCatalog.current.taskState
      const live = remoteWorkspace?.remotes.state.hosts[host.hostId]
      return live?.phase === 'connected' && live.catalog && 'type' in live.catalog ? live.catalog : null
    }
    const checkout = rushCheckout(task, host ?? { daemon: daemonIdentity }, rushCatalog)
    const visitTask = () => host
      ? openRemoteTask(host, undefined, rushVisit.signal)
      : openTaskVisit(task.id, undefined, rushVisit.signal, 'inspect')
    function reviewLanding() {
      if (!current()) return
      const scope = host ? `remote:${remoteFinderEditorOwner(host.identity)}:${remoteRushKey(host)}` : `task:${task.id}`
      const opened = visitTask()
      void opened.then(success => {
        if (!success || !current()) return
        if (desktopPreferences.gitPanel)
          setPanelTabs(state => openPanelTab(state, gitPanelTab(scope)))
        setPanelModes(modes => ({ ...modes, [scope]: desktopPreferences.gitPanel ? undefined : 'landing' }))
      })
    }
    const roster = host ? chatHosts.find(row => row.hostId === host.hostId &&
      row.identity === host.identity && row.client === client)?.chats.state : localRoster
    return <RushModal key={rushPage.key} target={rushTarget} remote={!!host}
      boss={roster?.members[task.id]?.role === 'boss'}
      employee={!!roster?.recipients[task.id]}
      taskCurrent={() => {
        if (rushVisit.signal.aborted) return false
        const row = rushCatalog()?.sessions.find(item => item.id === task.id)
        return !!row && row.archived_at == null && row.project_id === task.project_id &&
          !!row.incognito === !!task.incognito
      }}
      forkOwner={host ? {
        kind: 'remote', workspace: remoteWorkspace!, hostId: host.hostId,
        open: child => openRemoteTask({ hostId: host.hostId, identity: host.identity,
          projectId: child.project_id, sessionId: child.id }, undefined, rushVisit.signal),
      } : {
        kind: 'local',
        scope: daemonScope ? JSON.stringify([terminalCloseScope, daemonScope]) : null,
        busy: forkingTaskIds.has(task.id),
        checking: checkingForkIds.has(task.id),
        notice: forkNotices[task.id],
        check: visit => void checkTaskFork(task, visit),
        fork: (turn, visit) => void forkTaskResponse(task, turn.turnCount, turn.turnId, turn.historyGeneration, visit),
        clear: () => setForkNotices(previous => {
          const next = { ...previous }
          delete next[task.id]
          return next
        }),
      }}
      reviewLanding={reviewLanding}
      resolveLanding={autoResolveWorktree ? conflict => void recoverSyncConflict(conflict, 'new', reviewLanding) : undefined}
      followUp={(offer, commands) => acceptLandingFollowUp(client, offer, { task, commands, host })}
      recovery={host ? { workspace: remoteWorkspace!, identity: host.identity, hostId: host.hostId } : { flow: rewindFlow }}
      checkout={checkout}
      checkpoints={host ? catalogs!.followUps.checkpointsFor(host.hostId, host.identity) : checkpoints}
      localFiles={!host && daemonConfig.kind === 'unconfigured'}
      visitLink={async link => {
        if (!current() || !link.taskId || rushVisit.signal.aborted) return false
        if (!host) return !!(await openDesktopTaskLink(link, rushVisit.signal))
        const linked = rushCatalog()?.sessions.find(item => item.id === link.taskId)
        if (!linked) return false
        return openRemoteTask(remoteTaskVisit(host.hostId, host.identity, linked), link.messageId, rushVisit.signal)
      }}
      canRun={host ? !task.boss_managed : daemonConfig.kind === 'unconfigured'}
      transcriptAction={action => {
        const pending = prepareRushAction(rushTarget, checkout, action)
        if (!pending) return
        const opened = visitTask()
        const navigation = navigationVersion.current
        void opened.then(success => {
          if (success && !rushVisit.signal.aborted && current() && navigation === navigationVersion.current)
            setRushAction({ pending, navigation })
        })
      }}
      covered={host ? catalogs!.selection.live : live$}
      width={workspaceWidth ? Math.max(1, workspaceWidth - (sidebarVisible ? sidebarWidth : 0) + 2) : 0}
      owner={host ? JSON.stringify(['remote', host.hostId]) : desktopPreferencesOwner}
      draftOwner={host ? remoteDraftOwner(host.identity) : desktopPreferencesOwner}
      directory={{
        name: projectName(task.project_id, host?.hostId) ?? project?.name ?? 'No project',
        sessions: sessions ?? [task],
        canStart: !!sessions && !!project,
      }}
      visitDraft={async (id, signal) => {
        if (!sessions || !current() || signal.aborted) return false
        if (id === null) {
          if (!project) return false
          if (host) return startRemoteProjectDraft(host.hostId, host.identity, host.projectId)
          startDraft(task.project_id, true)
          return true
        }
        const destination = sessions.find(item => item.id === id)
        if (!destination || destination.incognito || destination.project_id !== task.project_id) return false
        if (host) return openRemoteTask(remoteTaskVisit(host.hostId, host.identity, destination), undefined, signal)
        return (await openTaskVisit(id, undefined, signal)) === true
      }}
      path={project?.path ?? ''} current={current} queue={queue}
      drafts={host ? remoteDraftStore(host.identity) : drafts$}
      answers={host ? catalogs!.selection.answersFor(host.identity) : inputDrafts.current}
      answerScope={host?.hostId ?? daemonIdentity}
      steers={desktopPreferences.enterSteers}
      refresh={() => {
        if (!current()) return
        if (host) void remoteWorkspace?.remotes.connect(host.hostId).catch(() => {})
        else refreshWorkspace.current?.()
      }}
      rename={async title => {
        if (!current()) throw new Error('The daemon connection changed.')
        if (host) await catalogs!.renameRemoteTask(host, title)
        else await renameTask(task, title)
      }}
      toggle={() => {
        if (host) remoteRushFor(task, host, null)?.toggle()
        else toggleRush(task)
      }}
      dismiss={() => {
        rushVisit.abort()
        rushAttention.dismiss(rushPage)
      }} />
  }

  useDesktopMenus(desktopPreferences.locale, desktopWindow.state.focused)
  const menuAvailable = !scriptPicker && !projectPickerOpen && !finderProjectPickerOpen &&
    promptTemplateBody === null && !imageViewerOpen && !terminalToClose &&
    !fileFinderOpen && !remoteFinderOpen
  const fileAvailable = menuAvailable && !commandPaletteOpen && phase === 'connected' && !!connectedClient
  const viewAvailable = menuAvailable && !commandPaletteOpen && !daemonSettings
  const taskAvailable = viewAvailable && !selectedTerminalId && !githubPageOpen &&
    !!(remoteSelected || selectedTask)
  useDesktopMenuCommand('fpsCounter', menuAvailable && !commandPaletteOpen, () => workspaceShortcut('fps'))
  useDesktopMenuCommand('openSettings', viewAvailable && !!remoteWorkspace, () => workspaceShortcut('settings'))
  useDesktopMenuCommand('newTask', fileAvailable, () => newTaskCommand())
  useDesktopMenuCommand('newTaskIn', fileAvailable, () => openTaskProjectPicker())
  useDesktopMenuCommand('newProject', fileAvailable, () => openProjectPicker())
  useDesktopMenuCommand('runProjectScript', fileAvailable, () =>
    workspaceShortcut('run-script', (remoteSelected && !selectedTerminalId
      ? remoteTerminalFocused.current : focusedTerminalId) || undefined))
  useDesktopMenuCommand('palette', menuAvailable, () => {
    setPaletteTerminalId(focusedTerminalId)
    setCommandPaletteOpen(open => !open)
  }, !!commandPaletteOpen)
  useDesktopMenuCommand('sidebar', menuAvailable && !commandPaletteOpen, () => workspaceShortcut('sidebar'))
  useDesktopMenuCommand('rightPanel', viewAvailable && rightToggleEnabled,
    () => workspaceShortcut('right'))
  useDesktopMenuCommand('gitPanel', viewAvailable && gitToggleEnabled,
    () => workspaceShortcut('git'))
  useDesktopMenuCommand('focusComposer', menuAvailable && !commandPaletteOpen &&
    !selectedTerminalId && !githubPageOpen && !!(remoteSelected || selectedTask), focusComposerCommand)
  useDesktopMenuCommand('focusTerminal', taskAvailable && (remoteSelected
    ? !!remoteRow && !remoteRow.task.boss_managed
    : !!standaloneDock || (!!gitCwd && !draftTask && !selectedTask?.boss_managed)), () => {
    if (remoteSelected) remoteTerminal.current?.('toggle')
    else toggleTaskTerminal()
  })

  useCommand('closeSurface', closeSurface)
  function closeSurface() {
    const remote = !!remoteSelected && !selectedTerminalId
    const pane = remote ? remoteTerminalFocused.current :
      focusedTerminalId && frames.has(focusedTerminalId) ? focusedTerminalId : null
    const floating = remote ? remoteDockSurface === 'floating'
      : !selectedTerminalId && !!surface && terminalIsVisible(surface) && !showSideTerminal
    const target = workspaceCloseTarget({
      blocked: !!(commandPaletteOpen || scriptPicker || projectPickerOpen ||
        promptTemplateBody !== null || finderProjectPickerOpen || imageViewerOpen || terminalToClose ||
        fileFinderOpen || remoteFinderOpen || githubPageOpen || (daemonSettings && !projectFile) ||
        document.querySelector('[role="dialog"], [role="alertdialog"], [role="menu"]')),
      projectFile: !!projectFile,
      floating, paneFocused: !!pane, mode,
      mainTerminal: !!selectedTerminalId,
      tab: !!selectedTab,
    })
    switch (target) {
      case 'blocked': return
      case 'project': return setProjectFile(null)
      case 'dismiss':
        if (remote) remoteTerminal.current?.('hide')
        else if (surface) hideDockedTerminal(surface)
        return
      case 'pane':
        if (pane && remote) remoteTerminal.current?.({ type: 'close', id: pane })
        else if (pane) requestCloseTerminal(pane)
        return
      case 'main':
        if (selectedTerminalId) requestCloseGroup(selectedTerminalId)
        return
      case 'hide':
        setMode(null)
        if (selectedTerminalId) return focusStandaloneTerminal()
        break
      case 'tab':
        if (!selectedTab || selectedTab.kind === 'plan') return
        if (pinnedBossTab(selectedTab)) { setMode(null); break }
        closeTab(selectedTab)
        if (pageTabs.length > 1 || selectedTab.kind === 'terminal' || selectedTab.kind === 'paste') return
        break
      case 'window': return desktopWindow.close()
    }
    focusPanelTask()
  }

  const browserProjects = useMemo(() => githubProjects(
    allOrdinaryProjects, remoteFinderProjects, remoteWorkspace?.catalogs, projectName,
  ), [allOrdinaryProjects, remoteFinderProjects, remoteWorkspace, projectName])
  const [lastIssue, setLastIssue] = useState<CreatedIssue>()
  const hasServer = !!server
  const availableShortcuts = useMemo(() => ({
    automations: desktopPreferences.automationsEnabled,
    inbox: desktopPreferences.githubInbox,
    projects: desktopPreferences.projectsPage && browserProjects.length > 0,
    issue: !!lastIssue,
    restored: !!restored,
    server: hasServer,
  }), [desktopPreferences.automationsEnabled, desktopPreferences.githubInbox, desktopPreferences.projectsPage, browserProjects.length, lastIssue, restored, hasServer])
  const [shortcutProfile, setShortcutProfile] = useState<{
    terminal: ReturnType<typeof desktopTerminalShortcuts>
    git: ReturnType<typeof desktopGitBindings>
  }>()
  useEffect(() => {
    setShortcutProfile({ terminal: desktopTerminalShortcuts(), git: desktopGitBindings() })
  }, [])
  const terminalBindings = useMemo(() => shortcutProfile &&
    availableBindings(shortcutProfile.terminal, availableShortcuts), [shortcutProfile, availableShortcuts])
  const shortcutWorktree = findTask?.workspace?.kind === 'worktree' ? findTask.workspace : null
  const shortcutDaemon = remoteSelected && remoteRow
    ? JSON.stringify(['remote', remoteRow.target.hostId, remoteRow.target.projectId])
    : daemonIdentity
  const shortcutCheckout = shortcutWorktree && JSON.stringify([shortcutDaemon, shortcutWorktree.path])
  const canBindLand = !!(shortcutCheckout && findClient && shortcutProfile?.git.some(({ action }) => action === 'land-changes'))
  const terminalKeys = useMemo(() => {
    if (!shortcutProfile) return null
    const { git } = shortcutProfile
    return terminalShortcutMatcher([], canBindLand ? git : git.filter(({ action }) => action !== 'land-changes'))
  }, [shortcutProfile, canBindLand])
  useLayoutEffect(() => {
    if (terminalBindings) terminalKeys?.updateBindings(terminalBindings)
  }, [terminalKeys, terminalBindings])
  // Never finish a Close or Git chord on a different surface or checkout.
  useLayoutEffect(() => terminalKeys?.reset(), [
    terminalKeys, pageScope, selectedTab?.id, taskPanel, surfaceId, focusedTerminalId, projectFile,
    commandPaletteOpen, githubPage, connectedClient, findClient, shortcutCheckout,
    shortcutWorktree?.baseBranch, shortcutWorktree?.adoptedBy,
  ])
  useEffect(() => {
    if (!terminalKeys) return
    const stop = canBindLand && findClient && shortcutCheckout
      ? watchGitShortcutScope(findClient, shortcutCheckout, terminalKeys.reset)
      : undefined
    window.addEventListener('blur', terminalKeys.reset)
    return () => {
      window.removeEventListener('blur', terminalKeys.reset)
      stop?.()
    }
  }, [terminalKeys, canBindLand, findClient, shortcutCheckout])

  useEffect(() => {
    const onKeyDown = (raw: Event) => {
      const event = raw as unknown as KeyboardEvent
      if (event.defaultPrevented || event.isComposing) {
        terminalKeys?.reset()
        return
      }
      const fontsOnly = scriptPicker || projectPickerOpen || promptTemplateBody !== null ||
        imageViewerOpen || terminalToClose
      if (!fontsOnly && !commandPaletteOpen && !finderProjectPickerOpen && event.ctrlKey && !event.metaKey && !event.altKey && !event.shiftKey &&
          event.key.toLowerCase() === 'g') {
        if (focusedTerminalId || selectedTerminalId || remoteTerminalFocused.current ||
            daemonSettings || fileFinderOpen || remoteFinderOpen ||
            document.querySelector('[role="dialog"], [role="menu"]')) return
        const goToLine = paletteLineJump()
        if (goToLine) {
          event.preventDefault()
          if (!event.repeat) goToLine()
        }
        return
      }
      const terminalScope = selectedTerminalId ||
        (remoteSelected ? remoteTerminalFocused.current : focusedTerminalId)
      const overlay = fontsOnly ? 'fonts' : fileFinderOpen || remoteFinderOpen || finderProjectPickerOpen
        ? 'finder' : commandPaletteOpen ? 'palette' : undefined
      const action = terminalKeys?.match(event, !!terminalScope, overlay)
      if (isFontAction(action)) {
        event.preventDefault()
        event.stopPropagation()
        applyFontAction(action)
        return
      }
      if (action && document.querySelector('[role="alertdialog"]')) {
        terminalKeys?.reset()
        return
      }
      if (action === 'finder') {
        if (canToggleFileFinder()) {
          event.preventDefault()
          toggleFileFinder()
        }
        return
      }
      if (action === 'palette') {
        event.preventDefault()
        setPaletteTerminalId(focusedTerminalId)
        setCommandPaletteOpen((open) => !open)
        return
      }
      if (overlay) {
        if (action === 'prefix') event.preventDefault()
        return
      }
      if (action === 'openServer' || action === 'openServerTab') {
        event.preventDefault()
        return openServer(action === 'openServerTab')
      }
      if (action === 'close') {
        event.preventDefault()
        return closeSurface()
      }
      if (isWorkspaceShortcut(action)) {
        event.preventDefault()
        return workspaceShortcut(action, (remoteSelected && !selectedTerminalId
          ? remoteTerminalFocused.current : focusedTerminalId) || undefined)
      }
      if (action) {
        if (daemonSettings || fileFinderOpen || remoteFinderOpen ||
            document.querySelector('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]')) {
          terminalKeys?.reset()
          return
        }
        if (action === 'land-changes') {
          if (terminalScope || transcriptFindOpen || !shortcutWorktree || !findTask || !findClient) return
          event.preventDefault()
          landFromComposer(findTask as AgentSession, findClient)
          return
        }
        if (action === 'push-base') {
          const task = remoteSelected ? remoteRow?.task : viewedTask
          if (!task || terminalScope || transcriptFindOpen) return
          const git = paletteGitCommands(true)
          if (!git) return
          const ready = () => {
            if (task.workspace?.kind === 'worktree') return true
            const prompt = (remoteSelected ? remotePrompt : localPrompt).current
            return prompt?.taskId === task.id && prompt.client === git.client && prompt.empty()
          }
          if (!ready()) return
          event.preventDefault()
          void git.pushBase(ready, (failure) => setPushRecovery({ failure, scope: git.syncScope }))
          return
        }
        if (remoteSelected && !selectedTerminalId) {
          event.preventDefault()
          if (action !== 'prefix') remoteTerminal.current?.(action === 'focus' ? 'toggle' : action)
          return
        }
        if (action === 'split' || action === 'split-down' || action === 'maximize') {
          const target = [focusedTerminalId, zoomed, paneFocus, surface?.id]
            .map((id) => id && terminals.find((item) => item.id === id && frames.has(id)))
            .find(Boolean)
          if (!target) return
          event.preventDefault()
          if (action === 'maximize') toggleTerminalMaximize(target)
          else splitTerminal(target, action === 'split-down')
          return
        }
        if (action === 'new' && !connectedClient?.connected) return
        event.preventDefault()
        if (action === 'prefix') return
        if (action === 'cycle') return openTerminals()
        if (action === 'focus') return toggleTaskTerminal()
        const zoom = terminals.find((item) => item.id === zoomed)
        const focused = terminals.find((item) => item.id === focusedTerminalId && frames.has(item.id))
        if (zoom) splitTerminal(zoom, false)
        else if (standaloneDock && focused) splitTerminal(focused, false)
        else if (!selectedTerminalId && !standaloneDock && surface?.owner && frames.has(surface.id))
          createTaskTerminalTab(focused ?? surface)
        else if (!selectedTerminalId && selectedTask?.planning) openTerminalProjectPicker()
        else createAnotherTerminal(true)
        return
      }
      if (event.metaKey && !event.ctrlKey && event.altKey && !event.shiftKey &&
          event.code === 'KeyT' && !focusedTerminalId && !selectedTerminalId &&
          !remoteSelected && daemonConfig.kind === 'unconfigured' && selectedTask) {
        event.preventDefault()
        if (!event.repeat) openSavePromptTemplate()
      }
    }
    document.addEventListener('keydown', onKeyDown)
    return () => document.removeEventListener('keydown', onKeyDown)
  })

  function changeNotificationPreference(edit: NotificationEdit) {
    try {
      saveNotificationEdit(desktopPreferencesOwner, edit, localStorage)
    } catch {
      return false
    }
    setDesktopPreferences((current) => ({ ...current, [edit.field]: edit.value }))
    return true
  }

  function changeDisplayPreference(field: keyof DisplayPreferences, value: string) {
    const patch = saveDisplayPreference(
      desktopPreferencesOwner, field, value, NSLocale.preferredLanguages[0] ?? '', localStorage,
    )
    setDesktopPreferences(previous => ({ ...previous, ...patch }))
  }

  function changeWorkspacePreference(edit: WorkspaceEdit) {
    try {
      saveWorkspaceEdit(desktopPreferencesOwner, edit, localStorage)
    } catch {
      return false
    }
    setDesktopPreferences((current) => ({
      ...current, workspace: { ...current.workspace, ...edit },
    }))
    return true
  }

  function changeGitPreference(field: GitPreference, enabled: boolean) {
    try {
      saveGitOverride(desktopPreferencesOwner, field, enabled, localStorage)
    } catch {
      return false
    }
    if (field === 'githubReferences') setGithubReferences(enabled)
    if (!enabled && ((field === 'githubInbox' && githubPage === 'inbox') ||
        (field === 'projectsPage' && githubPage === 'projects'))) {
      githubReturnFocus.current = null
      setGithubPage(null)
    }
    setDesktopPreferences((current) => ({ ...current, [field]: enabled }))
    return true
  }

  const githubReturnFocus = useRef<(() => void) | null>(null)
  function closeGithubPage() {
    setGithubPage(null)
    const previous = githubReturnFocus.current
    githubReturnFocus.current = null
    if (previous) queueMicrotask(previous)
  }
  function openDrafts(terminalId?: string) {
    if (githubPage === 'drafts') return
    navigationVersion.current++
    if (!githubPage) githubReturnFocus.current = captureShortcutFocus(terminalId)
    setDaemonSettings(null)
    setSelectedTerminalId(null)
    setGithubPage('drafts')
  }
  const draftsNavigation = useRef(openDrafts)
  draftsNavigation.current = openDrafts
  const viewDrafts = useCallback(() => draftsNavigation.current(), [])
  function draftSources() {
    const sources = new Map<string, DraftSource>()
    function add(catalog: {
      projects: readonly Pick<Project, 'id' | 'name'>[]
      sessions: readonly (Parameters<typeof remoteTaskVisit>[2] & DraftSource['directory']['sessions'][number])[]
    }, host?: RemoteChatHost) {
      const owner = host ? remoteDraftOwner(host.identity) : desktopPreferencesOwner
      const store = host ? remoteDraftStore(host.identity) : drafts$
      for (const project of catalog.projects) {
        const storageKey = savedDraftKey(owner, project.id, '')
        sources.set(storageKey, {
          storageKey, store, project: project.id,
          directory: {
            name: projectName(project.id, host?.hostId) ?? project.name,
            sessions: catalog.sessions,
            canStart: true,
            open: async id => {
              if (host) {
                if (!remoteWorkspace || !ownsChatHost(remoteWorkspace.remotes, host)) return false
                if (!id) {
                  if (!startRemoteProjectDraft(host.hostId, host.identity, project.id)) return false
                  setGithubPage(null)
                  return true
                }
                const task = catalog.sessions.find(row => row.id === id && row.project_id === project.id)
                return !!task && openRemoteTask(remoteTaskVisit(host.hostId, host.identity, task))
              }
              if (!connectedClient || connectedClientRef.current !== connectedClient) return false
              if (id) return (await openTaskVisit(id)) === true
              startDraft(project.id, true)
              return true
            },
          },
        })
      }
    }
    if (connectedClient && taskState) add(taskState)
    if (remoteWorkspace) for (const host of chatHosts) {
      if (!ownsChatHost(remoteWorkspace.remotes, host)) continue
      const catalog = remoteWorkspace.catalogs.hosts[host.hostId]?.catalog
      if (catalog && 'type' in catalog) add(catalog, host)
    }
    return sources
  }
  function openAutomations(terminalId?: string) {
    if (!desktopPreferences.automationsEnabled || githubPage === 'automations') return
    navigationVersion.current++
    if (!githubPage) githubReturnFocus.current = captureShortcutFocus(terminalId)
    setDaemonSettings(null)
    setSelectedTerminalId(null)
    setGithubPage('automations')
  }
  function openInbox(terminalId?: string) {
    if (!desktopPreferences.githubInbox || githubPage === 'inbox') return
    navigationVersion.current++
    if (!githubPage) githubReturnFocus.current = captureShortcutFocus(terminalId)
    setDaemonSettings(null)
    setSelectedTerminalId(null)
    setGithubPage('inbox')
  }
  function toggleInbox(terminalId?: string) {
    if (githubPage === 'inbox') closeGithubPage()
    else openInbox(terminalId)
  }

  const automationsView = useMemo(createAutomationsView, [selectionScope])
  const projectsViews = useMemo(createProjectsViews, [selectionScope])
  const browserProject = useMemo(() => githubPage === 'projects'
    ? browserProjects.find(project => project.key === browserProjectId)
    : undefined, [githubPage, browserProjects, browserProjectId])
  const browserDestination = browserProject?.remote
    ? remoteGithubDestination(browserProject, remoteWorkspace?.catalogs) : localGithub
  const browserOwner = browserProject?.remote
    ? remoteFinderScope(browserProject.remote.identity, browserProject.remote.hostId) : daemonScope
  async function startReleaseTask(prompt: string, current: () => boolean) {
    const { client, remote } = browserDestination
    if (!browserProject || !client || !current()) throw new Error('The project or daemon connection changed.')
    const preferences = readComposerPreferences(browserComposerPreferenceStorage(), desktopPreferencesOwner)
    const task = await startReleaseSession(
      browserDestination, browserProject, prompt, current, preferences,
      accessPreferences(selectionScope).initial(browserProject.id),
    )
    if (remote) {
      if (!current()) return
      await remoteWorkspace?.remotes.connect(remote.hostId)
      if (current()) await openRemoteTask(remoteTaskVisit(remote.hostId, remote.identity, task))
    } else {
      if (current()) {
        setTaskState(state => state && !state.sessions.some(row => row.id === task.id)
          ? { ...state, sessions: [...state.sessions, task] } : state)
        navigationVersion.current++
        setSelectedTaskId(task.id)
      }
      refreshWorkspace.current?.()
    }
  }
  const [requestedRun, setRequestedRun] = useState<{ run: number; client: WakuClient }>()
  function runLink(destination: GithubDestination) {
    if (!desktopPreferences.projectsPage || !desktopPreferences.githubActivity) return
    return (item: InboxDetail, run: number) => {
      const project = workflowProject(browserProjects, destination, item)
      if (!project || !destination.client) {
        pushNotice('The project or daemon connection changed.')
        return
      }
      navigationVersion.current++
      if (!githubPage) githubReturnFocus.current = captureShortcutFocus()
      setSelectedTerminalId(null)
      setBrowserProjectId(project.key)
      setRequestedRun({ run, client: destination.client })
      setGithubPage('projects')
    }
  }
  const [requestedIssue, setRequestedIssue] = useState<CreatedIssue>()
  function issueTarget(project: (typeof browserProjects)[number], cwd = project.path): IssueTarget {
    const destination = project.remote ? remoteGithubDestination(project, remoteWorkspace?.catalogs) : localGithub
    return {
      cwd, project, client: destination.client,
      current: () => destination.current({ projectId: project.id, cwd: project.path }),
    }
  }
  function inferIssueTarget(): IssueTarget | undefined {
    if (terminalRoot) {
      const catalog = terminalHost && remoteWorkspace?.remotes.state.hosts[terminalHost.hostId]?.catalog
      const tasks = terminalHost ? catalog && 'type' in catalog ? catalog.sessions : [] : taskState?.sessions
      const owner = terminalRoot.owner && tasks?.find(task => task.id === terminalRoot.owner)
      const candidates = browserProjects.filter(item => item.remote?.hostId === terminalHost?.hostId)
      const owned = owner && candidates.find(item => item.id === owner.project_id)
      const workspace = owner && owned && remoteFileScope(owner as AgentSession, [owned])
      const project = workspace ? owned || undefined : candidates
        .filter(item => terminalRoot.path === item.path || terminalRoot.path.startsWith(item.path + '/'))
        .sort((a, b) => b.path.length - a.path.length)[0]
      return {
        cwd: workspace ? workspace.cwd : terminalRoot.path, project, client: terminalFinderClient ?? null,
        resolveRoot: !workspace || !terminalHost,
        current: () => !!currentTerminalFinder(),
      }
    }
    if (browserProject) return issueTarget(browserProject)
    if (remoteSelected) {
      const project = browserProjects.find(item => item.remote?.hostId === remoteFinderHostId &&
        item.remote?.identity === (remoteRow?.target.identity ?? activeRemoteDraft?.identity) &&
        item.id === (remoteRow?.target.projectId ?? activeRemoteDraft?.projectId))
      return project && issueTarget(project, remoteTaskFileScope?.cwd ?? project.path)
    }
    const project = browserProjects.find(item => !item.remote && item.id === (selectedTask?.project_id ?? focusedProject?.id))
    return project && { ...issueTarget(project, gitCwd ?? project.path), resolveRoot: true }
  }
  function issueCreated(issue: CreatedIssue) {
    setLastIssue(issue)
    const locale = desktopPreferences.locale
    const message = issue.number ? desktopText(locale, 'issue.created_numbered', { number: issue.number })
      : desktopText(locale, 'issue.created')
    setTaskToast(({ version }) => ({ message, issue, version: version + 1, archive: false }))
  }
  function viewCreatedIssue(issue: CreatedIssue, terminalId?: string) {
    setTaskToast(toast => toast.issue === issue ? { ...toast, message: '' } : toast)
    const project = issue.target.project
    if (!project || !issue.number || !desktopPreferences.projectsPage || !desktopPreferences.githubBrowser ||
        !issue.target.current() || !restoreProjectsTarget(projectsLocation(project), true, browserProjects)) {
      NSWorkspace.shared.open(issue.url)
      return
    }
    if (!githubPage) githubReturnFocus.current = captureShortcutFocus(terminalId)
    setSelectedTerminalId(null)
    setRequestedRun(undefined)
    setRequestedIssue(issue)
    chooseBrowserProject(project.key)
    setGithubPage('projects')
  }
  function chooseBrowserProject(key: string) {
    navigationVersion.current++
    setBrowserProjectId(key)
  }
  const pageSwitcher = usePageProjectSwitcher(
    desktopPreferences.projectsPage && !daemonSettings ? browserProject : undefined,
    browserProjects, chooseBrowserProject,
  )
  function toggleProjects() {
    if (githubPage === 'projects') return closeGithubPage()
    openProjects()
  }
  function openProjects(terminalId?: string) {
    if (githubPage === 'projects') return
    if (!desktopPreferences.projectsPage || !browserProjects.length) return
    navigationVersion.current++
    setRequestedRun(undefined)
    const recent = projectVisitOrder(undefined, switchTasks, recentTaskIds())
    const selected = remoteRow?.target
      ? JSON.stringify([remoteRow.target.hostId, remoteRow.target.projectId])
      : focusedProjectId ?? viewedTask?.project_id
    setBrowserProjectId(projectsTarget(browserProjects, browserProjectId, recent.keys(), selected))
    githubReturnFocus.current = captureShortcutFocus(terminalId)
    setSelectedTerminalId(null)
    setGithubPage('projects')
  }
  useEffect(() => {
    if (githubPage === 'projects' && (!desktopPreferences.projectsPage || !browserProject)) setGithubPage(null)
  }, [githubPage, desktopPreferences.projectsPage, browserProject])
  const [, refreshHistory] = useState(0)
  const remoteHistorySelection = remoteWorkspace?.catalogs.selection.state
  const navigationHistoryHost = remoteHistorySelection?.sessionId ? remoteHistorySelection.hostId : null
  const navigationHistoryIdentity = navigationHistoryHost ? remoteWorkspace?.remotes.identityFor(navigationHistoryHost) : null
  const historyRemoteId = navigationHistoryHost ? remoteHistorySelection?.sessionId : null
  const historyChatHost = chatHosts.find(host => host.hostId === navigationHistoryHost &&
    host.identity === navigationHistoryIdentity)
  const historyRemoteTask = historyRemoteId && historyChatHost
    ? historyChatHost.chats.bossTarget(historyRemoteId) : historyRemoteId
  const historyLocalTask = selectedTask && (sidebarTaskVisible(selectedTask) || managedIds.has(selectedTask.id))
    ? chats.bossTarget(selectedTask.id) : null
  // Forward can re-enter Settings only from the surface Back exposed.
  useEffect(() => {
    setSettingsReturn(null)
  }, [selectionScope, selectedTerminalId, historyLocalTask, historyRemoteTask, navigationHistoryHost,
    navigationHistoryIdentity, githubPageOpen, projectFile])
  useEffect(() => {
    if (daemonSettings) setSettingsReturn(null)
  }, [daemonSettings])
  useEffect(() => {
    setSettingsReturn(previous => {
      if (!previous) return null
      let next = previous
      if (!desktopPreferences.friendsEnabled) next = removeSettingsPage(next, 'friends')
      if (!experiments.integrations) next = removeSettingsPage(next, 'integrations')
      if (!experiments.computerUse) next = removeSettingsPage(next, 'computer')
      return next.current === previous.current ? next : null
    })
  }, [desktopPreferences.friendsEnabled, experiments.computerUse, experiments.integrations])
  const bookmarks = useMemo(createProjectBookmarks, [selectionScope])
  const [bookmarkRevision, updateBookmarks] = useState(0)
  const initializedHistoryScope = useRef<string | null>(null)
  useEffect(() => {
    if (!desktopSelectionReady || !selectionScope) return
    let entry: DesktopLocation | null = null
    if (navigationVersion.current || githubPage || selectedTerminalId || !desktopPreferences.projectsPage)
      remotePage.current = null
    if (remotePage.current) entry = remotePage.current
    else if (githubPage === 'drafts') entry = { kind: 'drafts' }
    else if (githubPage === 'automations' && desktopPreferences.automationsEnabled) entry = { kind: 'automations' }
    else if (githubPage === 'inbox' && desktopPreferences.githubInbox) entry = { kind: 'inbox' }
    else if (browserProject && desktopPreferences.projectsPage) entry = projectsLocation(browserProject)
    else if (selectedTerminalId) entry = { kind: 'terminal', id: selectedTerminalId }
    else if (navigationHistoryHost && historyRemoteTask && navigationHistoryIdentity) {
      entry = {
        kind: 'remote', id: historyRemoteTask, hostId: navigationHistoryHost, identity: navigationHistoryIdentity,
        inspection: inspection && historyRemoteTask === historyRemoteId
          ? { projectId: inspection.projectId, ...inspection.receipt } : undefined,
      }
    } else if (inspectedTask && localInspection) {
      entry = { kind: 'task', id: inspectedTask.id, inspection: localInspection }
    } else if (historyLocalTask) {
      entry = { kind: 'task', id: historyLocalTask }
    }
    try {
      if (initializedHistoryScope.current !== selectionScope) {
        initializedHistoryScope.current = selectionScope
        const saved = initialHistory.current
        initialHistory.current = null
        taskHistory.restore(saved?.scope === selectionScope ? saved.history : readDesktopTaskHistory(
          localStorage, selectionScope,
          daemonConfig.kind === 'unconfigured' ? readMacDesktopState : undefined,
          browserProjects,
        ), entry)
      } else if (entry) taskHistory.visit(entry)
      taskHistory.bindRemoteTasks(switchRemotes.history)
      if (taskState) {
        const eligible = new Set(taskState.sessions.filter(desktopTaskCanRestore).map((task) => task.id))
        writeDesktopTaskHistory(localStorage, selectionScope, taskHistory.snapshot((id) => eligible.has(id), entry, bookmarks.lookup))
      }
    } catch {
      if (entry) taskHistory.visit(entry)
      setWorkspaceError('Could not load or save task navigation history.')
    }
    refreshHistory((revision) => revision + 1)
  }, [taskHistory, switchRemotes.history, desktopSelectionReady, selectionScope, bookmarks, bookmarkRevision, browserProject?.key, browserProject?.path,
    browserProject?.remote?.identity, desktopPreferences.projectsPage, githubPage, desktopPreferences.githubInbox, desktopPreferences.automationsEnabled,
    selectedTerminalId, historyLocalTask, localInspection,
    navigationHistoryHost, navigationHistoryIdentity, historyRemoteTask, historyRemoteId, inspection?.receipt, taskState])

  useEffect(() => {
    if (!desktopSelectionReady || !remoteWorkspace || !desktopPreferences.projectsPage) return
    const { remotes } = remoteWorkspace
    const wanted = taskHistory.pendingProjects(bookmarks.lookup)
    if (browserProject?.remote) wanted.add(browserProject.key)
    const candidates = browserProjects.filter(project => project.remote && wanted.has(project.key))
    if (!candidates.length) return
    let active = true
    void Promise.all(candidates.map(async project => {
      const checkout = projectsLocation(project)
      if (bookmarks.lookup(checkout)) return false
      await bookmarks.prepare(project, remotes)
      return !!bookmarks.lookup(checkout)
    })).then(changed => {
      if (!active) return
      const resolve = (saved: ProjectBookmark) => bookmarks.match(saved, candidates, remotes)
      const pending = remotePage.current
      const resume = pending && !navigationVersion.current && !githubPage && !selectedTerminalId &&
        !daemonSettings ? resolve(pending) : undefined
      if (resume !== undefined) remotePage.current = null
      if (resume) {
        setBrowserProjectId(resume.key)
        setGithubPage('projects')
      }
      const rebound = taskHistory.bindProjects(resolve, resume)
      if (changed.some(Boolean) || rebound) updateBookmarks(value => value + 1)
    }).catch(() => {
      if (active) setWorkspaceError('Could not restore remote project navigation.')
    })
    return () => { active = false }
  }, [desktopSelectionReady, remoteWorkspace, desktopPreferences.projectsPage, bookmarks, browserProjects,
    browserProject, taskHistory, githubPage, selectedTerminalId, daemonSettings])

  function historyTarget(entry: DesktopLocation) {
    if (entry.kind === 'drafts') return true
    if (entry.kind === 'automations') return desktopPreferences.automationsEnabled
    if (entry.kind === 'inbox') return desktopPreferences.githubInbox
    if (entry.kind === 'projects')
      return restoreProjectsTarget(entry, desktopPreferences.projectsPage, browserProjects)
    if (entry.kind === 'remote') return remoteWorkspace?.catalogs.remoteHistoryTarget(entry)
    if (entry.kind === 'terminal')
      return terminals.find((item) => item.id === entry.id && (!item.owner || item.detached))
    return taskState?.sessions.find(task => task.id === entry.id && (entry.inspection
      ? matchesInspection(task, entry.inspection)
      : task.archived_at == null && (sidebarTaskVisible(task) || managedIds.has(task.id))))
  }

  const settingsMove = useRef<((direction: -1 | 1) => void) | null>(null)
  usePointerNavigation(desktopPreferences.threeFingerSwipeNavigation, direction => {
    if (rushPage) return
    if (daemonSettings) return settingsMove.current?.(direction)
    if (desktopSelectionReady && connectedClient && taskState) moveHistory(direction)
  }, pushNotice)

  function moveHistory(direction: -1 | 1) {
    if (direction === 1 && settingsReturn && workspaceCatalogs.current) {
      setDaemonSettings({ page: settingsReturn.current.page, history: settingsReturn })
      return
    }
    const entry = taskHistory.begin(direction, (target) => !!historyTarget(target))
    if (!entry) return
    if (entry.kind === 'drafts') return openDrafts()
    if (entry.kind === 'automations') return openAutomations()
    if (entry.kind === 'inbox') return openInbox()
    if (entry.kind === 'projects') {
      navigationVersion.current++
      if (!githubPage) githubReturnFocus.current = captureShortcutFocus()
      setSelectedTerminalId(null)
      setRequestedRun(undefined)
      setBrowserProjectId(entry.id)
      setGithubPage('projects')
      return
    }
    if (entry.kind === 'remote') {
      const target = remoteWorkspace?.catalogs.remoteHistoryTarget(entry)
      if (target) {
        setFocusedProjectId(null)
        void openRemoteTask(target).then((opened) => {
          if (!opened) taskHistory.cancel(entry)
          refreshHistory((revision) => revision + 1)
        })
        refreshHistory((revision) => revision + 1)
        return
      }
    } else if (entry.kind === 'task') {
      navigationVersion.current++
      setSelectedTaskId(entry.id, entry.inspection)
      return
    } else {
      const terminal = terminals.find((item) => item.id === entry.id)
      if (terminal) {
        navigationVersion.current++
        selectTerminal(terminal)
        return
      }
    }
    taskHistory.cancel(entry)
  }

  const bossPanel = activeTab && (activeTab.kind === 'employee' || pinnedBossTab(activeTab) || activeTab.kind === 'submittedDiff')
  const rightVisible = bossPanel || browserVisible || planVisible || backgroundVisible || pullRequestVisible ||
    pasteVisible || showSideTerminal || rightPanelOpen(taskPanel)
  const checkoutHeader = gitTab || activeTab?.kind === 'files' || activeTab?.kind === 'review'
    ? <SurfaceStrip />
    : taskPanel === 'git' && gitToggleEnabled && (!selectedTerminalId || terminalPanel)
      ? <GitPanelHeader terminal={!!selectedTerminalId} toggle={toggleTaskPanel} />
      : null
  const overlayPanelWidth = rightVisible || gitTab
    ? terminalWidth : taskPanel ? Math.min(sideWidthLimit, desktopGitWidth ?? 320) : 0
  const member = panelTask && !selectedTerminalId && !projectFile && !githubPageOpen
    ? remoteSelected ? selectedChatHost?.chats.state.members[panelTask.id] : localRoster.members[panelTask.id]
    : undefined
  const currentSubmissionCatalogs = useCallback(() => workspaceCatalogs.current, [])
  const currentSubmissionClient = useCallback(() => connectedClientRef.current, [])
  const bossChat = !!bossPanels && !!panelTask && !githubPageOpen && !projectFile
  useEffect(() => {
    if (bossChat) setPanelTabs(state => ensureBossTabs(state, panelScope,
      desktopText(desktopPreferences.locale, 'right_panel.goals'),
      desktopText(desktopPreferences.locale, 'right_panel.resources'),
      desktopText(desktopPreferences.locale, 'boss.commits')))
  }, [panelScope, bossChat, desktopPreferences.locale])
  const noticeSession = panelTask?.id
  const noticeGeneration = panelTask?.history_generation ?? 0
  const rotationLog = useMemo(
    () => noticeSession ? bossNotices(noticeSession, noticeGeneration) : undefined,
    [noticeSession, noticeGeneration, panelClient, panelIdentity, selectionScope, panelTask?.incognito],
  )
  useEffect(() => {
    if (!rotationLog || panelTask?.incognito || !selectionScope || !panelStorageScope) return
    try {
      rotationLog.attach(JSON.stringify([selectionScope, panelStorageScope]), localStorage)
    } catch {
      // Some hosts deny access to localStorage itself. Keep notices in memory.
    }
  }, [rotationLog, selectionScope, panelStorageScope, panelTask?.incognito])
  const managedVisit = () => remoteSelected
    ? !!selectedChatHost && !!remoteWorkspace && !!remoteFinderVisit?.() &&
      workspaceCatalogs.current === remoteWorkspace.catalogs &&
      ownsChatHost(remoteWorkspace.remotes, selectedChatHost)
    : connectedClientRef.current === panelClient && selectedTaskRef.current?.id === panelTask?.id
  const refreshManaged = selectedChatHost?.chats.refresh ?? chats.refresh
  const employeeChats = remoteSelected ? selectedChatHost?.chats : chats
  const employeeRoster = remoteSelected ? selectedChatHost?.chats.state : localRoster
  const supervisor = employeeRoster?.rows.find(row => row.role === 'boss')
  function routeForEmployee(panelTask: Pick<AgentSession, 'id' | 'workspace'> | null | undefined,
    current: () => boolean, inPanel = false): EmployeeRoute | undefined {
    const recipient = panelTask && !selectedTerminalId && !projectFile && !githubPageOpen
      ? employeeRoster?.recipients[panelTask.id] : undefined
    const direct = !!recipient && employeeRoster?.direct === recipient.sessionId
    const control = direct && panelTask ? employeeControl(recipient, panelTask) : undefined
    const successor = control?.successorId
    return recipient && employeeChats &&
      supervisor?.identity && supervisor.sessionId ? {
        boss: supervisor.identity,
        employee: recipient.identity,
        supportsSteer: live.taskId === panelTask?.id && live.supportsSteer,
        direct,
        reason: control?.reason,
        openSuccessor: successor && successor !== recipient.sessionId ? () => {
          const roster = employeeChats.state
          const stillAssigned = () => {
            const source = roster.recipients[recipient.sessionId]
            return roster.direct === recipient.sessionId && source?.identity.id === recipient.identity.id &&
              panelTask && employeeControl(source, panelTask).successorId === successor
          }
          if (!current() || !stillAssigned()) return
          const unavailable = () => {
            employeeChats.refresh()
            setWorkspaceError(desktopText(desktopPreferences.locale, 'errors.task_link_unknown'))
          }
          const next = roster.recipients[successor]
          if (!next) return unavailable()
          const select = async () => {
            if (!selectedChatHost) return openTaskVisit(successor, undefined, undefined, 'inspect')
            const target = remoteWorkspace && remoteManagedInspection(remoteWorkspace.remotes, selectedChatHost, successor)
            if (!target) return unavailable()
            return openRemoteTask(target)
          }
          void select().then(opened => {
            if (opened && stillAssigned() && roster.recipients[successor]?.identity.id === next.identity.id)
              roster.direct = successor
          })
        } : undefined,
        choose: value => {
          if (current()) employeeChats.state.direct = value ? recipient.sessionId : null
        },
        current: () => current() && (employeeChats.state.direct === recipient.sessionId) === direct &&
          employeeChats.state.recipients[recipient.sessionId]?.identity.id === recipient.identity.id,
        queue: async id => selectedChatHost
          ? await remoteWorkspace?.catalogs.followUps.watchReady(selectedChatHost.hostId, selectedChatHost.identity, id) ?? null
          : followUps$,
        showBoss: () => { if (current() && !inPanel) void visitManagedChat('boss', selectedChatHost || undefined) },
        refresh: refreshManaged,
      } : undefined
  }
  const employeeRoute = routeForEmployee(panelTask, managedVisit)
  const bossEmployee = bossChat && activeTab?.kind === 'employee' ? activeTab : undefined
  const bossLifecycle = member?.rotation && panelClient && rotationLog && (
    <BossLifecycle
      key={JSON.stringify([pageScope, member.rotation.generation, member.rotation.rotationId, member.rotation.phase, member.rotation.since])}
      member={member}
      client={panelClient}
      current={managedVisit}
      refresh={refreshManaged}
      onFailure={rotationLog.append}
    />
  )
  const goalCatalog = selectedChatHost && remoteWorkspace?.catalogs.hosts[selectedChatHost.hostId]?.catalog
  const liveGoalCatalog = goalCatalog && 'type' in goalCatalog ? goalCatalog : undefined
  const goalProjects = useMemo(() => {
    if (!bossChat) return []
    const source = remoteSelected ? liveGoalCatalog?.projects ?? [] : projects
    return source
      .map(({ id, name, path }) => ({ id, name, path, label: projectName(id, selectedChatHost?.hostId) ?? name }))
      .sort((a, b) => a.label.localeCompare(b.label))
  }, [bossChat, remoteSelected, liveGoalCatalog, projects, projectName, selectedChatHost?.hostId])
  const chatTarget = remoteRow?.target
  const chatCatalog = panelCatalog && 'type' in panelCatalog ? panelCatalog : undefined
  const chatParentCurrent = () => remoteSelected
    ? !!chatTarget && !!remoteWorkspace && !!remoteFinderVisit?.() &&
      workspaceCatalogs.current === remoteWorkspace.catalogs &&
      remoteWorkspace.remotes.identityFor(chatTarget.hostId) === chatTarget.identity &&
      remoteWorkspace.remotes.clientFor(chatTarget.hostId) === panelClient
    : !!panelTask && connectedClientRef.current === panelClient && selectedTaskRef.current?.id === panelTask.id
  const chatSessions = remoteSelected ? chatCatalog?.sessions : taskState?.sessions
  const panelSessions = (chatSessions ?? []) as AgentSession[]
  const chatProjects = remoteSelected ? chatCatalog?.projects : taskState?.projects
  const chatDaemon = chatTarget ? remoteFinderEditorOwner(chatTarget.identity) : daemonIdentity
  const sideLabel = desktopText(desktopPreferences.locale, 'right_panel.side_chat')
  const sideTab = activeTab?.kind === 'sideChat' && activeTab.daemon === chatDaemon &&
    activeTab.parent.id === panelTask?.id && !githubPageOpen && !projectFile && !selectedTerminalId ? activeTab : undefined
  const chatTab = bossEmployee ?? sideTab
  const sideDrafts = () => chatTarget ? remoteDraftStore(chatTarget.identity) : drafts$
  function refreshSideChats() {
    if (chatTarget) void remoteWorkspace?.remotes.connect(chatTarget.hostId).catch(() => {})
    else refreshWorkspace.current?.()
  }
  const doubleCheckParent = panelTask as AgentSession | undefined
  function runDoubleCheck(inPanel = false) {
    const locale = desktopPreferences.locale
    if (inPanel) return pushNotice(desktopText(locale, 'side_chat.no_nesting'))
    if (!doubleCheckParent || !canDoubleCheck(doubleCheckParent))
      return pushNotice(desktopText(locale, 'side_chat.no_task'))
    void openSideChat(doubleCheckParent, doubleCheckPrompt, chatParentCurrent, desktopText(locale, 'shortcuts.double_check'))
      .catch(cause => {
        if (chatParentCurrent()) pushNotice(cause instanceof Error ? cause.message : String(cause))
      })
  }
  async function openSideChat(parent: AgentSession, prompt: string | null, current: () => boolean, title?: string) {
    const valid = () => current() && chatParentCurrent() && parent.id === panelTask?.id
    if (!panelClient?.connected || !valid()) throw new Error('The parent task changed.')
    const child = await createSideChat(panelClient, parent, valid)
    if (!valid()) throw new Error('The parent task changed.')
    if (title) child.title = title
    const tab = sideChatTab(panelScope, chatDaemon, parent, child, title ?? sideLabel, !prompt)
    tab.initial = child
    if (prompt) {
      const drafts = sideDrafts()
      drafts.edit(child, prompt)
      const slot = drafts.drafts[child.id]
      if (slot) tab.opening = { version: slot.version }
      void drafts.save(child).catch(() => {})
    }
    setPanelTabs(state => openEmployeeTab(state, tab))
    setPanelModes(state => ({ ...state, [tab.scope]: undefined }))
  }
  const closingSideChats = useRef(new Set<string>())
  async function removeSideTab(tab: SideChatTab) {
    if (closingSideChats.current.has(tab.id)) return
    const valid = () => chatParentCurrent() && tab.daemon === chatDaemon && tab.parent.id === panelTask?.id
    if (!panelClient?.connected || !valid()) return setWorkspaceError('The side chat is disconnected.')
    closingSideChats.current.add(tab.id)
    const drafts = sideDrafts()
    try {
      if (drafts.sending[tab.taskId]) throw new Error('Wait for the side chat to finish sending.')
      await closeSideChat(panelClient, tab, valid)
      const version = drafts.drafts[tab.taskId]?.version
      if (version !== undefined) drafts.clearSubmitted({id:tab.taskId,incognito:tab.parent.incognito},version)
      setPanelTabs(state => closePanelTab(state, tab))
      refreshSideChats()
    } catch (cause) {
      if (valid()) setWorkspaceError(cause instanceof Error ? cause.message : 'Could not close the side chat.')
    } finally {
      closingSideChats.current.delete(tab.id)
    }
  }
  function chatFileOwner(task?: AgentSession) {
    if (task && (!remoteSelected || chatTarget))
      return employeeFileOwner(task, moveProjectFor(task, chatTarget ?? undefined)?.path, chatDaemon)
  }
  useEffect(() => {
    if (!chatSessions || !chatProjects || (remoteSelected && !chatTarget)) return
    setPanelTabs(state => retainEmployeeDocuments(
      syncSideChats(retainEmployeeTabs(state, panelScope, chatSessions), panelScope,
        chatDaemon, panelSessions, sideLabel), panelScope,
      id => chatFileOwner(panelSessions.find(session => session.id === id)),
    ))
  }, [sideLabel, panelScope, chatSessions, chatProjects, chatDaemon, remoteSelected, chatTarget?.identity])
  const chatFile = !githubPageOpen && !projectFile && !selectedTerminalId && activeTab?.kind === 'employeeFile' ? activeTab : undefined
  const panelHasControls = !!(checkoutHeader || chatTab || chatFile || (activeTab && rightVisible) ||
    (taskPanel === 'chooser' && taskPanelAvailable))
  const chatSessionId = chatTab?.taskId ?? chatFile?.editor.taskId
  const chatSession = chatSessionId ? panelSessions.find(session => session.id === chatSessionId) ?? sideTab?.initial : undefined
  const chatTask = sideTab && (!chatSession || !ownsSideChat(sideTab.parent,chatSession)) ? undefined : chatSession
  const checkout = chatFileOwner(chatTask)
  const chatVisit = chatTab && chatTask
    ? JSON.stringify([chatTab.visit, !!chatTask.incognito, chatTask.archived_at ?? null, checkout?.key])
    : undefined
  // Returning to the same tab starts a new visit. A pending file lookup or
  // draft action from the previous visit must not become current again.
  const chatPage = useMemo(() => ({ request: 0 }), [chatVisit, chatFile, checkout?.key, panelClient])
  const activeChatPage = useRef(chatPage)
  activeChatPage.current = chatPage
  const currentChatPage = () => activeChatPage.current === chatPage && chatParentCurrent()
  const currentPanelChat = () => !!chatVisit && currentChatPage() && (!sideTab || !closingSideChats.current.has(sideTab.id))
  useEffect(() => {
    if (!panelClient || selectedTerminalId || githubPageOpen || projectFile) return
    return watchPromptWarnings(panelClient, (id, warning) => {
      if (id === panelTask?.id ? !chatParentCurrent() : id !== chatTask?.id || !currentPanelChat()) return
      pushNotice(desktopText(desktopPreferences.locale, warning.key,
        'error' in warning ? { error: warning.error } : {}))
    })
  }, [panelClient, panelTask?.id, chatTask?.id, chatPage, selectedTerminalId, githubPageOpen, projectFile, desktopPreferences.locale])
  function visiblePanelPrompt() {
    const prompt = panelPrompt.current
    if (prompt && chatTab && chatTask && prompt.taskId === chatTask.id &&
        prompt.client === panelClient && currentPanelChat()) return prompt
  }
  function followPanelChatLink(target: string, resolved?: boolean) {
    if (!panelClient || !currentPanelChat()) return
    const request = ++chatPage.request
    const link = transcriptTaskLink(target)
    if (link?.taskId) return void visitPanelTask(link.taskId, link.messageId)
    const local = !remoteSelected && daemonConfig.kind === 'unconfigured'
    const file = employeeFileLink(checkout, target, local, resolved)
    if (file.kind === 'external') return void One.Linking.open(target).catch(console.error)
    if (file.kind === 'reveal') return revealWorkspacePath(file.path)
    if (file.kind === 'blocked' || !checkout) return setWorkspaceError('This file is unavailable in the chat workspace.')
    const current = () => currentPanelChat() && chatPage.request === request
    void employeeDocument(panelClient, checkout, file, current).then(document => {
      if (!document || !current()) return
      setPanelTabs(state => openEmployeeDocument(state, panelScope, checkout.key, document.editor, document.target))
      setMode(undefined)
    }).catch(() => {
      if (current()) setWorkspaceError('Could not open the linked file.')
    })
  }
  async function visitPanelTask(id: string | null, messageId?: string) {
    if (!id || !currentPanelChat()) return false
    if (!remoteSelected) return (await openTaskVisit(id, messageId, undefined, 'inspect')) === true
    const target = panelSessions.find(item => item.id === id)
    if (!target || !chatTarget) return false
    return openRemoteTask(remoteTaskVisit(chatTarget.hostId, chatTarget.identity, target, 'inspect'), messageId)
  }
  function openManagedTask(taskId: string) {
    if (!managedVisit()) return
    if (!remoteSelected) {
      void openLocalTranscriptTaskLink({ taskId })
      return
    }
    if (!selectedChatHost || !remoteWorkspace) return
    const { hostId, identity } = selectedChatHost
    const catalog = remoteWorkspace.remotes.state.hosts[hostId]?.catalog
    const target = catalog?.sessions.find(session => session.id === taskId)
    if (!target) {
      setWorkspaceError(desktopText(desktopPreferences.locale, 'errors.task_link_unknown'))
      return
    }
    void openRemoteTask(remoteTaskVisit(hostId, identity, target))
  }
  const managedHeader = member && panelClient && (
    <ManagedHeader
      key={JSON.stringify([pageScope, member.identity.id, member.identity.name])}
      client={panelClient}
      member={member}
      current={managedVisit}
      refresh={refreshManaged}
      notify={pushNotice}
      openPlan={openManagedTask}
      report={setWorkspaceError}
    />
  )
  const introduction = !selectedTerminalId && !githubPageOpen && !projectFile && !showWatch &&
    chatRows.some(row => row.role === 'boss') && panelTask?.boss_managed &&
    chatIntroFor(remoteSelected ? selectedChatHost?.rows ?? [] : chatRows, panelTask.id, chatIntros)
  useEffect(() => {
    if (!taskAvailable || introduction || showWatch || rushPage || projectFile ||
        transcriptFindOpen || userInput || permission || daemonRequest || archive.working) return
    const visit = navigationVersion.current
    const typeToFocus = (raw: Event) => {
      const event = raw as unknown as KeyboardEvent
      const text = composerTypingText(event, document.activeElement)
      const enter = outsideComposerEnter(event, document.activeElement)
      if ((!text && !enter) || visit !== navigationVersion.current ||
          (remoteSelected ? remoteTerminalFocused.current : focusedTerminalId) ||
          taskPanelElement()?.contains(document.activeElement) ||
          document.querySelector('dialog[open], [role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]')) return
      const main = activePrompt()
      const panel = visiblePanelPrompt()
      if (enter) {
        if (composerKeys.enter(main, panel)?.submitOutside(enter === 'steer')) event.preventDefault()
      } else if (text && composerKeys.typing(main, panel)?.insert(text)) event.preventDefault()
    }
    document.addEventListener('keydown', typeToFocus)
    return () => document.removeEventListener('keydown', typeToFocus)
  })
  const chatIntro = introduction && (
    <ChatIntro
      key={pageScope}
      row={introduction}
      sidebar={sidebarVisible ? sidebarWidth : 0}
      panel={overlayPanelWidth}
      dismiss={() => {
        setChatIntros(previous => previous && { ...previous, [introduction.role]: true })
        saveChatIntro(desktopPreferencesOwner, introduction.role, localStorage)
        focusPanelTask()
      }}
    />
  )
  const [speechEvents] = useState(bossSpeechEvents)
  const speechChat = bossChat && !daemonSettings && !introduction && !showWatch && !rushPage
    ? panelClient ?? undefined : undefined
  const speechHosts = remoteWorkspace ? chatHosts.filter(host => ownsChatHost(remoteWorkspace.remotes, host)) : []
  const speechClients = new Map<WakuClient, (() => Promise<string | null>) | null>()
  if (connectedClient) speechClients.set(connectedClient, daemonConfig.kind === 'external'
    ? () => daemonTreeScope(daemonConfig) : null)
  if (remoteWorkspace) for (const host of speechHosts)
    speechClients.set(host.client, () => remoteWorkspace.remotes.terminalScopeFor(host.hostId, host.identity))
  const { player: bossVoice, transport: bossTransport, offer: voiceOffer, dismiss: dismissVoice } = useBossSpeech(
    desktopPreferences, desktopPreferencesOwner,
    speechClients,
    speechChat, client => {
      if (client === connectedClient) void visitManagedChat('boss')
      else {
        const host = speechHosts.find(item => item.client === client)
        if (host && remoteWorkspace && ownsChatHost(remoteWorkspace.remotes, host))
          void visitManagedChat('boss', host)
      }
    },
  )
  const noticeTurn = panelTask?.turns.at(-1)
  const speechTurn = noticeTurn?.status === 'running' ? noticeTurn.id : null
  useLayoutEffect(() => {
    // GPUI records the utterance at receipt, even when voice playback is off.
    const record = (source: WakuClient, request: import('@waku/client').BossSpeechRequest) => {
      rotationLog?.spoken(request.requestId, request.parts, speechTurn)
      bossVoice.receive(source, request, source === speechChat)
    }
    const local = connectedClient && speechEvents.subscribe(
      connectedClient, () => connectedClientRef.current === connectedClient, record,
    )
    const remotes = remoteWorkspace ? chatHosts.map(host => speechEvents.subscribe(
      host.client, () => ownsChatHost(remoteWorkspace.remotes, host), record,
    )) : []
    return () => {
      local?.()
      for (const unsubscribe of remotes) unsubscribe()
    }
  }, [speechEvents, connectedClient, remoteWorkspace, chatHosts, rotationLog, speechTurn, bossVoice, speechChat])
  const briefingSettings = desktopPreferences.voiceBriefing
  const briefingLocale = desktopPreferences.locale
  const briefingController = useMemo(() => connectedClient && manualBriefing({
    client: connectedClient,
    play: playSpeechClip,
    playback: bossVoice.briefing,
    deferBriefing: bossVoice.deferBriefing,
    phonon,
    error: key => pushNotice(desktopText(briefingLocale, key)),
  }), [connectedClient, desktopPreferencesOwner, briefingLocale, bossVoice])
  const briefingTask = panelTaskId && panelClient && !daemonSettings && !introduction && !githubPageOpen && !projectFile && !showWatch && !rushPage
    ? panelTaskId : undefined
  const briefingScope = briefingTask
    ? JSON.stringify([panelStorageScope, briefingTask, panelTask?.history_generation ?? 0])
    : ''
  const briefings = useMemo(() => briefingController && briefingSettings.voice_briefing_enabled
    ? { controller: briefingController, taskId: briefingTask, client: panelClient ?? null, scope: briefingScope }
    : null, [briefingController, briefingSettings.voice_briefing_enabled, briefingTask, panelClient, briefingScope])
  useAutomaticBriefings(
    connectedClient, briefingController, briefingSettings, taskState?.sessions, remoteWorkspace,
    panelClient ?? null, briefingTask, panelTask?.history_generation ?? 0, briefingScope,
  )
  useLayoutEffect(() => () => briefingController?.reset(), [briefingController])
  // Hidden task panes stay mounted behind other pages and standalone terminals.
  // Only the visible main composer may own the local microphone.
  const activeDictation = canDictate && connectedClient && taskAvailable && !showWatch &&
    !rushPage && !projectFile && !introduction ? dictation : undefined
  const showTranscript =
    transcriptTask &&
    transcript.taskId === selectedTaskId &&
    transcript.targetMessage === (activeLanding?.messageId ?? null) &&
    !openingParked &&
    transcript.data &&
    connectedClient &&
    phase === 'connected' &&
    !error
  return (
    <DesktopLanguage.Provider value={desktopPreferences.locale}>
    <DraftsNavigation.Provider value={viewDrafts}>
    <PromptPosition.Provider value={desktopPreferences}>
    <Briefings.Provider value={briefings}>
    <ResponseSpeed.Provider value={desktopPreferences.showResponseTokenSpeed}>
    <DesktopFavorites.Provider value={favorites}>
    <ModelShortcutOwner.Provider value={chatTab && !rushPage ? (id, client) => {
      const prompt = modelPrompt()
      return prompt?.taskId === id && prompt.client === client
    } : null}>
    <ModelCommandHost.Provider value={modelCommand}>
    <BranchCommandHost.Provider value={branchCommand}>
    <WorkspaceCommandHost.Provider value={workspaceCommand}>
    <AvailableShortcuts.Provider value={availableShortcuts}>
    <GithubInboxProvider
      tasks={inboxTasks}
      client={connectedClient}
      enabled={desktopPreferences.githubInbox}
      deliverAlert={githubInboxDelivery}
    >
    <GitSuggestionAction.Provider value={acceptSuggestedGit}>
    <LandingFollowUpAction.Provider value={acceptLandingFollowUp}>
    <LandedActions.Provider value={{ autoFetch: desktopPreferences.autoFetchRemotes, notify: pushNotice, archive: landedArchiveAction() }}>
    <ShowPushFailure.Provider value={showPushFailure}>
    <LandingTasks.Provider value={(client) => {
      if (client === connectedClient) return taskState ?? undefined
      const catalogs = remoteWorkspace?.catalogs
      const host = catalogs && Object.keys(catalogs.hosts).find(id => catalogs.clientFor(id) === client)
      return host ? catalogs.hosts[host]?.catalog ?? undefined : undefined
    }}>
    <CommitReminder.Provider value={commitReminder}>
    <AutoResolveLanding.Provider value={autoResolveWorktree}>
    <AutoResolveSync.Provider value={autoResolveSync}>
    <PrepareSyncDraft.Provider value={prepareSyncDraft}>
    <FileWireframes.Provider value={fileWireframes}>
      <FriendMessageProvider client={desktopPreferences.friendsEnabled ? connectedClient : null} report={pushNotice}>
    <GitPanelEnabled.Provider value={desktopPreferences.gitPanel}>
    <GitPanelToggleEnabled.Provider value={gitToggleEnabled}>
    <main className={slidingPanel ? 'workspace ' + styles.panelSlide : 'workspace'} ref={workspaceElement}
      onKeyDown={event => {
        if (!panelExpanded) return
        const target = event.target as HTMLElement
        // The terminal body has no panel marker. Its Escape belongs to the PTY.
        const inside = !!target.closest('[data-maximized-panel]') &&
          !target.closest('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]')
        const action = panelExit.current?.match(event, event.nativeEvent.isComposing, inside)
        if (!action) return
        event.preventDefault()
        event.stopPropagation()
        if (action === 'restore') togglePanelSize()
      }}
    >
      <DesktopSidePanelLayout.Provider value={{
        browserVisible, expandedWidth,
        width: desktopFilesWidth,
        gitTopHeight,
        setGitTopHeight: (height) => {
          setGitTopHeight(height)
          if (!selectionScope) return
          try {
            writeGitTop(localStorage, selectionScope, height)
          } catch {
            setWorkspaceError('Could not save the Git panel height.')
          }
        },
        gitWidth: gitTab ? desktopFilesWidth : desktopGitWidth,
        setGitWidth: gitTab ? editorLayout.resize : setDesktopGitWidth,
        maximum: sideWidthLimit,
        remoteTerminalSide: !!remoteSelected && sideTerminalScopes.has(pageScope),
        hideSideTerminal: () => setMode(null),
        activeRemoteTerminal: remoteTabId,
        syncRemoteTabs,
        remoteCommandId: taskToastVisible && taskToast.remotePage ? taskToast.runId : undefined,
        remoteCommandFinished: (id, command, code, preview) => {
          if (!remoteFinderCurrentVisit()) return
          setTaskToast(({ version }) => ({
            version: version + 1, archive: false, remotePage: pageScope,
            message: commandResult(desktopPreferences.locale, commandLabel(command), code),
            failedId: code !== 0 ? id : undefined,
            preview: code !== 0 ? preview : undefined,
          }))
        },
        showSideTerminal,
        terminalWidth,
        setRemoteDockSurface,
        openEditor: loadedPanelScope === selectionScope ? editorLayout.open : undefined,
        setWidth: editorLayout.resize,
      }}>
      {sidebarVisible && <SidebarShortcutTags
        enabled={desktopPreferences.sidebarShortcutTags && batch.ids.size === 0}
        targets={() => visibleSidebarIds(true)}
      ><SidebarOptionProvider>
        <aside className="sidebar" aria-label="Workspace" style={{ flexBasis: sidebarWidth }}>
        <TreeResize
          label="Resize sidebar"
          edge="right"
          minimum={SIDEBAR_MIN_WIDTH}
          maximum={sidebarMaximum}
          displayedWidth={sidebarWidth}
          setWidth={(width) => setSidebarLayout({ visible: true, width })}
        />
        <header className="sidebar-heading">
          <div className={styles.historyControls}>
            <span>Goddard</span>
            <HistoryButtons
              back={taskHistory.canMove(-1, (entry) => !!historyTarget(entry))}
              forward={!!settingsReturn || taskHistory.canMove(1, (entry) => !!historyTarget(entry))}
              move={moveHistory}
            />
          </div>
          <span className="connection-state">{connectionLabel}</span>
        </header>
        <div
          ref={sidebarContent}
          className="sidebar-content"
          data-testid="sidebar-content"
          onScroll={(event) => {
            if (sidebarReady) sidebarScroll.current?.record(event.currentTarget.scrollTop)
          }}
        >
          <button
            type="button"
            className={styles.sidebarSearch}
            onClick={() => {
              setPaletteTerminalId(focusedTerminalId)
              setCommandPaletteOpen(true)
            }}
            aria-label="Search tasks or run a command"
          >
            <svg width="16" height="16" viewBox="0 0 20 20" fill="currentColor" aria-hidden="true">
              <g transform="translate(2.5 2.5)">
                <path d="M5.93333333,-0.6 C9.5415966,-0.6 12.4666667,2.32507295 12.4666667,5.93333333 C12.4666667,7.40364824 11.9809763,8.760522 11.1612816,9.85226856 L15.0469419,13.7388445 C15.4081825,14.1000851 15.4081825,14.6857013 15.0469419,15.0469419 C14.6857013,15.4081825 14.1000851,15.4081825 13.7388445,15.0469419 L9.85226856,11.1612816 C8.760522,11.9809763 7.40364824,12.4666667 5.93333333,12.4666667 C2.32507295,12.4666667 -0.6,9.54122357 -0.6,5.93333333 C-0.6,2.32507568 2.32507568,-0.6 5.93333333,-0.6 Z M5.93333333,0.8 C3.09827432,0.8 0.8,3.09827432 0.8,5.93333333 C0.8,8.76839764 3.09827129,11.0666667 5.93333333,11.0666667 C8.76840068,11.0666667 11.0666667,8.76840068 11.0666667,5.93333333 C11.0666667,3.09827129 8.76840068,0.8 5.93333333,0.8 Z" />
              </g>
            </svg>
            Search
          </button>
          {desktopPreferences.projectsPage && browserProjects.length > 0 && <ProjectsSidebar open={githubPage === 'projects'} toggle={toggleProjects} />}
          {desktopPreferences.githubInbox && <GithubInboxSidebar open={githubPage === 'inbox'} toggle={() => toggleInbox()} />}
          {phase === 'connected' && (
            <section className="project-group">
              <div className={styles.terminalGroupHeader}>
                <button
                  type="button"
                  className={`project-name ${styles.dormantHeader}`}
                  aria-expanded={terminalsExpanded}
                  onClick={() => {
                    if (terminalsExpanded) {
                      terminalHomeGeneration.current++
                      setTerminalsExpanded(false)
                    } else openTerminals(false)
                  }}
                >
                  <svg
                    width="12"
                    height="12"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2"
                    aria-hidden="true"
                  >
                    <path d={terminalsExpanded ? 'm6 9 6 6 6-6' : 'm9 6 6 6-6 6'} />
                  </svg>
                  Terminals
                  {!terminalsExpanded && sidebarTerminals.some(({ anchor, members }) =>
                    !anchor.pinned && !!anchor.unreadCompletion &&
                    !members.some((item) => visibleIds.includes(item.id)) &&
                    !anchor.shell.running && anchor.shell.lastExit === 0,
                  ) && (
                    <span className={styles.terminalUnread} role="status" aria-label="Unread command completion" />
                  )}
                </button>
                <button
                  type="button"
                  className={styles.terminalCompose}
                  aria-label="New terminal"
                  onClick={() => createAnotherTerminal()}
                >
                  <svg
                    width="14"
                    height="14"
                    viewBox="0 0 20 20"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1.4"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    aria-hidden="true"
                  >
                    <g transform="translate(2.5 2.5)">
                      <path d="M11.1874 1.3376 12.0124.5126a1.75 1.75 0 0 1 2.475 2.475l-.825.825M11.1874 1.3376 6.2037 6.3213a3.5 3.5 0 0 0-.868 1.5331L4.894 9.6209a.4.4 0 0 0 .485.485l1.7666-.4416a3.5 3.5 0 0 0 1.5331-.868l4.9837-4.9837M10.9046 1.6204l2.475 2.475" />
                      <path d="M13.333 8.75c0 2.74 0 4.109-.756 5.031a2.5 2.5 0 0 1-.462.462C11.193 15 9.823 15 7.083 15h-.416C3.524 15 1.953 15 .976 14.024 0 13.047 0 11.476 0 8.333v-.416c0-2.74 0-4.109.757-5.032a2.5 2.5 0 0 1 .462-.462C2.14 1.667 3.51 1.667 6.25 1.667" />
                    </g>
                  </svg>
                </button>
              </div>
              {(terminalsExpanded || sidebarTerminals.some(({ anchor }) => anchor.pinned)) && (
                <div className="task-list">
                  {sidebarTerminals.filter(({ anchor }) => terminalsExpanded || anchor.pinned).map(({ anchor, members, running, lastExit, unread }) => (
                    <TerminalSidebarRow
                      key={anchor.id}
                      id={anchor.id}
                      drag={{ start: startTerminalDrag, move: moveTerminalDrag, end: endTerminalDrag, keyboard: keyboardTerminalJoin }}
                      client={paneClient(anchor)}
                      cwd={anchor.shell.workingDirectory}
                      projects={paneProjects(anchor)}
                      title={anchor.customTitle ?? anchor.title}
                      startedAt={anchor.commandStartedAt ?? anchor.openedAt}
                      now={sidebarNow}
                      selected={(!anchor.owner || !!anchor.detached || members.length > taskPaneLimit) && members.some(terminalIsVisible)}
                      pinned={!!anchor.pinned}
                      running={running}
                      lastExit={lastExit}
                      unread={unread && !members.some((item) => visibleIds.includes(item.id))}
                      grouped={members.length > 1}
                      select={() => {
                        navigationVersion.current++
                        selectTerminal(anchor)
                      }}
                      rename={(customTitle) => setTerminals((items) =>
                        items.map((item) => item.id === anchor.id ? { ...item, customTitle } : item),
                      )}
                      pin={() => setTerminals((items) =>
                        items.map((item) => item.id === anchor.id ? { ...item, pinned: !item.pinned } : item),
                      )}
                      close={() => requestCloseGroup(anchor.id)}
                    />
                  ))}
                </div>
              )}
            </section>
          )}
          {phase === 'connected' && taskState && !focusedProject && (
            <ManagedChatRows transport={bossTransport} rows={chatRows} sessions={taskState.sessions}
              client={connectedClient} personaIcons={localRoster.goals?.personaIcons} projectName={projectName}
              archiveRow={archiveRosterRow} archiveBusy={archive.working}
              members={localMembers.rows} remoteMembers={remoteMembers}
              grouped={desktopPreferences.sidebarEmployeeGroups} folds={rosterFolds}
              heading={(group, label) => renderGroupToggle(group, label, true, group)}
              visit={(id, host) => {
                if (!host) return void openTaskVisit(id, undefined, undefined, 'inspect')
                const target = remoteWorkspace && remoteManagedInspection(remoteWorkspace.remotes, host, id)
                if (target) selectRemoteTask(target)
              }}
              hosts={chatHosts} workspace={remoteWorkspace}
              remoteSelected={!selectedTerminalId && !githubPageOpen ? remoteSelected : null}
              selected={!remoteSelected && !selectedTerminalId && !githubPageOpen ? selectedTaskId : null}
              unread={task => hasUnseenReply(task, unseen.watermarks)} open={visitManagedChat} />
          )}
          {displayedRush.length > 0 && (
            <section className="project-group">
              {renderGroupToggle('rushed', desktopText(desktopPreferences.locale, 'sidebar.rushed'))}
              {!collapsedGroups.has('rushed') && (
                <div className="task-list">{displayedRush.map(renderDateRow)}</div>
              )}
            </section>
          )}
          {displayedPins.length > 0 && (
            <section className="project-group">
              {renderGroupToggle('pinned', 'Pinned')}
              {!collapsedGroups.has('pinned') && (
                <div className="task-list">
                  {displayedPins.map(renderDateRow)}
                  {renderOlderButton('pinned', displayedPinFold.hidden)}
                </div>
              )}
            </section>
          )}
          <div className={`section-label ${styles.projectHeading}`}>
            <ContextMenu.Root>
              <ContextMenu.Trigger>
                <span>Projects</span>
              </ContextMenu.Trigger>
              <ContextMenu.Popup className={styles.taskMenu}>
                {allOrdinaryProjects.map((project) => (
                  <ContextMenu.Item
                    key={project.id}
                    className={styles.taskMenuItem}
                    onClick={() => setFocusedProjectId(project.id)}
                  >
                    <svg
                      width="14"
                      height="14"
                      viewBox="0 0 24 24"
                      fill="none"
                      stroke="currentColor"
                      strokeWidth="2"
                      aria-hidden="true"
                    >
                      <circle cx="12" cy="12" r="10" />
                      <circle cx="12" cy="12" r="6" />
                      <circle cx="12" cy="12" r="2" />
                    </svg>
                    Focus {localProjectLabel(project)}
                  </ContextMenu.Item>
                ))}
              </ContextMenu.Popup>
            </ContextMenu.Root>
            {!optionsGroup && sidebarOptions}
            {phase === 'connected' && (
              <button
                className={styles.newTaskButton}
                type="button"
                aria-label="Add project"
                onClick={() => openProjectPicker()}
              >
                <svg width="12" height="12" viewBox="0 0 56 56" aria-hidden="true">
                  <path
                    fill="currentColor"
                    d="M27.988 47.734c1.149 0 2.11-.914 2.11-2.039V30.11h15.14c1.125 0 2.11-.96 2.11-2.109 0-1.148-.985-2.086-2.11-2.086h-15.14v-15.61c0-1.124-.961-2.038-2.11-2.038-1.148 0-2.086.914-2.086 2.039v15.61h-15.14c-1.125 0-2.11.937-2.11 2.085s.985 2.11 2.11 2.11h15.14v15.585c0 1.125.938 2.039 2.086 2.039"
                  />
                </svg>
              </button>
            )}
          </div>
          {focusedProject && (
            <button
              type="button"
              className={styles.focusedProject}
              onClick={() => setFocusedProjectId(null)}
              aria-label={`Unfocus ${localProjectLabel(focusedProject)}`}
            >
              <svg
                width="16"
                height="16"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                aria-hidden="true"
              >
                <circle cx="12" cy="12" r="10" />
                <circle cx="12" cy="12" r="6" />
                <circle cx="12" cy="12" r="2" />
              </svg>
              <span>{localProjectLabel(focusedProject)}</span>
              <svg
                width="16"
                height="16"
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
          )}
          {phase === 'connected' && selectedTask && !remoteSelected && (
            <CheckpointAlert
              checkpoints={checkpoints}
              taskId={selectedTask.id}
              queueError={followUps.errors[selectedTask.id]}
              label="Retry"
            />
          )}
          {phase === 'connected' && workspaceError && (
            <div className="error-message" role="status">
              <div>{workspaceError}</div>
              <button
                className="retry-button"
                type="button"
                onClick={() => refreshWorkspace.current?.()}
              >
                Retry
              </button>
            </div>
          )}
          {sidebarGrouping === 'date' && (
            <>
              {phase === 'connected' && (
                <button
                  className="task-row"
                  type="button"
                  disabled={projectlessPending}
                  onClick={() =>
                    focusedProject
                      ? startDraft(focusedProject.id, true)
                      : void startProjectless(true)
                  }
                >
                  New Task
                </button>
              )}
              {visibleDrafts.map((draft) => (
                <button
                  key={draft.id}
                  className="task-row"
                  type="button"
                  aria-current={selectedTaskId === draft.id ? 'true' : undefined}
                  onClick={() => {
                    navigationVersion.current++
                    setSelectedTaskId(draft.id)
                  }}
                >
                  New Task
                </button>
              ))}
              {displayedDates
                .filter((group) => group.tasks.length > 0)
                .map((group) => (
                  <SidebarOptionGroup id={`date:${sidebarDateLabels.indexOf(group.label)}`} key={group.label}>
                    {renderGroupToggle(
                      `date:${sidebarDateLabels.indexOf(group.label)}`,
                      group.label,
                    )}
                    {!collapsedGroups.has(`date:${sidebarDateLabels.indexOf(group.label)}`) && (
                      <div className="task-list">{group.tasks.map(renderDateRow)}</div>
                    )}
                  </SidebarOptionGroup>
                ))}
              {displayedDormant.length > 0 && (
                <section className="project-group">
                  {renderGroupToggle('dormant', 'Dormant')}
                  {!dormantCollapsed && (
                    <div className="task-list">
                      {displayedDormant.map(renderDateRow)}
                      {renderOlderButton('dormant', displayedDormantFold.hidden)}
                    </div>
                  )}
                </section>
              )}
            </>
          )}
          {sidebarGrouping === 'project' &&
            projectGroups.map((project) => {
              if (project === 'remote') return remoteWorkspace && (
                <RemoteProjectSidebar
                  rushFor={remoteRushFor}
                  key="remote"
                  onNewTask={({ hostId, identity, projectId }) => startRemoteProjectDraft(hostId, identity, projectId)}
                  now={sidebarNow}
                  days={desktopPreferences.dormantAfterDays}
                  catalogs={remoteWorkspace.catalogs}
                  groups={remoteProjects}
                  fold={renderProjectFold}
                  collapsed={collapsedGroups}
                  heading={(key, name) => renderGroupToggle(key, name, false)}
                  onReconnect={(id) => {
                    void remoteWorkspace.catalogs.reconnectHost(id).catch(() => setWorkspaceError('Could not reconnect.'))
                  }}
                  onArchive={archive.working ? undefined : archiveRemoteTask}
                  onSweep={archive.working ? undefined : sweepRemoteTask}
                  onMoveToWorktree={movingWorktree ? undefined : (task, owner) => void moveTasksToWorktrees([task], owner)}
                  onReclaim={openReclaimSpace}
                  showDraft={desktopPreferences.sidebarComposerDrafts}
                  draftColor={desktopPreferences.sidebarDraftPreviewColor}
                  showPullRequests={desktopPreferences.sidebarPullRequests}
                  onSelect={selectRemoteTask}
                />
              )
              if (project === 'chats') return (
                <SidebarOptionGroup key="chats" id="projectless" scope={connectedClient}>
                  <SidebarGroupHeading className={`project-name ${styles.projectHeading}`}>
                    {renderGroupToggle('projectless', 'Chats', false)}
                    <button
                      type="button"
                      className={styles.newTaskButton}
                      aria-label="New chat"
                      disabled={projectlessPending}
                      onClick={() => {
                        void startProjectless()
                      }}
                    >
                      <svg width="12" height="12" viewBox="0 0 56 56" aria-hidden="true">
                        <path
                          fill="currentColor"
                          d="M27.988 47.734c1.149 0 2.11-.914 2.11-2.039V30.11h15.14c1.125 0 2.11-.96 2.11-2.109 0-1.148-.985-2.086-2.11-2.086h-15.14v-15.61c0-1.124-.961-2.038-2.11-2.038-1.148 0-2.086.914-2.086 2.039v15.61h-15.14c-1.125 0-2.11.937-2.11 2.085s.985 2.11 2.11 2.11h15.14v15.585c0 1.125.938 2.039 2.086 2.039"
                        />
                      </svg>
                    </button>
                  </SidebarGroupHeading>
                  {!collapsedGroups.has('projectless') && (
                    <div className="task-list">
                      {projectlessDrafts.map((draft) => (
                        <button
                          key={draft.id}
                          className="task-row"
                          type="button"
                          aria-current={selectedTaskId === draft.id ? 'true' : undefined}
                          onClick={() => {
                            navigationVersion.current++
                            setSelectedTaskId(draft.id)
                          }}
                        >
                          New Task
                        </button>
                      ))}
                      {projectlessGroup.tasks.map(renderSidebarTask)}
                      {renderProjectFold('projectless', projectlessGroup.next)}
                    </div>
                  )}
                </SidebarOptionGroup>
              )
              const label = localProjectLabel(project)
              const group = projectRows(project.id, tasksByProject.get(project.id) ?? [])
              return (
                <SidebarOptionGroup id={`project:${project.id}`} scope={connectedClient} key={project.id}>
                  <SidebarGroupHeading className={`project-name ${styles.projectHeading}`}>
                    {renderGroupToggle(`project:${project.id}`, label, false)}
                    {projectLocations.missing.get(project.id) === project.path && (
                      <MissingProjectFolder name={label} locate={() => void projectLocations.locate(project)} />
                    )}
                    <button
                      type="button"
                      className={styles.newTaskButton}
                      aria-label={`New task in ${label}`}
                      onClick={() => startDraft(project.id)}
                    >
                      <svg width="12" height="12" viewBox="0 0 56 56" aria-hidden="true">
                        <path
                          fill="currentColor"
                          d="M27.988 47.734c1.149 0 2.11-.914 2.11-2.039V30.11h15.14c1.125 0 2.11-.96 2.11-2.109 0-1.148-.985-2.086-2.11-2.086h-15.14v-15.61c0-1.124-.961-2.038-2.11-2.038-1.148 0-2.086.914-2.086 2.039v15.61h-15.14c-1.125 0-2.11.937-2.11 2.085s.985 2.11 2.11 2.11h15.14v15.585c0 1.125.938 2.039 2.086 2.039"
                        />
                      </svg>
                    </button>
                  </SidebarGroupHeading>
                  {!collapsedGroups.has(`project:${project.id}`) && (
                    <div className="task-list">
                      {Object.values(draftTasks)
                        .filter((draft) => draft.project_id === project.id)
                        .map((draft) => (
                          <button
                            key={draft.id}
                            className="task-row"
                            type="button"
                            aria-current={selectedTaskId === draft.id ? 'true' : undefined}
                            onClick={() => {
                              navigationVersion.current++
                              setSelectedTaskId(draft.id)
                            }}
                          >
                            New Task
                          </button>
                        ))}
                      <SidebarProjectBranch client={connectedClient} scope={connectedClient} path={project.path} tasks={group.tasks}>
                        {(branch) => group.tasks.map((task, index, tasks) => renderSidebarTask(task, index, tasks, true, branch))}
                      </SidebarProjectBranch>
                      {renderProjectFold(project.id, group.next)}
                    </div>
                  )}
                </SidebarOptionGroup>
              )
            })}
          {phase === 'connected' && taskState && allOrdinaryProjects.length === 0 && (
            <div className="error-message">No projects are available in this daemon.</div>
          )}
        </div>
        {desktopPreferences.automationsEnabled && (
          <AutomationsSidebar open={githubPage === 'automations'}
            toggle={() => githubPage === 'automations' ? closeGithubPage() : openAutomations()} />
        )}
        <TransferIndicator open={() => setDaemonSettings({ page: 'friends' })} />
        </aside>
      </SidebarOptionProvider></SidebarShortcutTags>}

      {githubPage === 'drafts' && (
        <DraftsPage sources={draftSources()} report={pushNotice} close={() => {
          if (!remoteSelected && !selectedTask) return closeGithubPage()
          githubReturnFocus.current = null
          setGithubPage(null)
          focusPanelTask()
        }} />
      )}
      {githubPage === 'automations' && desktopPreferences.automationsEnabled && (
        <AutomationsPage
          view={automationsView}
          client={connectedClient}
          remotes={chatHosts}
          close={closeGithubPage}
          notify={pushNotice}
          provider={() => readComposerPreferences(browserComposerPreferenceStorage(), desktopPreferencesOwner).lastProvider}
          selectedPath={projects.find(project => project.id === (focusedProjectId ?? selectedTask?.project_id))?.path}
          catalog={host => {
            if (!host) return taskState
            const catalog = remoteWorkspace?.catalogs.hosts[host.hostId]?.catalog
            return catalog && 'type' in catalog ? catalog : undefined
          }}
          current={host => host ? !!remoteWorkspace && ownsChatHost(remoteWorkspace.remotes, host)
            : !!connectedClient && connectedClient === connectedClientRef.current}
          openTask={(host, id) => {
            if (!host) return void openLocalTranscriptTaskLink({ taskId: id })
            const task = remoteWorkspace?.remotes.state.hosts[host.hostId]?.catalog?.sessions.find(row => row.id === id)
            if (task && remoteWorkspace && ownsChatHost(remoteWorkspace.remotes, host))
              selectRemoteTask(remoteTaskVisit(host.hostId, host.identity, task))
            else pushNotice(desktopText(desktopPreferences.locale, 'errors.task_link_unknown'))
          }}
        />
      )}
      {githubPage === 'projects' && desktopPreferences.projectsPage && browserProject && (
        <GithubProjects views={projectsViews} review={desktopPreferences.reviewQueue} release={startReleaseTask} activity={desktopPreferences.githubActivity} browsing={desktopPreferences.githubBrowser} client={browserDestination.client} owner={browserOwner}
          requestedIssue={requestedIssue} consumeIssue={() => setRequestedIssue(undefined)}
          openRun={runLink(browserDestination)} requestedRun={requestedRun} consumeRun={() => setRequestedRun(undefined)}
          valid={() => browserDestination.current({ projectId: browserProject.id, cwd: browserProject.path })}
          projects={browserProjects} project={browserProject} choose={chooseBrowserProject}
          close={closeGithubPage}
          startFromRow={prompt => openProjectDraft(
            { projectId: browserProject.id, cwd: browserProject.path }, browserDestination, { prompt },
          )}
          notify={pushNotice}
          startTask={(item, checks) => startGithubTask(item, checks, browserDestination)}
          fixTask={(item, repo, current) => fixGithubTask(item, repo, current, browserDestination)}
        />
      )}
      {githubPage === 'inbox' && desktopPreferences.githubInbox && (
        <GithubInboxPage
          openRun={runLink(localGithub)}
          close={closeGithubPage}
          client={connectedClient}
          projects={taskState?.projects ?? []}
          tasks={taskState?.sessions ?? []}
          owner={daemonScope}
          startTask={(item, checks) => startGithubTask(item, checks, localGithub)}
          fixTask={(item, repo, current) => fixGithubTask(item, repo, current, localGithub)}
          fixOwnedTask={(task, summary, projectPath) => {
            const latest = localCatalog.current.taskState?.sessions.find(
              (candidate) => candidate.id === task.id,
            )
            const project = localCatalog.current.taskState?.projects.find(
              (candidate) => candidate.id === task.project_id,
            )
            if (
              !connectedClient?.connected || connectedClientRef.current !== connectedClient ||
              !project || project.path !== projectPath || !latest || latest.archived_at != null ||
              latest.project_id !== task.project_id ||
              JSON.stringify(latest.workspace) !== JSON.stringify(task.workspace) ||
              (latest.history_generation ?? 0) !== (task.history_generation ?? 0) ||
              !!latest.incognito !== !!task.incognito ||
              latest.last_reply_at !== task.last_reply_at || latest.status !== task.status
            )
              throw new Error('The task or daemon connection changed.')
            const prompt = githubFixPrompt({
              summary, body: null, comments: [], reviewComments: [], checks: [], commits: [], files: [],
            })
            seedExistingGithubFixDraft(drafts$, latest, prompt)
            navigationVersion.current++
            setSelectedTaskId(latest.id)
            setComposerFocus((current) => ({
              taskId: latest.id,
              sequence: (current?.sequence ?? 0) + 1,
            }))
          }}
        />
      )}
      <ProjectMenuContext.Provider value={{
        shortcut: draftSwitcher.binding,
        sources: projectSources,
        add: () => openProjectPicker(),
        openDraft: (task, store, option, current) =>
          withDraftProjectSwitch(store, task, () => switchDraftProject(task, store, option, current)),
        moved: (task, { source: { host }, project, label }) => {
          if (host && remoteWorkspace) {
            void remoteWorkspace.catalogs.selection.select({
              hostId: host.id, identity: host.identity, projectId: project.id, sessionId: task.id,
            }).catch(() => {})
          }
          setTaskToast(({ version }) => ({ message: 'Moved to ' + label, version: version + 1, archive: false }))
        },
      }}>
      <PlanApprovalContext.Provider value={approval}>
      <SurfaceActions.Provider value={{
        commitReviews: reviews,
        reviewTreeVisit,
        togglePanel: toggleTaskPanel,
        maximized: panelExpanded,
        coversChrome: panelExpanded && !sidebarVisible,
        toggleSize: activeTab && !daemonSettings ? togglePanelSize : undefined,
        editorScope: bossWorkspace?.editor ?? (panelCwd && panelTask && (!remoteSelected || panelIdentity) ? {
          taskId: panelTask.id,
          privateTask: !!panelTask.incognito,
          daemon: remoteSelected && panelIdentity ? remoteFinderEditorOwner(panelIdentity) : daemonIdentity,
          cwd: panelCwd,
        } : undefined),
        openDocument(owner, target, finder) {
          setPanelTabs(state => openPanelDocument(state, panelScope, owner, target, finder))
          setMode(undefined)
        },
        rememberSource, rememberFile, tabs: pageTabs, active: activeTab?.id, select: selectPanelTab, close: closeTab,
        choices: taskPanelAvailable ? panelChoices(
          !!(remoteSelected ? remoteRow?.task : selectedTask)?.boss_managed,
          !!remoteSelected || draftTask?.id !== selectedTask?.id,
          desktopPreferences.locale,
        ) : [],
        choose: chooseSurface,
      }}>
      {connectedClient && watchTargets.map(target => (
        <FriendWatchView
          key={target.sessionId}
          visible={showWatch && watching?.selected === target && !githubPageOpen}
          target={target}
          client={connectedClient}
          onOpen={pendingWatch?.target === target ? success => {
            setOpeningWatch(undefined)
            if (success) openWatch(target, true)
            else pushNotice('Friend command failed: Could not open the shared session.')
          } : undefined}
          stop={() => setWatch(current => removeWatch(current, target))}
        />
      ))}
      <FrameRateProvider enabled={fpsVisible && !rightVisible && !taskPanel}>
      <TaskOrCommit
        checkout={terminalPanel && terminalFiles
          ? { client: terminalPanel.visit.client, cwd: terminalFiles.cwd, taskId: terminalFiles.taskId }
          : { client: panelClient, cwd: panelCwd, taskId: selectedTerminalId ? undefined : panelTask?.id }}
        gitVisible={taskPanel === 'git'}
        focusTask={selectedTerminalId ? focusStandaloneTerminal : focusPanelTask}
        panelControls={!panelHasControls && !taskPanel && panelClient && panelCwd
          ? <><FpsCounter /><TaskPanelToggles panel={null} toggle={toggleTaskPanel} /></> : null}
        terminalWidth={showSideTerminal ? terminalWidth : 0}
        hidden={showWatch || githubPageOpen}
      >
        {remoteSelected && remoteWorkspace && !selectedTerminalId && (
          <RemoteTranscript
            onTerminalMove={moveRemoteTerminals}
            recoverSavedTerminals={terminalStorage && taskState ? recoverSavedTerminals : undefined}
            enterSteers={desktopPreferences.enterSteers}
            counselCards={selectedChatHost && remoteCounsel?.sessionId === remoteRow?.task.id
              ? {
                  advice: selectedChatHost.chats.advice,
                  prompt: remotePrompt,
                  openBoss: () => void visitManagedChat('boss', selectedChatHost),
                  inspectSource: id => {
                    if (!managedVisit()) return
                    const target = remoteManagedInspection(remoteWorkspace.remotes, selectedChatHost, id)
                    if (!target) return setWorkspaceError(desktopText(desktopPreferences.locale, 'errors.task_link_unknown'))
                    void openRemoteTask(target)
                  },
                } : undefined}
            counsel={!!remoteCounsel && remoteCounsel.sessionId === remoteRow?.task.id}
            managedHeader={managedHeader}
            bossProjectId={historyChatHost?.rows.find(row => row.role === 'boss')?.identity?.id}
            bossLifecycle={bossLifecycle}
            bossNotices={rotationLog}
            chatIntro={chatIntro}
            employeeRoute={employeeRoute}
            clearChat={selectedChatHost && managedRemoteIds.has(remoteSelected)
              ? (role, reset) => visitManagedChat(role, selectedChatHost, reset) : undefined}
            openSideChat={openSideChat}
            openCounsel={selectedChatHost && remoteCounsel && managedRemoteIds.has(remoteSelected)
              ? () => visitManagedChat('counsel', selectedChatHost) : undefined}
            workspacePreferences={desktopPreferences.workspace}
            projectName={projectName}
            turnNavigation={{ owner: pageScope, handle: turnHandle }}
            workspaceTarget={remoteRow && !remoteRow.status ? composerWorkspace(remoteRow.task as AgentSession, false, remoteRow.target) : undefined}
            onReview={openTaskReview}
            pullControl={pullControl}
            onEnvironmentCommit={openEnvironmentCommit}
            onWork={(runtime, item) => activateTab(backgroundTab(panelScope, runtime, item))}
            positionNamespace={selectionScope}
            promptHandle={remotePrompt}
            dictation={activeDictation}
            composerKeys={composerKeys}
            onSubmittedPrompt={recordRemotePrompt}
            openPastedTextPanel={openPastedTextPanel}
            pasteSubmitWords={pasteSubmitWords}
            capturePasteAdvance={capturePasteAdvance}
            openRemoteTask={openRemoteTask}
            onWorkspaceFileLink={openTranscriptFile}
            onFinderDraft={setRemoteDraftFinder}
            compact={compactTarget()}
            onLand={landFromComposer}
            readDelay={desktopPreferences.taskReadDelaySeconds}
            terminalActions={terminalActions.current}
            workspaceShortcut={workspaceShortcut}
            openFinder={() => { if (canToggleFileFinder()) toggleFileFinder() }}
            openPalette={(id) => {
              setPaletteTerminalId(id)
              setCommandPaletteOpen(true)
            }}
            terminalFocused={remoteTerminalFocused}
            terminalCommand={remoteTerminal}
            cardHeight={cardHeight}
            focusComposer={remoteFocus}
            panel={rightVisible ? 'right' : taskPanel}
            togglePanel={panelHasControls ? undefined : toggleTaskPanel}
            workspace={remoteWorkspace}
            body={remoteTranscriptBody}
            findRequest={transcriptFindOpen ? transcriptFind : null}
            findInput={transcriptFindInput}
            moveMatch={moveTranscriptMatch}
            closeFind={closeTranscriptFind}
            resetFind={() => setTranscriptFind((open) => open === transcriptFind ? null : open)}
          />
        )}
        <header className={selectedTerminalId || remoteSelected ? styles.hiddenTerminalSurface : 'task-header'}>
          {transcriptTask && ((!remoteSelected && managedHeader) || (
            <span className={styles.taskTitle}>
              {taskTitle(transcriptTask.title, transcriptTask.auto_title)}
            </span>
          ))}
          {inspectedTask && <ArchivedEmployeeBadge task={inspectedTask}
            bossProjectId={chatRows.find(row => row.role === 'boss')?.identity?.id} />}
          {gitCwd && connectedClient && selectedTask && !selectedTask.boss_managed &&
            !selectedTerminalId && !remoteSelected && !githubPageOpen && !projectFile && (
              <TaskChangeButton client={connectedClient} task={selectedTask} cwd={gitCwd} onReview={openTaskReview} />
            )}
          {!remoteSelected && pullControl}
          {openProjectPath && (
            <ProjectOpenIn key={openProjectPath} path={openProjectPath} onError={setWorkspaceError} />
          )}
          {!remoteSelected && !selectedTerminalId && !githubPageOpen && !projectFile && viewedTask && (
            <TaskEnvironment key={pageScope} task={activeLive?.session ?? viewedTask}
              work={live.taskId === viewedTask.id ? live.work : null}
              onWork={(runtime, item) => activateTab(backgroundTab(panelScope, runtime, item))}
              git={gitCwd && connectedClient && !viewedTask.boss_managed ? {
                client: connectedClient, daemon: daemonIdentity, cwd: gitCwd,
                current: () => connectedClientRef.current === connectedClient &&
                  selectedTaskRef.current?.id === viewedTask.id,
              } : undefined}
              onReview={openTaskReview} onCommit={openEnvironmentCommit} />
          )}
          {gitCwd &&
            connectedClient &&
            selectedTask &&
            !selectedTask.boss_managed &&
            draftTask?.id !== selectedTask.id && (
              <TerminalToggle
                open={terminalPanelVisible && !!taskTerminal}
                toggle={toggleTaskTerminal}
              />
            )}
          {!panelHasControls && !selectedTerminalId && !remoteSelected && <FpsCounter />}
          {!panelHasControls && (gitCwd || bossChat) && connectedClient && (
            <TaskPanelToggles panel={rightVisible ? 'right' : taskPanel} toggle={toggleTaskPanel} />
          )}
          {activeLanding && !showTranscript && (
            <button
              type="button"
              className="retry-button"
              onClick={() => returnToLatest(selectedTaskId!)}
            >
              Return to latest
            </button>
          )}
        </header>
        <div
          className={!frames.size || (sideTerminal && (!showSideTerminal || !!remoteSelected))
            ? styles.hiddenTerminalSurface
            : sideTerminal ? styles.sideTerminal : selectedTerminalId ? styles.paneGroup : styles.paneDock}
          data-panel-width={sideTerminal || undefined}
          style={sideTerminal ? { width: terminalWidth } : !selectedTerminalId && split ? { height: cardHeight } : undefined}
        >
        {showSideTerminal && !remoteSelected && <SurfaceStrip />}
        <div className={sideTerminal || split || selectedTerminalId ? styles.paneGroup : styles.paneDock} style={split && !sideTerminal && !selectedTerminalId ? { height: cardHeight } : undefined}>
        {terminalClient.current &&
          terminals.filter((terminal) => !terminal.deferred).map((terminal) => {
            const client = paneClient(terminal)
            return <section
              key={terminal.id}
              aria-label="Terminal"
              data-terminal-drop={terminalIsVisible(terminal) ? terminal.id : undefined}
              style={{
                ...(split ? frames.get(terminal.id) : !selectedTerminalId && !sideTerminal ? { height: cardHeight } : undefined),
                ...(terminalDrop === terminal.id ? { outline: '2px solid var(--accent)', outlineOffset: '-2px' } : undefined),
              }}
              className={
                terminalIsVisible(terminal)
                  ? split ? styles.splitPane : !selectedTerminalId && !sideTerminal ? styles.terminalPanel : styles.paneGroup
                  : styles.hiddenTerminalSurface
              }
            >
              <header
                className={selectedTerminalId && !split ? 'task-header' : styles.terminalCardHeader}
                onKeyDown={(event) => {
                  if (selectedTerminalId || terminalToClose || !terminalIsVisible(terminal)) return
                  const action = terminalHeaderKeys.current?.(event, terminal.id, !showSideTerminal)
                  if (!action) return
                  if (action === 'close-docked') return requestCloseTerminal(terminal.id)
                  const now = Date.now()
                  if (!dockEscape.busy || now < dockEscape.deadline)
                    hideDockedTerminal(terminal)
                  else setTerminalEscapeArm({ id: terminal.id, deadline: now + 3000 })
                }}
              >
                {!terminalIsVisible(terminal) ? null : client && (!selectedTerminalId || split) ? (
                  <TerminalCardHeader
                    actions={paneMenu(terminal)}
                    title={terminal.customTitle ?? terminal.title}
                    client={client}
                    cwd={terminal.shell.workingDirectory}
                    projects={paneProjects(terminal)}
                    armed={!!dockEscape.deadline}
                    expand={() => toggleTerminalMaximize(terminal)}
                    dismiss={() => selectedTerminalId ? requestCloseTerminal(terminal.id) : hideDockedTerminal(terminal)}
                  />
                ) : terminal.owner && !terminal.detached ? (
                  <div className={styles.terminalTabs}>
                    {sidebarTerminals.map((row) => row.anchor)
                      .filter((item) => item.owner === terminal.owner && !item.detached)
                      .map((item) => (
                        <button
                          key={item.id}
                          type="button"
                          aria-current={item.id === terminal.id ? 'true' : undefined}
                          onClick={() => selectTerminal(item)}
                        >
                          {item.customTitle ?? item.title}
                        </button>
                      ))}
                    <button
                      type="button"
                      aria-label="New task terminal"
                      onClick={() => createTaskTerminalTab(terminal)}
                    >
                      <svg
                        width="14"
                        height="14"
                        viewBox="0 0 56 56"
                        fill="currentColor"
                        aria-hidden="true"
                      >
                        <path d="M27.988 47.734c1.149 0 2.11-.914 2.11-2.039V30.11h15.14c1.125 0 2.11-.96 2.11-2.109c0-1.148-.985-2.086-2.11-2.086h-15.14v-15.61c0-1.124-.961-2.038-2.11-2.038-1.148 0-2.086.914-2.086 2.039v15.61h-15.14c-1.125 0-2.11.937-2.11 2.085s.985 2.11 2.11 2.11h15.14v15.585c0 1.125.938 2.04 2.086 2.04" />
                      </svg>
                    </button>
                    <button
                      type="button"
                      aria-label="Close terminal"
                      className={
                        !!dockEscape.deadline ? styles.terminalEscapeArmed : undefined
                      }
                      onClick={() => requestCloseTerminal(terminal.id)}
                    >
                      {!!dockEscape.deadline ? (
                        'Esc'
                      ) : (
                        <svg
                          width="14"
                          height="14"
                          viewBox="0 0 24 24"
                          fill="none"
                          stroke="currentColor"
                          strokeWidth="2"
                          strokeLinecap="round"
                          aria-hidden="true"
                        >
                          <path d="m6 6 12 12M18 6 6 18" />
                        </svg>
                      )}
                    </button>
                  </div>
                ) : (
                  terminal.shell.workingDirectory.split('/').filter(Boolean).at(-1) ||
                  terminal.shell.workingDirectory
                )}
                {!checkoutHeader && terminalGitAvailable && ambientGit?.pane === terminal.id && (
                  <GitPanelToggle open={taskPanel === 'git'} toggle={() => toggleTaskPanel('git')} />
                )}
                {selectedTerminalId && !split && terminalIsVisible(terminal) && <><FpsCounter />{paneMenu(terminal)}</>}
              </header>
              {terminal.detached && (
                <div role="status" className="error-message">
                  {terminal.detached === 'workspace-changed'
                    ? 'This terminal remains in the task’s previous workspace.'
                    : 'This terminal’s task was removed; the daemon may have closed its shell.'}
                </div>
              )}
              {terminal.error && (
                <div role="status" className="error-message">
                  {terminal.error}
                </div>
              )}
              <div className={selectedTerminalId ? styles.terminalBody : styles.terminalCardBody}>
                {!client ? (
                  <div role="status" className="error-message">Waiting for the original remote host.</div>
                ) : <TerminalView
                  client={client}
                  id={terminal.id}
                  commandReviews={terminalCommandReviews.current}
                  owner={terminal.bridgeOwner ?? terminal.owner}
                  remote={!!terminal.remote}
                  localFiles={!terminal.remote && daemonConfig.kind !== 'external'}
                  commandTask={() => {
                    if (terminal.remote) {
                      const host = remoteWorkspace?.remotes.state.hosts[terminal.remote.hostId]
                      if (!host?.catalog || !("type" in host.catalog)) return null
                      const session = host.catalog.sessions.find(row => row.id === terminal.owner)
                      return session ? (session as AgentSession) : null
                    }
                    if (!terminal.owner) return selectedTask ?? null
                    return draftTasks[terminal.owner] ??
                      taskState?.sessions.find(row => row.id === terminal.owner) ?? null
                  }}
                  command={terminal.command}
                  commandTerminal={terminal.commandTerminal}
                  syncCommand={terminal.syncCommand}
                  cwd={terminal.launchDirectory ?? terminal.cwd}
                  restoreRoot={terminal.cwd}
                  historyScope={terminal.remote ? standaloneScope(terminal.remote) : terminalCloseScope}
                  historyId={terminal.scrollbackId ?? terminal.id}
                  historyAllowed={() => terminalHistoryAllowed(terminal.owner, [
                    ...(terminalHistoryOwners.current.taskState?.sessions ?? []),
                    ...Object.values(terminalHistoryOwners.current.draftTasks),
                  ])}
                  legacyScrollbackId={terminal.remote || daemonConfig.kind === 'external' ? undefined : terminal.legacyScrollbackId}
                  resume={!!terminal.resume}
                  shell={terminal.shell}
                  onMissing={(workingDirectory) => restoreMissingTerminal({
                    ...terminal, shell: { ...terminal.shell, workingDirectory },
                  })}
                  onStarted={terminal.remote ? () => setTerminals(items => items.map(item =>
                    item.id === terminal.id && (!item.resume || item.error)
                      ? { ...item, resume: true, error: null } : item,
                  )) : undefined}
                  retain={() => (!!terminal.remote || retainedTerminals.current.has(terminal.id)) &&
                    !terminalCloseIntents.current.has(terminal.id)}
                  focusPane={terminal.id === (zoomed ?? (paneFocus && frames.has(paneFocus) ? paneFocus : surfaceId))}
                  active={terminalIsVisible(terminal)}
                  docked={!selectedTerminalId && terminalIsVisible(terminal)}
                  floating={!selectedTerminalId && !showSideTerminal && terminalIsVisible(terminal)}
                  groupBusy={!selectedTerminalId && terminalIsVisible(terminal) && dockEscape.busy}
                  escapeDeadline={terminalIsVisible(terminal) && !selectedTerminalId ? dockEscape.deadline : 0}
                  terminalActions={terminalActions.current}
                  workspaceFollowers={workspaceFollowers.current}
                  focusRequest={terminalFocusRequest}
                  onFocusChange={(focused) => {
                    if (focused && selectedTerminalId && terminalIsVisible(terminal)) setPaneFocus(terminal.id)
                    setFocusedTerminalId((current) =>
                      focused ? terminal.id : current === terminal.id ? null : current,
                    )
                  }}
                  onEscape={(action, deadline) => {
                    if (action === 'clear') {
                      setTerminalEscapeArm((current) =>
                        current && visibleIds.includes(current.id) && current.deadline === deadline ? null : current,
                      )
                      return
                    }
                    if (selectedTerminalId || !terminalIsVisible(terminal)) return
                    if (action === 'arm' && deadline !== undefined)
                      setTerminalEscapeArm({ id: terminal.id, deadline })
                    else if (action === 'hide') hideDockedTerminal(terminal)
                  }}
                  onDisposed={(closed) => {
                    if (!terminalCloseIntents.current.delete(terminal.id)) return
                    const queue = paneCloseQueue(terminal)
                    if (closed) queue.confirm(terminal.id)
                    else queue.release(terminal.id)
                  }}
                  onOpenServer={terminal.remote ? undefined : openServer}
                  onServer={terminal.remote ? undefined : (url) => {
                    const row = sidebarTerminals.find(({ members }) =>
                      members.some(item => item.id === terminal.id),
                    )
                    if (!row) return
                    if (!row.anchor.pinned) setTerminals(items =>
                      items.map(item => item.id === row.anchor.id ? { ...item, pinned: true } : item),
                    )
                    setServers(queue => queueServer(queue, { id: terminal.id, url }))
                  }}
                  onTitle={(title) =>
                    setTerminals((current) =>
                      current.map((item) =>
                        item.id === terminal.id ? { ...item, title: title.trim() || 'Terminal' } : item,
                      ),
                    )
                  }
                  commandPreview={terminal.commandPreview ??
                    (taskToast.failedId === terminal.id ? taskToast.preview : undefined)}
                  previewVisible={taskToastVisible && taskToast.runId === terminal.id}
                  onCommandFinished={terminal.backgroundCommand ? (code) => {
                    if (terminalCloseIntents.current.has(terminal.id)) return
                    const name = terminal.command ? commandLabel(terminal.command) : 'Command'
                    const locale = desktopPreferences.locale
                    if (!remoteSelected && !selectedTerminalId && !terminal.detached && selectedTaskRef.current?.id === terminal.owner) {
                      const message = commandResult(locale, name, code)
                      setTaskToast(({ version }) => ({
                        version: version + 1, message, archive: false,
                        failedId: code !== 0 ? terminal.id : undefined,
                        preview: code !== 0 ? terminal.commandPreview : undefined,
                      }))
                      if (code !== 0) selectTerminal(terminal)
                    }
                    if (code === 0 && terminal.command?.close_on_success &&
                        !fileEditors.terminalChanges([terminal.id]).length) {
                      closeTerminal([terminal.id])
                      return
                    }
                    setTerminals(items => items.map(item => item.id !== terminal.id ? item : {
                      ...item, backgroundCommand: false, commandPreview: undefined,
                      shell: code === null ? { ...item.shell, running: false, initial: undefined } : item.shell,
                    }))
                  } : undefined}
                  onShellEvent={(event) => {
                    if ((event.type === 'end' || event.type === 'command-exit') &&
                        terminalGitWatcher.current?.pane === terminal.id)
                      terminalGitWatcher.current.completed()
                    const startedAt = event.type === 'begin' ? Date.now() : undefined
                    setTerminals((current) => {
                      const source = current.find((item) => item.id === terminal.id)
                      if (!source) return current
                      const row = successfulTerminalCompletion(source.shell, event)
                        ? terminalRows(current, paneGroups).find(({ members }) =>
                            members.some((item) => item.id === terminal.id),
                          )
                        : undefined
                      const markUnread = row && !row.members.some((item) => visibleIds.includes(item.id))
                      return current.map((item) => {
                        const shell = item.id === terminal.id
                          ? applyTerminalShellEvent(item.shell, event) : item.shell
                        const unreadCompletion = markUnread && item.id === row.anchor.id
                          ? true : item.unreadCompletion
                        const commandStartedAt = item.id === terminal.id && startedAt !== undefined
                          ? startedAt : item.commandStartedAt
                        return shell !== item.shell || unreadCompletion !== item.unreadCompletion || commandStartedAt !== item.commandStartedAt
                          ? {
                              ...item, shell, unreadCompletion, commandStartedAt,
                            }
                          : item
                      })
                    })
                  }}
                  onExit={() =>
                    setTerminals((current) =>
                      current.map((item) =>
                        item.id === terminal.id
                          ? {
                              ...item,
                              exited: true,
                              shell: { ...item.shell, running: false },
                              error: 'Terminal process exited.',
                            }
                          : item,
                      ),
                    )
                  }
                  onRecovered={(message) =>
                    setTerminals((current) =>
                      current.map((item) =>
                        item.id === terminal.id && item.error === message ? { ...item, error: null } : item,
                      ),
                    )
                  }
                  onError={(error) =>
                    setTerminals((current) =>
                      current.map((item) => (item.id === terminal.id ? { ...item, error } : item)),
                    )
                  }
                  onShortcut={(shortcut) => {
                    if (!terminalIsVisible(terminal) || terminalToClose) return
                    if (isWorkspaceShortcut(shortcut)) return workspaceShortcut(shortcut, terminal.id)
                    if (shortcut === 'close' || shortcut === 'close-docked') {
                      const target = terminalCloseTarget(shortcut, !selectedTerminalId && !showSideTerminal)
                      if (target === 'pane') requestCloseTerminal(terminal.id)
                      else if (target === 'group') requestCloseGroup(terminal.id)
                      return
                    }
                    if (shortcut === 'stop-task') {
                      const composer = localPrompt.current
                      if (!selectedTerminalId && terminalIsVisible(terminal) &&
                          !transcriptFindOpen && terminal.owner && composer?.taskId === terminal.owner &&
                          composer.client === connectedClient) composer.stopFromTerminal()
                    }
                    else if (shortcut === 'new' && selectedTerminalId && !zoomed)
                      createTerminal(terminal.shell.workingDirectory || terminal.cwd, undefined, true, { remote: terminal.remote })
                    else if (shortcut === 'new' && !selectedTerminalId && !standaloneDock && terminal.owner)
                      createTaskTerminalTab(terminal)
                    else if (shortcut === 'split' || shortcut === 'split-down' || shortcut === 'new')
                      splitTerminal(terminal, shortcut === 'split-down')
                    else if (shortcut === 'maximize') toggleTerminalMaximize(terminal)
                    else if (shortcut === 'finder') {
                      if (canToggleFileFinder()) toggleFileFinder()
                    }
                    else if (shortcut === 'palette') {
                      setPaletteTerminalId(terminal.id)
                      setCommandPaletteOpen(true)
                    } else if (shortcut === 'cycle') openTerminals()
                    else toggleTaskTerminal()
                  }}
                />}
              </div>
            </section>
          })}
        </div>
        {showSideTerminal && !remoteSelected && <TerminalPanelResize />}
        </div>
        <div ref={transcriptBody} className={selectedTerminalId || remoteSelected ? styles.hiddenTerminalSurface : styles.taskBody}>
        <TranscriptTop lifecycle={!remoteSelected && bossLifecycle}>
          {daemonRequest && (
            <PermissionCard
              pinned
              key={live.daemonRequestRevision}
              permission={daemonRequest}
              onRespond={localAttention.respondPermission}
            />
          )}
        </TranscriptTop>
        {transcriptFindOpen && !remoteSelected && transcriptTask && connectedClient && (
          <TranscriptFind
            key={transcriptFind.revision}
            initialQuery={transcriptFind.initialQuery}
            client={connectedClient}
            taskId={transcriptTask.id}
            liveChange={activeLive}
            turnNavigation={{ owner: pageScope, handle: turnHandle }}
            loadedWindow={visibleTranscript?.kind === 'window' ? visibleTranscript.window : null}
            inputRef={transcriptFindInput}
            moveRef={moveTranscriptMatch}
            onClose={closeTranscriptFind}
            onOutputFind={setOutputFind}
            onFind={(match) => {
              if (match.live) {
                if (activeLive?.session.id !== transcriptTask.id) return
                setSearchLanding(null)
                setLiveFindLanding({ taskId: transcriptTask.id, key: crypto.randomUUID(), ...match.live })
                return
              }
              setLiveFindLanding(null)
              setSearchLanding({
                taskId: transcriptTask.id,
                messageId: match.entryId,
                match,
                key: crypto.randomUUID(),
              })
            }}
          />
        )}
        {showTranscript ? (
          <TranscriptView
            greeting={inspectedTask ? undefined : () => (
              <NewTaskGreeting
                saved
                client={connectedClient}
                task={transcriptTask}
                store={drafts$}
                label={projectName(transcriptTask.project_id)}
                projectless={projectlessProjects.some(project => project.id === transcriptTask.project_id)}
                blocked={!connectedClient.connected || movingWorktree}
                current={() => selectedTaskRef.current === transcriptTask &&
                  connectedClientRef.current === connectedClient && connectedClient.connected}
                restoreFocus={() => setComposerFocus(current => ({
                  taskId: transcriptTask.id, sequence: (current?.sequence ?? 0) + 1,
                }))}
                onError={message => { if (message) pushNotice(message) }}
              />
            )}
            turnNavigation={!remoteSelected && !selectedTerminalId ? { owner: pageScope, handle: turnHandle } : undefined}
            onTurnPage={messageId => {
              if (transcriptTaskRef.current?.id !== transcriptTask.id || connectedClientRef.current !== connectedClient) return
              setLiveFindLanding(null)
              setSearchLanding({ taskId: transcriptTask.id, messageId, key: crypto.randomUUID() })
            }}
            onTurnTail={activeLanding ? () => returnToLatest(transcriptTask.id) : undefined}
            backgroundWork={live.taskId === selectedTaskId ? live.work : null}
            onWork={(runtime, item) => activateTab(backgroundTab(panelScope, runtime, item))}
            onReviewTurn={inspectedTask ? undefined : openTaskReview}
            pendingCheckpointTurn={transcriptCheckpoint.pendingTurn}
            capturedCheckpoint={transcriptCheckpoint.captured}
            client={connectedClient}
            revealLocalAttachments={daemonConfig.kind === 'unconfigured'}
            counsel={chatRows.some(row => row.role === 'counsel' && row.sessionId === transcriptTask.id)
              ? {
                  advice: chats.advice,
                  prompt: localPrompt,
                  openBoss: () => void visitManagedChat('boss'),
                  inspectSource: (id) => {
                    if (transcriptTaskRef.current?.id !== transcriptTask.id) return
                    if (!taskState?.sessions.some(task => task.id === id)) {
                      setWorkspaceError(desktopText(desktopPreferences.locale, 'errors.task_link_unknown'))
                      return
                    }
                    void openTaskVisit(id, undefined, undefined, 'inspect')
                  },
                }
              : undefined}
            bossNotices={remoteSelected ? undefined : rotationLog}
            reportTasks={taskState?.sessions}
            onSentPaste={paste => openPastedTextPanel(connectedClient, paste,
              () => connectedClientRef.current === connectedClient &&
                transcriptTaskRef.current?.id === transcriptTask.id,
              () => setComposerFocus(current => ({
                taskId: transcriptTask.id, sequence: (current?.sequence ?? 0) + 1,
              })),
            )}
            onLinkPress={(target, resolvedReference) => {
              if (connectedClientRef.current !== connectedClient ||
                  transcriptTaskRef.current?.id !== transcriptTask.id) return
              const link = transcriptTaskLink(target)
              if (link) {
                void openDesktopTaskLink(link).catch(() => {
                  setWorkspaceError('Could not open the linked task.')
                })
                return
              }
              followTranscriptLink(target, resolvedReference)
            }}
            onRunCodeBlock={!inspectedTask && daemonConfig.kind === 'unconfigured'
              ? (command, code, message) => void runTranscriptBlock(transcriptTask, connectedClient, command, code, message)
              : undefined}
            task={transcriptTask}
            forking={forkingTaskIds.has(transcriptTask.id) || !forkRecovery.ready || !!forkRecovery.pending}
            forkNotice={[forkNotices[transcriptTask.id], replacement.error].filter(Boolean).join(' ') || undefined}
            forkRecoveryPending={!!forkRecovery.pending}
            forkRecoveryError={forkRecovery.error}
            forkRecoveryBusy={forkingTaskIds.has(transcriptTask.id)}
            forkRecoveryChecking={checkingForkIds.has(transcriptTask.id)}
            onCheckForkRecovery={connectedClient.responseForkReceiptsAvailable
              ? () => void checkTaskFork(transcriptTask)
              : undefined}
            onClearForkRecovery={() => {
              try {
                if (forkRecovery.pending) forkRecovery.clear(forkRecovery.pending)
                setForkNotices((current) => {
                  const next = { ...current }
                  delete next[transcriptTask.id]
                  return next
                })
              } catch {
                setWorkspaceError('Could not clear fork recovery. Check local storage and retry.')
              }
            }}
            onFork={inspectedTask ? undefined : (turnCount, turnId, historyGeneration) =>
              void forkTaskResponse(transcriptTask, turnCount, turnId, historyGeneration)
            }
            rewindEdit={inspectedTask ? undefined : rewindEdits[transcriptTask.id]}
            rewindPending={!inspectedTask && rewindPending?.target.taskId === transcriptTask.id ? rewindPending : null}
            rewindReplacementRecorded={replacement.recorded}
            onComposeMessage={inspectedTask ? undefined : (text) => {
              if (connectedClientRef.current !== connectedClient ||
                selectedTaskRef.current?.id !== transcriptTask.id ||
                !!selectedTaskRef.current.incognito !== !!transcriptTask.incognito) return
              drafts$.edit(transcriptTask, text)
              void drafts$.save(transcriptTask).catch(() => {})
              setComposerFocus((current) => ({
                taskId: transcriptTask.id,
                sequence: (current?.sequence ?? 0) + 1,
              }))
            }}
            onBeginRewind={(target) => void beginRewind(target)}
            onChangeRewind={(text) =>
              setRewindEdits((current) => {
                const edit = current[transcriptTask.id]
                return edit ? { ...current, [transcriptTask.id]: { ...edit, text } } : current
              })
            }
            onCancelRewind={() => {
              setRewindEdits((current) => {
                const next = { ...current }
                delete next[transcriptTask.id]
                return next
              })
              setComposerFocus((current) => ({
                taskId: transcriptTask.id,
                sequence: (current?.sequence ?? 0) + 1,
              }))
            }}
            onSubmitRewind={() => void submitRewind(transcriptTask.id)}
            onRestoreRewind={() => {
              const current = () => {
                const live = selectedTaskRef.current
                if (!live || navigationVersion.current !== transcriptVisit || selectedTerminalRef.current ||
                    connectedClientRef.current !== connectedClient || !sameGitTaskPrivacy(transcriptTask, live) ||
                    live.project_id !== transcriptTask.project_id || live.archived_at !== transcriptTask.archived_at)
                  return false
                const root = localCatalog.current.taskState?.projects.find(row => row.id === live.project_id)?.path
                return rewindTaskCwd(live, root) === gitCwd
              }
              if (!current()) return
              void (async () => {
                try {
                  if (!rewindFlow || !rewindPending || rewindPending.target.taskId !== transcriptTask.id || rewindRunning.current.has(transcriptTask.id))
                    throw new Error('Wait for the rewind to finish before restoring the edit.')
                  const saved = await rewindFlow.restore(transcriptTask.id, rewindPending, (pending) =>
                    restoreRewindDraft(drafts$, transcriptTask, {
                      projectPath: taskProjectPath,
                      cwd: gitCwd,
                      incognito: !!selectedTask?.incognito,
                    }, pending),
                  )
                  if (!current()) return
                  setForkNotices((current) => ({
                    ...current,
                    [transcriptTask.id]: rewindDraftNotice(saved),
                  }))
                  setComposerFocus((current) => ({
                    taskId: transcriptTask.id,
                    sequence: (current?.sequence ?? 0) + 1,
                  }))
                } catch (cause) {
                  if (!current()) return
                  setWorkspaceError(
                    cause instanceof Error ? cause.message : 'Could not restore the edit.',
                  )
                }
              })()
            }}
            onClearRewind={() => {
              if (!rewindFlow || !rewindPending || rewindPending.target.taskId !== transcriptTask.id) return
              try {
                rewindFlow.clearAfterInspection(transcriptTask.id, rewindPending)
                unfenceRemoteRewind(followUps$, transcriptTask.id)
                setRewindPending(null)
                setRewindEdits((current) => {
                  const next = { ...current }
                  delete next[transcriptTask.id]
                  return next
                })
                refreshWorkspace.current?.()
                refreshAfterRewind(connectedClient, transcriptTask.id)
              } catch (cause) {
                setWorkspaceError(
                  cause instanceof Error ? cause.message : 'Could not clear rewind state.',
                )
              }
            }}
            landingDaemon={daemonIdentity}
            landingCheckout={gitCwd ? JSON.stringify([daemonIdentity, gitCwd]) : undefined}
            landingCurrent={() => connectedClientRef.current === connectedClient &&
              selectedTaskRef.current?.id === transcriptTask.id}
            workspacePath={gitCwd}
            key={`${selectedTaskId}:${activeLanding?.key ?? 'latest'}`}
            data={
              visibleLive
                ? { kind: 'window', window: visibleLive.window }
                : (transcript.data as SavedTranscript)
            }
            live={visibleLive ?? undefined}
            outputFind={outputFind}
            liveFindLanding={liveFindLanding?.taskId === transcriptTask.id ? liveFindLanding : null}
            revealActivityId={landingActivityId}
            revealActivityRow={landingActivityId ? landingRowKey : undefined}
            revealMessageRow={explicitLanding && !landingActivityId ? landingRowKey : undefined}
            steerPreviews={steerPreviews}
            removablePreviews={queuedPreviewIds}
            onRemovePreview={(id) => followUps$.remove(transcriptTask.id, id)}
            initialPosition={
              activeLanding
                ? {
                    kind: 'row',
                    key: landingRowKey!,
                    viewOffset: 'viewOffset' in activeLanding && typeof activeLanding.viewOffset === 'number' ? activeLanding.viewOffset : 0,
                    entryId: activeLanding.messageId,
                    revision:
                      savedTranscript?.kind === 'window'
                        ? savedTranscript.window.revision
                        : undefined,
                  }
                : restoredInitialPosition
            }
            onSavePosition={(position) => {
              if (explicitLanding || positionEpoch.current !== reopenLatest) return
              saveDesktopTranscriptPosition(transcriptTask.id, position)
            }}
            refreshing={transcript.loading}
            loadingEarlier={visibleLive ? live.loadingEarlier : transcript.loadingEarlier}
            error={activeLanding || inspectedTask ? transcript.error : (live.error ?? transcript.error)}
            onRetry={() => {
              if (!inspectedTask && !activeLanding && live.error) void live$.open(connectedClient, transcriptTask)
              else void transcript$.retry(connectedClient)
            }}
            onEarlier={() => {
              if (visibleLive) void live$.earlier(connectedClient)
              else void transcript$.earlier(connectedClient)
            }}
            loadingPayload={visibleLive ? live.loadingPayload : transcript.loadingPayload}
            onMoreMessage={(id) => {
              if (visibleLive) void live$.moreMessage(connectedClient, id)
              else void transcript$.moreMessage(connectedClient, id)
            }}
            onMoreActivity={(id, field) => {
              if (visibleLive) void live$.moreActivity(connectedClient, id, field)
              else void transcript$.moreActivity(connectedClient, id, field)
            }}
          />
        ) : (
          <div className="empty-state" role="status">
            {phase === 'unconfigured' ? (
              <>
                <div className="empty-title">Connect a local daemon</div>
                <div className="error-message">
                  Set GODDARD_DAEMON_ADDRESS and GODDARD_DAEMON_TOKEN to connect to an existing
                  daemon.
                </div>
              </>
            ) : phase === 'connecting' ? (
              <div className="empty-title">Connecting to the daemon…</div>
            ) : error || phase === 'disconnected' || phase === 'error' ? (
              <>
                <div className="empty-title">The workspace could not be loaded</div>
                <div className="error-message">{error ?? 'Reconnect to continue.'}</div>
                <button
                  className="retry-button"
                  onClick={() => setRetryCount((count) => count + 1)}
                  type="button"
                >
                  Retry
                </button>
              </>
            ) : selectedTask && draftTask?.id === selectedTask.id ? (
              <>
                <NewTaskGreeting
                  key={selectedTask.id}
                  client={connectedClient}
                  task={selectedTask}
                  store={drafts$}
                  label={projectName(selectedTask.project_id)}
                  projectless={projectlessProjects.some(project => project.id === selectedTask.project_id)}
                  blocked={!connectedClient?.connected || movingWorktree ||
                    preparedDrafts.current.has(selectedTask.id) || uncertainTaskIds.has(selectedTask.id)}
                  current={() => selectedTaskRef.current === selectedTask && !movingDraft.current &&
                    connectedClientRef.current === connectedClient && !!connectedClient?.connected &&
                    !preparedDrafts.current.has(selectedTask.id)}
                  restoreFocus={() => setComposerFocus(current => ({
                    taskId: selectedTask.id, sequence: (current?.sequence ?? 0) + 1,
                  }))}
                  onError={message => { if (message) pushNotice(message) }}
                >
                  {draftSyncCwd && connectedClient && !movingWorktree && (
                    <DraftSyncNotice
                      key={JSON.stringify([selectedTask.id, draftSyncCwd, selectedTask.workspace])}
                      client={connectedClient}
                      cwd={draftSyncCwd}
                      taskId={selectedTask.id}
                      daemon={daemonIdentity}
                      planned={selectedTask.workspace?.kind === 'newWorktree' ? selectedTask.workspace : undefined}
                      autoFetch={desktopPreferences.autoFetchRemotes}
                      merge={desktopPreferences.syncWithMerge}
                      running={terminals.some(item => item.cwd === draftSyncCwd && item.syncCommand &&
                        item.backgroundCommand && !item.exited && !item.error)}
                      current={() => selectedTaskRef.current === selectedTask &&
                        connectedClientRef.current === connectedClient && !movingDraft.current &&
                        !preparedDrafts.current.has(selectedTask.id)}
                      notify={pushNotice}
                      run={command => createTerminal(draftSyncCwd, selectedTask.id, false, {
                        command, background: true, syncCommand: true,
                      })}
                    />
                  )}
                </NewTaskGreeting>
                {uncertainTaskIds.has(selectedTask.id) && (
                  <button
                    type="button"
                    className="retry-button"
                    onClick={() => openStartedTask(selectedTask.id)}
                  >
                    Open task
                  </button>
                )}
              </>
            ) : transcriptTask ? (
              transcript.taskId === selectedTaskId && transcript.error ? (
                <>
                  <div className="empty-title">The task could not be loaded</div>
                  <div className="error-message">{transcript.error}</div>
                  {connectedClient && (
                    <button
                      className="retry-button"
                      type="button"
                      onClick={() => {
                        void transcript$.retry(connectedClient)
                      }}
                    >
                      Retry
                    </button>
                  )}
                </>
              ) : (
                <TaskLoadingMark
                  key={transcriptTask.id}
                  started={transcript.taskId === transcriptTask.id ? transcript.loadingSince : null}
                />
              )
            ) : !focusedProject && connectedClient ? (
              <OpenProjectGreeting
                external={daemonConfig.kind === 'external'}
                disabled={projectlessPending || !connectedClient.connected}
                open={() => openProjectPicker()}
                withoutProject={() => void startProjectless(true)}
              />
            ) : (
              <div className="empty-title">Select a task</div>
            )}
          </div>
        )}
        {selectedTask && connectedClient && phase === 'connected' && !remoteSelected &&
        !selectedTerminalId && !githubPageOpen && draftTask?.id !== selectedTask.id && (
          <TranscriptAnnotationOffer
            key={JSON.stringify([daemonIdentity, selectedTask.id, !!selectedTask.incognito])}
            owner={transcriptBody}
            focus={() => setComposerFocus((current) => ({
              taskId: selectedTask.id,
              sequence: (current?.sequence ?? 0) + 1,
            }))}
            store={drafts$}
            task={selectedTask}
            current={() => connectedClientRef.current === connectedClient &&
              selectedTaskRef.current?.id === selectedTask.id &&
              !!selectedTaskRef.current.incognito === !!selectedTask.incognito}
            fail={(message) => setAnnotationError(message ? { taskId: selectedTask.id, message } : null)}
          />
        )}
        {selectedTask && annotationError?.taskId === selectedTask.id && (
          <div role="alert">{annotationError.message}</div>
        )}
        {userInput ? (
          <UserInputCard
            key={live.userInputRevision}
            input={userInput}
            draftKey={JSON.stringify([
              daemonIdentity,
              selectedTaskId,
              live.runtimeId,
              activeLive?.session.turns.at(-1)?.id,
              userInput,
            ])}
            drafts={inputDrafts.current}
            onSubmit={localAttention.respondUserInput}
            supportsActions={
              live.supportsUserInputActions || userInput.requestId.startsWith('agent-ask-')
            }
            onClarify={localAttention.clarifyUserInput}
            onDismiss={localAttention.dismissUserInput}
          />
        ) : (
          permission && (
            <PermissionCard
              key={live.permissionRevision}
              permission={permission}
              onRespond={localAttention.respondPermission}
            />
          )
        )}
        {selectedTask && draftTask?.id !== selectedTask.id && (
          <TaskFollowUps
            key={selectedTask.id}
            task={selectedTask}
            client={connectedClient}
            queue={followUps$}
            drafts={drafts$}
            live={activeLive?.session}
            saved={savedTranscript}
            boss={member?.role === 'boss'}
            employee={!!employeeRoute}
            transcriptMessageIds={transcriptMessageIds}
            canSteer={live.taskId === selectedTask.id && live.supportsSteer}
            focus={() => setComposerFocus(current => ({
              taskId: selectedTask.id, sequence: (current?.sequence ?? 0) + 1,
            }))}
          />
        )}
        {selectedTask && draftTask?.id === selectedTask.id && (
          <NewTaskOptions
            draftTask={draftTask}
            setDraftTask={setDraftTask}
            disabled={preparedDrafts.current.has(draftTask.id) || movingDraft.current === draftTask.id}
          />
        )}
        {selectedTask && (
          <ModelOptions
            accessScope={selectionScope}
            transcriptReady={!!savedTranscript || !!activeLive}
            key={selectedTask.id}
            client={connectedClient}
            task={selectedTask}
            target={compactTarget()}
            terminalFocused={() => !!focusedTerminalId}
            liveStatus={activeLive?.session.status}
            disabled={
              draftTask?.id === selectedTask.id && (preparedDrafts.current.has(selectedTask.id) ||
                movingDraft.current === selectedTask.id)
            }
            onChange={connectedClient ? (patch) => changeModelSettings(connectedClient, selectedTask, patch) : undefined}
          >
          <Composer
            promptHandle={localPrompt}
            dictation={remoteSelected ? undefined : activeDictation}
            composerKeys={composerKeys}
            onFirstPromptResolved={openStartedTask}
            onSubmittedPrompt={recordLocalPrompt}
            draftOwner={desktopPreferencesOwner}
            revealLocalAttachments={daemonConfig.kind === 'unconfigured'}
            openPastedText={connectedClient ? (attachment, restoreFocus) => openPastedTextPanel(
              connectedClient,
              attachment,
              () => connectedClientRef.current === connectedClient &&
                selectedTaskRef.current?.id === selectedTask.id &&
                selectedTaskRef.current?.project_id === selectedTask.project_id &&
                !!selectedTaskRef.current?.incognito === !!selectedTask.incognito,
              restoreFocus,
            ) : undefined}
            pasteSubmitWords={draftTask?.id === selectedTask.id ? null : pasteSubmitWords}
            capturePasteAdvance={draftTask?.id === selectedTask.id ? undefined : capturePasteAdvance}
            sendBlocked={movingDraft.current === selectedTask.id}
            onSetIncognito={draftTask?.id === selectedTask.id ? (id, previous, next) => {
              const current = selectedTaskRef.current
              if (!connectedClient || connectedClientRef.current !== connectedClient || current?.id !== id ||
                  !!current.incognito !== previous || preparedDrafts.current.has(id)) return false
              setDraftTask((item) => item?.id === id && !!item.incognito === previous ? { ...item, incognito: next } : item)
              return true
            } : undefined}
            draftDirectory={{
              name: projectName(selectedTask.project_id) ?? 'No project',
              sessions: taskState?.sessions ?? [],
              canStart: projects.some((project) => project.id === selectedTask.project_id),
              open: async (id) => {
                if (!connectedClient || connectedClientRef.current !== connectedClient) return false
                if (!id) {
                  startDraft(selectedTask.project_id, true)
                  return true
                }
                return (await openTaskVisit(id)) === true
              },
            }}
            workspaceTarget={composerWorkspace(selectedTask, draftTask?.id === selectedTask.id)}
            allowAccountReset
            steerOldest={live.taskId === selectedTask.id && live.runtimeId && !live.supportsSteer
              ? undefined
              : turnId => followUps$.steerOldest(selectedTask.id, transcriptMessageIds, turnId)}
            usageLive={activeLive}
            savedTranscript={savedTranscript}
            counsel={chatRows.some(row => row.role === 'counsel' && row.sessionId === selectedTask.id)}
            chatIntro={!remoteSelected && chatIntro}
            employeeRoute={employeeRoute}
            clearChat={managedIds.has(selectedTask.id)
              ? (role, reset) => visitManagedChat(role, undefined, reset) : undefined}
            openSideChat={openSideChat}
            openCounsel={managedIds.has(selectedTask.id) && chatRows.some(row => row.role === 'counsel')
              ? () => visitManagedChat('counsel') : undefined}
            landCheckout={gitCwd ? JSON.stringify([daemonIdentity, gitCwd]) : undefined}
            landTurn={landCandidate(selectedTask, activeLive?.session, savedTranscript)}
            goalState={composerGoal(selectedTask, followUps.goals[selectedTask.id], activeLive?.session)}
            compact={compactTarget()}
            onLand={landFromComposer}
            onRename={async (title) => {
              if (draftTask?.id === selectedTask.id && !preparedDrafts.current.has(selectedTask.id)) {
                setDraftTasks((current) => {
                  const draft = current[selectedTask.id]
                  return draft ? { ...current, [draft.id]: renameDraft(draft, title) } : current
                })
                return
              }
              if (connectedClientRef.current !== connectedClient)
                throw new Error('The daemon connection changed.')
              await renameTask(selectedTask, title)
            }}
            client={connectedClient}
            enterSteers={desktopPreferences.enterSteers}
            escapeBlocked={Boolean(
              rushPage ||
              userInput ||
              permission ||
              daemonRequest ||
              imageViewerOpen ||
              projectPickerOpen ||
              commandPaletteOpen ||
              transcriptFindOpen,
            )}
            terminalFocused={terminals.some(
              (terminal) => terminal.id === focusedTerminalId && terminalIsVisible(terminal),
            )}
            key={selectedTask.id}
            task={selectedTask}
            focusRequest={
              composerFocus?.taskId === selectedTask.id ? composerFocus.sequence : undefined
            }
            onFocusHandled={(sequence) =>
              setComposerFocus((current) =>
                current?.taskId === selectedTask.id && current.sequence === sequence
                  ? null
                  : current,
              )
            }
            store={drafts$}
            draftProjectId={draftTask?.id === selectedTask.id ? draftTask.project_id : undefined}
            pick={async (current) => {
              if (!connectedClient) throw new Error('The daemon is disconnected.')
              const attachments = await pickMacAttachments(connectedClient, current)
              if (connectedClientRef.current !== connectedClient)
                throw new Error('The daemon connection changed. Attach the files again.')
              return attachments
            }}
            stop={async (task) => {
              if (!connectedClient) throw new Error('The daemon is disconnected.')
              const visit = navigationVersion.current
              const current = () => connectedClientRef.current === connectedClient &&
                selectedTaskRef.current?.id === task.id && navigationVersion.current === visit
              const work = live$.taskId === task.id && live$.runtimeId ? live$.work : null
              await stopOwnedTask(connectedClient, task.id, current, work)
              if (current()) refreshWorkspace.current?.()
            }}
            checkQueuedSave={(taskId, message, steerTurnId) =>
              followUps$.checkUncertainSave(taskId, message, steerTurnId)
            }
            send={async (task, text, attachments, steer, annotations, source) => {
              if (!connectedClient) throw new Error('The daemon is disconnected.')
              if (
                rewindRunning.current.has(task.id) ||
                !rewindFlowRef.current ||
                rewindFlowRef.current.pending(task.id)
              )
                throw new Error('Check the pending rewind before sending another message.')
              const folder = projectsById.get(task.project_id)
              if (folder && !isProjectlessPath(folder.path, taskState?.projectlessRoot))
                projectLocations.requireFolder(folder)
              if (source !== 'continue') annotations = commandPresentation(text, annotations, source)
              if (annotations) {
                const project = projects.find((entry) => entry.id === task.project_id) ??
                  await managedProject(connectedClient, task, () => connectedClientRef.current === connectedClient)
                if (!project) throw new Error('The task project is unavailable.')
                const root =
                  task.workspace?.kind === 'worktree' ? task.workspace.path : project.path
                annotations = await resolveAnnotatedCommand(
                  connectedClient,
                  task,
                  root,
                  text,
                  attachments,
                  annotations,
                )
              }
              if (draftTask?.id === task.id) {
                const checkDraft = () => {
                  if (connectedClientRef.current !== connectedClient || !connectedClient.connected)
                    throw new Error('The daemon connection changed.')
                  const current = localCatalog.current.draftTasks[task.id]
                  if (!current || movingDraft.current === task.id || current.project_id !== task.project_id ||
                      !!current.incognito !== !!task.incognito || !!current.auto_route !== !!task.auto_route || !sameSessionRuntimeOptions(current, task) ||
                      JSON.stringify(current.workspace ?? null) !== JSON.stringify(task.workspace ?? null))
                    throw new Error('The draft workspace changed. Check it before sending.')
                  if (!task.incognito) drafts$.checkFirstPrompt(task.project_id)
                }
                checkDraft()
                let prepared = preparedDrafts.current.get(task.id)
                const retry = !!prepared
                if (
                  prepared &&
                  (prepared.task.id !== task.id ||
                    prepared.text !== text.trim() ||
                    JSON.stringify(prepared.attachments) !== JSON.stringify(attachments) ||
                    JSON.stringify(prepared.annotations) !== JSON.stringify(annotations))
                )
                  throw new Error(
                    'The task has already been started with another message; open it to continue.',
                  )
                if (!prepared) {
                  const project = projects.find((entry) => entry.id === task.project_id)
                  if (!project) throw new Error('The task project is unavailable.')
                  const resolved = await resolveDraftEnvironment(connectedClient, task, selectionScope)
                  checkDraft()
                  if (resolved.auto_route && desktopPreferences.routing === 'disabled')
                    throw new Error('Automatic routing is disabled. Choose a model before sending.')
                  const routed = await routeDraft(
                    connectedClient, resolved, text, project.name, checkDraft,
                    resolved.auto_route ? readComposerPreferences(browserComposerPreferenceStorage(), desktopPreferencesOwner) : undefined,
                  )
                  checkDraft()
                  prepared = {
                    ...prepareNewTask(routed, text, attachments, annotations),
                    expectedProjectPath: project.path,
                    worktreeOptions: desktopPreferences.workspace,
                    saved: false,
                    uncertain: false,
                  }
                }
                if (prepared.uncertain)
                  throw new Error(
                    'The message may have been accepted. Open the task to check before sending again.',
                  )
                if (!prepared.saved) {
                  const attempt = prepared
                  await activateLocalDraft(connectedClient, attempt, retry, checkDraft, () => {
                    preparedDrafts.current.set(task.id, attempt)
                  })
                  prepared.saved = true
                  checkDraft()
                }
                try {
                  await sendPrompt(
                    connectedClient,
                    prepared.task,
                    text,
                    async () => {
                      if (selectedTaskRef.current?.id === task.id)
                        await live$.open(connectedClient, prepared!.task)
                    },
                    undefined,
                    prepared,
                    attachments,
                    false,
                    undefined,
                    annotations,
                    () => {
                      if (connectedClientRef.current !== connectedClient || !connectedClient.connected)
                        throw new Error('The daemon connection changed.')
                    },
                    task.incognito ? undefined : (ids) => drafts$.recordFirstPrompt(task.project_id, ids),
                  )
                } catch (cause) {
                  if (cause instanceof PromptDeliveryUncertainError || cause instanceof PreparedTaskChangedError) {
                    prepared.uncertain = true
                    setUncertainTaskIds((current) => new Set(current).add(task.id))
                    refreshWorkspace.current?.()
                  }
                  throw cause
                }
                setDraftTask((current) => (current?.id === task.id ? null : current))
                preparedDrafts.current.delete(task.id)
                if (prepared.task.route_decision && !task.incognito) {
                  defaults.remember(browserComposerPreferenceStorage(), desktopPreferencesOwner, prepared.task)
                  favorites.record(connectedClient, prepared.task)
                }
                refreshWorkspace.current?.()
                return task.incognito ? undefined : prepared.messageId
              }
              const checkTarget = () => {
                if (connectedClientRef.current !== connectedClient || !connectedClient.connected)
                  throw new Error('The daemon connection changed.')
                if (
                  !followUps$.allowsComposerSend(task.id, connectedClient) ||
                  rewindRunning.current.has(task.id) ||
                  !rewindFlowRef.current ||
                  rewindFlowRef.current.pending(task.id)
                )
                  throw new Error('Wait for task recovery before sending.')
              }
              checkTarget()
              let current = await loadComposerTarget(connectedClient, task, steer)
              checkTarget()
              if (annotations?.requestAgentRename) {
                await grantAgentRename(connectedClient, current)
                checkTarget()
                current = await loadComposerTarget(connectedClient, current, steer)
                checkTarget()
                if (!current.agent_rename_allowed) throw new Error('Rename permission changed.')
              }
              if (needsFollowUpQueue(current)) {
                if (source === 'continue') throw new Error('The task already resumed.')
                const id = steer
                  ? await followUps$.enqueueSteer(current, text, attachments, annotations)
                  : await followUps$.enqueue(current, text, attachments, annotations)
                return current.incognito ? undefined : id
              }
              const receipt = await sendLocalComposerPrompt(
                connectedClient,
                task,
                text,
                async () => {
                  if (selectedTaskRef.current?.id === task.id)
                    await live$.open(connectedClient, task)
                },
                attachments,
                annotations,
                checkTarget,
                drafts$.recordDirectPrompt,
                source === 'continue',
              )
              refreshWorkspace.current?.()
              if (selectedTaskRef.current?.id === task.id) void transcript$.retry(connectedClient)
              return receipt
            }}
          />
          </ModelOptions>
        )}
        </div>
      </TaskOrCommit>
      </FrameRateProvider>
      {taskPanel === 'chooser' && taskPanelAvailable && <SurfaceChooser />}
      {panelTabs.tabs.map(tab => tab.kind === 'browser' && (
        <BrowserPage key={tab.id} tab={tab} active={activeTab?.id === tab.id} rename={renameBrowserTab} />
      ))}
      {planVisible && activeTab.kind === 'plan' && activeTab.path === planPath && (
        <PlanPanel key={activeTab.id + ':' + planRefresh}
          source={{ desktop: connectedClient, owner: approval.client, session: approval.session, feedback: planAnnotations, request: planWireframeRequest }}
          document={planDocument} displayed={displayed} annotations={planAnnotations}
          path={activeTab.path} location={activeTab.location} openFile={openLinkedPlanFile} openTask={openDesktopTaskLink} />
      )}
      {planVisible && activeTab.kind === 'planFile' && activeTab.plan === planPath && approval.client && (
        <LinkedPlanPanel key={activeTab.id} client={approval.client}
          path={activeTab.path} location={activeTab.location} openFile={openLinkedPlanFile} openTask={openDesktopTaskLink} />
      )}
      {chatTab && panelClient && (!remoteSelected || chatTarget) && (
        <ModelCommandHost.Provider value={panelModelCommand}>
        <PanelChat terminalFocused={() => !!(remoteSelected ? remoteTerminalFocused.current : focusedTerminalId)}
          key={chatVisit ?? chatTab.visit} tab={chatTab} client={panelClient}
          checkout={{
            path: chatTask && moveProjectFor(chatTask, chatTarget ?? undefined)?.path,
            remote: !!chatTarget || daemonConfig.kind !== 'unconfigured',
            accent: desktopPreferences.workspace.accent,
          }}
          task={chatTask} route={bossEmployee ? routeForEmployee(chatTask, currentPanelChat, true) : undefined}
          notify={pushNotice}
          refresh={sideTab ? refreshSideChats : refreshManaged}
          promptHandle={panelPrompt}
          composerKeys={composerKeys}
          onSubmittedPrompt={chatTarget ? recordRemotePrompt : recordLocalPrompt}
          editDraft={change => {
            if (!sideTab || !currentPanelChat()) throw new Error('The side chat changed.')
            setPanelTabs(editSideDraft(sideTab, change))
          }}
          prepareSide={async (draft, text, check) => {
            const project = chatProjects?.find(row => row.id === draft.project_id)
            if (!project) throw new Error('The side chat project is unavailable.')
            if (draft.auto_route && desktopPreferences.routing === 'disabled')
              throw new Error('Automatic routing is disabled. Choose a model before sending.')
            const task = await routeDraft(panelClient, draft, text, project.name, check,
              draft.auto_route ? readComposerPreferences(browserComposerPreferenceStorage(), desktopPreferencesOwner) : undefined)
            return { task, projectPath: project.path }
          }}
          readyQueue={async id => chatTarget
            ? await remoteWorkspace?.catalogs.followUps.watchReady(chatTarget.hostId, chatTarget.identity, id) ?? null
            : followUps$}
          answers={chatTarget ? remoteWorkspace!.catalogs.selection.answersFor(chatTarget.identity) : inputDrafts.current}
          watchQueue={id => chatTarget
            ? remoteWorkspace?.catalogs.followUps.watch(chatTarget.hostId, chatTarget.identity, id) ?? null
            : followUps$}
          current={currentPanelChat} store={chatTarget ? remoteDraftStore(chatTarget.identity) : drafts$}
          draftOwner={chatTarget ? remoteDraftOwner(chatTarget.identity) : desktopPreferencesOwner}
          draftDirectory={{
            name: projectName(chatTask?.project_id ?? '', chatTarget?.hostId) ?? desktopText(desktopPreferences.locale, 'project.choose_project'),
            sessions: panelSessions, canStart: false, open: visitPanelTask,
          }}
          enterSteers={desktopPreferences.enterSteers}
          checkQueuedSave={async (id, message, turn) => {
            const queue = chatTarget
              ? await remoteWorkspace?.catalogs.followUps.watchReady(chatTarget.hostId, chatTarget.identity, id)
              : followUps$
            if (!currentPanelChat() || !queue) return false
            return queue.checkUncertainSave(id, message, turn)
          }}
          onRename={async title => {
            if (!chatTask || !currentPanelChat()) throw new Error('The conversation changed.')
            if (chatTarget && remoteWorkspace)
              await remoteWorkspace.catalogs.renameRemoteTask(remoteTaskVisit(chatTarget.hostId, chatTarget.identity, chatTask), title)
            else await renameTask(chatTask, title)
          }}
          onLand={landFromComposer}
          referencePath={checkout?.editor.cwd}
          onSentPaste={paste => {
            if (currentPanelChat())
              openPastedTextPanel(panelClient, paste, chatParentCurrent, focusPanelTask)
          }}
          onLinkPress={followPanelChatLink}
        />
        </ModelCommandHost.Provider>
      )}
      {chatFile && panelClient && chatTask && checkout?.key === chatFile.checkout && (
        <DesktopSidePanel aria-label="Files" className={gitPanelStyles.panel}>
          <SurfaceStrip />
          <GitFilePreview
            key={chatFile.id}
            client={panelClient}
            {...chatFile.editor}
            target={chatFile.file.target}
            projectName={projectName(chatTask.project_id, chatTarget?.hostId)}
            fileAnnotations={chatFile.editor.cwd === checkout.editor.cwd ? {
              store: chatTarget ? remoteDraftStore(chatTarget.identity) : drafts$,
              task: chatTask,
              current: currentChatPage,
            } : undefined}
            onOpen={target => {
              if (currentChatPage()) setPanelTabs(state =>
                openEmployeeDocument(state, panelScope, checkout.key, chatFile.editor, target))
            }}
            onClose={() => closeTab(chatFile)}
          />
        </DesktopSidePanel>
      )}
      {bossChat && bossPanels && goalsTab && (
        <BossGoalsPanel key={goalsTab.id} controls={bossPanels.tasks} visible={activeTab?.kind === 'bossGoals'}
          client={remoteSelected ? selectedChatHost?.client ?? null : connectedClient}
          roster={employeeRoster?.goals ?? null}
          tasks={remoteSelected ? liveGoalCatalog?.sessions ?? [] : taskState?.sessions ?? []}
          projects={goalProjects} remote={!!remoteSelected || daemonConfig.kind !== 'unconfigured'}
          visit={openManagedTask} />
      )}
      {bossChat && bossPanels && panelClient && (
        <BossResourcesPanel key={panelScope} controls={bossPanels.resources} visible={activeTab?.kind === 'bossResources'}
          client={panelClient} current={managedVisit} />
      )}
      {bossChat && bossPanels && commitsTab && (
        <BossCommitsPanel key={commitsTab.id} controls={bossPanels.commits} visible={activeTab?.kind === 'bossCommits'}
          local={connectedClient} currentLocal={currentSubmissionClient}
          currentCatalogs={currentSubmissionCatalogs} catalogs={remoteWorkspace?.catalogs}
          primaryRemote={daemonConfig.kind !== 'unconfigured'}
          review={row => setPanelTabs(state => openSubmittedDiff(state, panelScope, row))}
          sourceTask={({ owner, commit }) => {
            if (!commit.taskId || !owner.current()) return
            if (!owner.host) {
              if (taskState?.sessions.some(task => task.id === commit.taskId))
                void openTaskVisit(commit.taskId, undefined, undefined, 'inspect')
              return
            }
            const identity = remoteWorkspace?.catalogs.identityFor(owner.host)
            const task = remoteWorkspace?.catalogs.hosts[owner.host]?.catalog?.sessions.find(item => item.id === commit.taskId)
            if (identity && task) void openRemoteTask(remoteTaskVisit(owner.host, identity, task, 'inspect'))
          }}
        />
      )}
      {bossChat && activeTab?.kind === 'submittedDiff' && (
        <SubmittedDiffPanel key={activeTab.row.key} row={activeTab.row} primaryRemote={daemonConfig.kind !== 'unconfigured'} />
      )}
      {backgroundVisible && (
        <BackgroundPanel key={activeTab.id} taskId={panelTask?.id} runtimeId={activeTab.runtimeId}
          runtime={remoteSelected && remoteWorkspace ? remoteWorkspace.catalogs.selection.live : live$}
          expanded={activeTab.workId} expand={item => setPanelTabs(state => expandBackgroundTab(state, activeTab, item))} />
      )}
      {pullRequestVisible && (
        <TaskPullRequestPanel openRun={runLink(panelGithub)} key={activeTab.id} tab={activeTab}
          valid={() => remoteSelected
            ? !!remoteFinderVisit?.() && remoteWorkspace?.remotes.clientFor(remoteRow!.target.hostId) === panelClient
            : connectedClientRef.current === panelClient && selectedTaskRef.current?.id === panelTask?.id}
          startTask={(item, checks) => startGithubTask(item, checks, panelGithub)}
          fixTask={(item, repo, current) => fixGithubTask(item, repo, current, panelGithub)}
          client={activeTab.projectId === panelTask?.project_id && activeTab.cwd === pullProjectPath
            ? panelClient : null} />
      )}
      {!!pastedTextTabs.length && (
        <PastedTextPanel
          tabs={pastedTextTabs}
          active={pasteVisible ? activeTab.id : undefined}
          close={closeTab}
        />
      )}
      {!githubPageOpen && remoteSelected && remoteWorkspace && !selectedTerminalId && taskPanel && taskPanel !== 'chooser' &&
        !(allowFilePreview && remoteFileRequest?.standalone) && (
        <RemoteGitPanel
          checkoutHeader={checkoutHeader}
          projectName={projectName}
          key={JSON.stringify([taskPanel, activeTab?.id])}
          workspace={remoteWorkspace}
          onBackgroundWarning={reportGitWarning}
          rightPanel={rightPanelOpen(taskPanel)}
          initialFiles={taskPanel === 'files'}
          recoveryOnly={recoveryPanel(taskPanel)}
          reviewRequest={reviewRequest}
          onReviewConsumed={consumeReviewRequest}
          openFile={allowFilePreview ? remoteFileRequest : null}
          onFileOpenConsumed={(id) =>
            setRemoteFileRequest((current) => current?.id === id ? null : current)
          }
          onFocus={() => remoteFocus.current?.()}
          onClose={closeWorkspacePanel}
        />
      )}
      {!githubPageOpen && remoteSelected && !selectedTerminalId && taskPanel &&
        allowFilePreview && remoteFileRequest?.standalone && remoteFileRequest.current() && (
        <DesktopSidePanel aria-label="Files" className={gitPanelStyles.panel}>
          <SurfaceStrip />
          <GitFilePreview
            key={JSON.stringify([
              remoteFinderEditorOwner(remoteFileRequest.identity),
              remoteFileRequest.sessionId,
              remoteFileRequest.cwd,
              remoteFileRequest.privateTask,
            ])}
            client={remoteFileRequest.client}
            projectName={remoteFileRequest.cwd === remoteTaskFileScope?.cwd
              ? projectName(remoteFileRequest.draftProjectId ?? remoteRow?.task.project_id ?? '', remoteFileRequest.hostId)
              : undefined}
            cwd={remoteFileRequest.cwd}
            daemon={remoteFinderEditorOwner(remoteFileRequest.identity)}
            treeOwner={remoteFinderEditorOwner(remoteFileRequest.identity)}
            taskId={remoteFileRequest.sessionId}
            privateTask={remoteFileRequest.privateTask}
            target={remoteFileRequest.target}
            fileAnnotations={remoteFileRequest.draftProjectId ? {
              store: remoteDraftStore(remoteFileRequest.identity),
              task: {
                id: remoteFileRequest.sessionId,
                draftProjectId: remoteFileRequest.draftProjectId,
                incognito: remoteFileRequest.privateTask,
              },
              current: remoteFileRequest.current,
            } : undefined}
            onOpen={(target) => setRemoteFileRequest((current) =>
              current?.id === remoteFileRequest.id && current.current()
                ? { ...current, id: crypto.randomUUID(), target } : current,
            )}
            onClose={() => {
              setRemoteFileRequest(null)
              closeWorkspacePanel()
            }}
          />
        </DesktopSidePanel>
      )}
      <AppCloseDialog
        flushDrafts={async () => {
          sidebarScroll.current?.flush()
          await Promise.allSettled([drafts$.flushDirty(), flushRemoteDrafts(remoteWorkspace?.remotes)])
        }}
        managed={daemonConfig.kind === 'unconfigured'}
        tasks={taskState?.sessions ?? []}
        panes={terminals}
      />
      <TerminalCloseDialog
        targets={terminalToClose}
        unsaved={terminalClose?.files.length ?? 0}
        uncertain={terminalClose?.files.some(file => file.state.uncertain)}
        title={closingTerminal?.customTitle || closingTerminal?.title}
        running={terminals.some(item => terminalToClose?.includes(item.id) && item.shell.running)}
        cancel={() => {
          setTerminalClose(null)
          if (terminalToClose && reviewTerminalFile(terminalToClose)) return
          const pane = terminalCancelFocus(terminalToClose, terminalCloseOrigin.current, (id) =>
            terminals.some(item => item.id === id && terminalIsVisible(item)),
          )
          if (pane) {
            setPaneFocus(pane)
            setTerminalFocusRequest(current => current + 1)
          } else if (remoteSelected) remoteFocus.current?.()
          else if (selectedTask) setComposerFocus(current => ({
            taskId: selectedTask.id, sequence: (current?.sequence ?? 0) + 1,
          }))
        }}
        confirm={() => { if (terminalClose) closeTerminal(terminalClose.ids, terminalClose.files) }}
      />
      {!githubPageOpen && !projectFile && bossWorkspace && bossDocument && connectedClient && (
        <DesktopSidePanel aria-label="Files" className={gitPanelStyles.panel}>
          <SurfaceStrip />
          <GitFilePreview
            key={activeTab?.id}
            client={connectedClient}
            {...bossWorkspace.editor}
            target={bossDocument}
            onOpen={target => setPanelTabs(state => openBossFile(state, panelScope, bossWorkspace.owner, target))}
            onClose={closeWorkspacePanel}
          />
        </DesktopSidePanel>
      )}
      {terminalPanel && terminalFiles && ambientGit?.pane && (
        <GitPanel
          checkoutHeader={checkoutHeader}
          key={JSON.stringify([terminalPanel.daemon, terminalPanel.cwd, terminalPanel.visit.root, ambientGit.scope, privateTerminal])}
          client={terminalPanel.visit.client}
          cwd={terminalPanel.cwd}
          daemon={terminalPanel.daemon}
          base={null}
          task={null}
          terminal={{
            pane: ambientGit.pane,
            privateTask: terminalFiles.privateTask,
            draft: terminalPanel.draft,
            verifyRoot: terminalPanel.verifyRoot,
            recovered: terminalPanel.recovered,
            onRecovered: refreshTerminalGit,
            refreshRoot: terminalPanel.visit.refreshRoot,
          }}
          checkoutCurrent={() => terminalPanel.visit.current() && ambientGitRef.current === ambientGit.scope &&
            (ambientHost ? terminalHosts.client(ambientHost) : connectedClientRef.current) === terminalPanel.visit.client &&
            readAmbientProject() === terminalPanel.project && (!terminalPanel.project || ambientOwner.current())}
          editorOwner={terminalFiles.daemon}
          treeOwner={terminalFiles.daemon}
          treeScope={ambientHost ? ambientHost.transport : selectionScope}
          remoteRecoveryScope={ambientHost
            ? terminalPanel.project === terminalPanel.daemon ? ambientOwnerScope ?? undefined : standaloneGit
            : undefined}
          rightPanel={false}
          onBackgroundWarning={reportGitWarning}
          onWorkspaceChanged={() => {
            if (ambientHost) void remoteWorkspace?.remotes.connect(ambientHost.hostId).catch(() => {})
            else refreshWorkspace.current?.()
          }}
          onClose={() => {
            setMode(null)
            focusStandaloneTerminal()
          }}
        />
      )}
      {!githubPageOpen && !projectFile && !bossDocument && !standaloneFileCwd && !selectedTerminalId && taskPanel && taskPanel !== 'chooser' && gitCwd && connectedClient && selectedTask && (
        <GitPanel
          checkoutHeader={checkoutHeader}
          key={JSON.stringify([daemonIdentity, localReview?.key ?? [selectedTask.id, gitCwd], taskPanel, activeTab?.id])}
          checkoutRevision={localReview?.key ?? null}
          checkoutCurrent={destination => {
            const task = selectedTaskRef.current
            return connectedClientRef.current === connectedClient && !!task && !!localReview &&
              localReview.matches(task, projectsRef.current.get(task.project_id)?.path ?? null, destination)
          }}
          onBackgroundWarning={reportGitWarning}
          rightPanel={rightPanelOpen(taskPanel)}
          initialFiles={taskPanel === 'files'}
          recoveryOnly={recoveryPanel(taskPanel)}
          reviewRequest={reviewRequest}
          onReviewConsumed={consumeReviewRequest}
          projectName={projectName(selectedTask.project_id)}
          client={connectedClient}
          cwd={gitCwd}
          base={gitBase}
          daemon={daemonIdentity}
          treeScope={selectionScope}
          treeOwner={daemonIdentity}
          task={selectedTask}
          fileAnnotations={{
            store: drafts$,
            task: {
              id: selectedTask.id,
              incognito: selectedTask.incognito,
              draftProjectId: draftTask?.id === selectedTask.id ? draftTask.project_id : undefined,
            },
            current: () => connectedClientRef.current === connectedClient &&
              selectedTaskRef.current?.id === selectedTask.id &&
              !!selectedTaskRef.current.incognito === !!selectedTask.incognito,
          }}
          openFile={
            allowFilePreview && fileToOpen?.plannedBase === undefined &&
            fileToOpen?.taskId === selectedTask.id &&
            fileToOpen.cwd === gitCwd &&
            fileToOpen.daemon === daemonIdentity
              ? fileToOpen
              : null
          }
          onFileOpenConsumed={() => {
            setFileToOpen((current) => (current?.id === fileToOpen?.id ? null : current))
          }}
          onWorkspaceChanged={() => {
            refreshWorkspace.current?.()
            if (selectedTaskRef.current?.id === selectedTask.id)
              void transcript$.retry(connectedClient)
          }}
          onResolveConflict={async (prompt, _destination, recheck) => {
            if (selectedTaskRef.current?.id !== selectedTask.id)
              throw new Error('The selected task changed.')
            await saveResolutionDraft(drafts$, selectedTask, prompt, recheck)
            if (selectedTaskRef.current?.id !== selectedTask.id ||
                connectedClientRef.current !== connectedClient) return
            setComposerFocus((current) => ({
              taskId: selectedTask.id,
              sequence: (current?.sequence ?? 0) + 1,
            }))
          }}
          onClose={closeWorkspacePanel}
        />
      )}
      {!githubPageOpen && !projectFile && !selectedTerminalId &&
        taskPanel &&
        standaloneFileCwd &&
        connectedClient &&
        selectedTask &&
        fileToOpen && (
          <DesktopSidePanel aria-label="Git" className={gitPanelStyles.panel}>
            <SurfaceStrip />
            <GitFilePreview
              client={connectedClient}
              projectName={standaloneFileCwd === gitCwd || !fileToOpen.standalone ? projectName(selectedTask.project_id) : undefined}
              cwd={standaloneFileCwd}
              daemon={daemonIdentity}
              taskId={selectedTask.id}
              treeScope={fileToOpen.standalone ? null : selectionScope}
              treeOwner={daemonIdentity}
              privateTask={!!selectedTask.incognito}
              target={fileToOpen.target}
              onOpen={(target) =>
                setFileToOpen((current) =>
                  current?.id === fileToOpen.id
                    ? { ...current, id: crypto.randomUUID(), target }
                    : current,
                )
              }
              onClose={() => {
                setFileToOpen(null)
                closeWorkspacePanel()
              }}
            />
          </DesktopSidePanel>
        )}
      </SurfaceActions.Provider>
      </PlanApprovalContext.Provider>
      </ProjectMenuContext.Provider>
      {pageSwitcher.overlay}
      {draftSwitcher.overlay}
      <TaskSwitcher
        terminalSwitch={terminalSwitch}
        scope={desktopSelectionReady && connectedClient && taskState ? selectionScope : null}
        location={JSON.stringify([pageScope, ...batch.ids])}
        current={selectedTerminalId ? null : remoteSelected
          ? switchRemotes.selectionKeys.get(remoteSelected) ?? null : viewedTask?.id ?? null}
        tasks={switchTasks}
        legacy={daemonConfig.kind === 'unconfigured' ? readMacDesktopState : undefined}
        blocked={!!(daemonSettings || imageViewerOpen || terminalToClose || projectPickerOpen)}
        terminalFocused={() => !!(selectedTerminalId || focusedTerminalId || remoteTerminalFocused.current)}
        mode={commandPaletteOpen ? 'cycle' : fileFinderOpen || remoteFinderOpen || finderProjectPickerOpen
          ? 'sidebar' : 'workspace'}
        navigate={navigateWorkspace}
        dormant={isDormant}
        project={task => {
          const target = switchRemotes.targets.get(task.id)
          if (target) {
            const name = switchRemotes.names.get(task.project_id)
            return name == null ? undefined : projectName(target.projectId, target.hostId) ?? name
          }
          const project = projectsById.get(task.project_id)
          return project && !isProjectlessPath(project.path, taskState?.projectlessRoot) ? localProjectLabel(project) : undefined
        }}
        unread={task => {
          const target = switchRemotes.targets.get(task.id)
          if (!target) return hasUnseenReply(task, unseen$.watermarks)
          const replies = remoteWorkspace?.catalogs.repliesFor(target.identity)
          return !!replies && hasUnseenReply({ ...task, id: target.sessionId }, replies.watermarks)
        }}
        open={ids => {
          switchTargets.current.clear()
          for (const id of ids) {
            const target = switchRemotes.targets.get(id)
            if (target) switchTargets.current.set(id, target)
          }
          draftSwitcher.cancel()
          setCommandPaletteOpen(false)
          setFinderProjectPickerOpen(false)
          setFileFinderOpen(false)
          setRemoteFinderOpen(false)
        }}
        select={id => {
          if (!connectedClient?.connected || connectedClientRef.current !== connectedClient) return
          const original = switchTargets.current.get(id)
          const latest = switchRemotes.targets.get(id)
          if (original || latest) {
            const target = original && currentSwitchTarget(original, latest, remoteWorkspace?.catalogs)
            if (!target) return
            setFocusedProjectId(null)
            setDaemonSettings(null)
            selectRemoteTask(target)
            return
          }
          navigationVersion.current++
          setDaemonSettings(null)
          if (focusedProject && !taskState?.sessions.some(task => task.id === id && inFocusedProject(task)))
            setFocusedProjectId(null)
          setSelectedTaskId(id)
        }}
        error={setWorkspaceError}
      />
      {finderProjectPickerOpen && connectedClient && (
        <FinderProjectSwitcher
          key={finderProjectPickerOpen}
          history={finderProjectPickerOpen === 'task' ? undefined : draftSwitcher.history.current}
          purpose={finderProjectPickerOpen === 'task' && taskPickerIncognito ? 'incognito' : finderProjectPickerOpen}
          projects={finderProjectPickerOpen === 'task' ? taskProjects : finderProjects}
          error={finderProjectError}
          connecting={finderProjectConnecting}
          onBrowse={finderProjectPickerOpen === 'task' ? () => {
            setFinderProjectPickerOpen(false)
            openProjectPicker(taskPickerIncognito ? 'incognito' : 'task')
          } : undefined}
          onClose={() => {
            finderProjectRequest.current++
            setFinderProjectConnecting(false)
            setFinderProjectPickerOpen(false)
            const previous = fileFinderPreviousFocus.current
            if (previous) previous.focus()
            else if (finderProjectPickerOpen === 'terminal' && selectedTaskId)
              setComposerFocus((current) => ({
                taskId: selectedTaskId, sequence: (current?.sequence ?? 0) + 1,
              }))
          }}
          onSelect={async (project) => {
            if (connectedClientRef.current !== connectedClient || finderProjectConnecting) return
            if (!currentDestination(project, finderProjectPickerOpen === 'task' ? taskProjects : finderProjects)) {
              setFinderProjectError('The project changed. Reopen the picker.')
              return
            }
            if (project.taskTarget === 'projectless') {
              setFinderProjectPickerOpen(false)
              await startProjectless(true, undefined, taskPickerIncognito)
              return
            }
            if (project.taskTarget === 'directory') {
              const request = ++finderProjectRequest.current
              setFinderProjectConnecting(true)
              setFinderProjectError(null)
              const active = () => finderProjectRequest.current === request &&
                connectedClientRef.current === connectedClient && connectedClient.connected
              try {
                const registered = await addProject(connectedClient, project.path, true, active)
                if (!active()) return
                setTaskState((current) => current && !current.projects.some((item) => item.id === registered.id)
                  ? { ...current, projects: [...current.projects, registered] } : current)
                startDraft(registered.id, true, { incognito: taskPickerIncognito })
                refreshWorkspace.current?.()
              } catch {
                if (active()) setFinderProjectError('Could not start a draft in this folder.')
              } finally {
                if (finderProjectRequest.current === request) setFinderProjectConnecting(false)
              }
              return
            }
            if (finderProjectPickerOpen === 'task' && project.owner.kind === 'local') {
              startDraft(project.id, true, { incognito: taskPickerIncognito })
              setFinderProjectPickerOpen(false)
              return
            }
            if (finderProjectPickerOpen === 'terminal' && project.owner.kind === 'local') {
              if (!connectedClient.connected) return
              setFinderProjectPickerOpen(false)
              createTerminal(project.path, undefined, true)
              return
            }
            const request = ++finderProjectRequest.current
            setFinderProjectConnecting(true)
            setFinderProjectError(null)
            let ownerClient: WakuClient
            let hostIdentity: object | undefined
            try {
              if (project.owner.kind === 'local') ownerClient = connectedClient
              else {
                const catalogs = workspaceCatalogs.current
                if (!catalogs || !project.hostIdentity || catalogs.identityFor(project.owner.hostId) !== project.hostIdentity)
                  throw new Error('The remote host is unavailable.')
                const result = await catalogs.connectRemoteProject(project.owner.hostId, project.id, project.path)
                ownerClient = result.client
                hostIdentity = result.identity
              }
              if (!ownerClient?.connected) throw new Error('The remote daemon is disconnected.')
              if (finderProjectRequest.current !== request || connectedClientRef.current !== connectedClient) return
              if (finderProjectPickerOpen === 'terminal' && project.owner.kind === 'remote') {
                const hostId = project.owner.hostId
                const transport = hostIdentity && await remoteWorkspace?.remotes.terminalScopeFor(hostId, hostIdentity)
                if (finderProjectRequest.current !== request || connectedClientRef.current !== connectedClient) return
                if (!transport || !remoteWorkspace ||
                    remoteWorkspace.remotes.identityFor(hostId) !== hostIdentity ||
                    remoteWorkspace.remotes.clientFor(hostId) !== ownerClient || !ownerClient.connected ||
                    !remoteWorkspace.remotes.state.hosts[hostId]?.catalog?.projects.some(
                      row => row.id === project.id && row.path === project.path && !row.temporary && row.kind !== 'friends',
                    )) throw new Error('The remote project changed.')
                const remote = { hostId, transport }
                terminalHosts.refresh(remoteWorkspace.remotes, Object.keys(remoteWorkspace.remotes.state.hosts))
                if (!terminalHosts.queue(remote).isDurable()) {
                  setFinderProjectError('Terminal close recovery is unavailable.')
                  return
                }
                createTerminal(project.path, undefined, true, { remote })
                setFinderProjectPickerOpen(false)
                return
              }
              if (finderProjectPickerOpen === 'task' && project.owner.kind === 'remote') {
                if (!hostIdentity || !startRemoteProjectDraft(project.owner.hostId, hostIdentity, project.id, {
                  incognito: taskPickerIncognito,
                }))
                  throw new Error('Could not start a draft in the remote project.')
                setFinderProjectPickerOpen(false)
                return
              }
              setFinderProject({
                id: project.id,
                path: project.path,
                owner: project.owner,
                client: ownerClient,
                hostIdentity,
                scope: project.owner.kind === 'remote'
                  ? remoteFinderScope(hostIdentity!, project.owner.hostId)
                  : daemonIdentity,
              })
              setProjectFile(null)
              setFinderProjectPickerOpen(false)
              setFileFinderOpen('workspace')
            } catch {
              if (finderProjectRequest.current === request)
                setFinderProjectError('Could not connect to the remote project.')
            } finally {
              if (finderProjectRequest.current === request) setFinderProjectConnecting(false)
            }
          }}
        />
      )}
      {!githubPageOpen && projectFile && previewOwner && (
          <DesktopSidePanel aria-label="Files" className={gitPanelStyles.panel}>
            <GitFilePreview
              key={JSON.stringify([previewOwner.scope, projectFile.projectId, projectFile.cwd])}
              client={previewOwner.client}
              projectName={!projectFile.terminal && finderProject
                ? projectName(finderProject.id, finderProject.owner.kind === 'remote' ? finderProject.owner.hostId : undefined)
                : undefined}
              cwd={projectFile.cwd}
              daemon={previewOwner.scope}
              taskId={previewOwner.taskId}
              treeScope={previewOwner.treeScope}
              treeOwner={previewOwner.scope}
              privateTask={previewOwner.privateTask}
              target={projectFile.target}
              onOpen={(target) => setProjectFile((current) =>
                current?.id === projectFile.id ? { ...current, id: crypto.randomUUID(), target } : current,
              )}
              onClose={() => setProjectFile(null)}
            />
          </DesktopSidePanel>
        )}
      {fileFinderOpen === 'terminal' && selectedTerminalId && terminalRoot && terminalFinderClient?.connected && (
        <FileFinder
          key={terminalRoot.scope}
          client={terminalFinderClient}
          root={terminalRoot.path}
          task={null}
          previousFocus={fileFinderPreviousFocus.current}
          canRestoreFocus={() => !!currentTerminalFinder()}
          onClose={closeTerminalFinder}
          onSelect={(target, repository) => {
            if (!currentTerminalFinder()) return
            const privateTask = !terminalHistoryAllowed(terminalRoot.owner, [
              ...(terminalHistoryOwners.current.taskState?.sessions ?? []),
              ...Object.values(terminalHistoryOwners.current.draftTasks),
            ])
            const editor = terminalFileScope(terminalRoot.pane, terminalHost, daemonIdentity,
              terminalRoot.path, privateTask, { target, repository })
            workspaceTreeState(editor.daemon, editor.taskId, editor.cwd).setVisible(false)
            setProjectFile({
              id: crypto.randomUUID(), projectId: editor.taskId, cwd: editor.cwd, target,
              terminal: { anchor: selectedTerminalId, pane: terminalRoot.pane, client: terminalFinderClient, privateTask, remote: terminalHost },
            })
            setFileFinderOpen(false)
          }}
        />
      )}
      {(workspaceFinderCurrent || bossFinderCurrent) && !selectedTerminalId && (selectedTask || finderProject) && finderCwd && finderClient &&
        (finderProject ? finderProjectConnected() : phase === 'connected') && (
        <FileFinder
          key={JSON.stringify([daemonIdentity, finderProject?.id ?? selectedTask?.id, finderScope])}
          client={finderClient}
          root={finderCwd}
          baseRef={finderBase}
          task={finderProject ? null : selectedTask ?? null}
          previousFocus={fileFinderPreviousFocus.current}
          canRestoreFocus={() =>
            (finderProject ? finderProjectConnected() :
              selectedTaskRef.current?.id === selectedTask?.id && connectedClientRef.current === finderClient) &&
            finderScopeRef.current === finderScope
          }
          onClose={() => setFileFinderOpen(false)}
          onSelect={(target) => {
            if (
              (finderProject ? !finderProjectConnected() :
                selectedTaskRef.current?.id !== selectedTask?.id || connectedClientRef.current !== finderClient) ||
              finderScopeRef.current !== finderScope
            )
              return
            if (finderProject) {
              workspaceTreeState(finderProject.scope, 'project:' + finderProject.id, finderCwd).setVisible(false)
              setProjectFile({ id: crypto.randomUUID(), projectId: finderProject.id, cwd: finderCwd, target })
              setFileFinderOpen(false)
              return
            }
            if (!selectedTask) return
            if (bossFinderCurrent && bossWorkspace) {
              setPanelTabs(state => openBossFile(state, panelScope, bossWorkspace.owner, target))
              setMode(undefined)
              setFileFinderOpen(false)
              return
            }
            setFileToOpen({
              id: crypto.randomUUID(),
              taskId: selectedTask.id,
              cwd: finderCwd,
              daemon: daemonIdentity,
              target,
              finder: true,
              plannedBase: finderBase,
            })
            setSelectedTerminalId(null)
            openFilesPanel('task:' + selectedTask.id, finderBase === undefined && finderCwd === gitCwd ? 'finder' : undefined)
            setFileFinderOpen(false)
          }}
        />
      )}
      {remoteFinderOpen && (remoteRow || activeRemoteDraft) && remoteWorkspace && remoteTaskFileScope && remoteFinderClient &&
        remoteFinderCurrentVisit() && (
        <FileFinder
          key={JSON.stringify([remoteSelected, remoteTaskFileScope.key])}
          client={remoteFinderClient}
          root={remoteTaskFileScope.cwd}
          baseRef={remoteTaskFileScope.baseRef}
          task={(remoteRow?.task ?? activeRemoteDraft?.task) as AgentSession}
          previousFocus={fileFinderPreviousFocus.current}
          canRestoreFocus={remoteFinderCurrentVisit}
          onClose={() => setRemoteFinderOpen(false)}
          onSelect={(target) => openRemoteWorkspaceFile(target, undefined, true)}
        />
      )}
      {daemonSettings && workspaceCatalogs.current && (
        <WatchActions.Provider value={{ targets: watching?.targets ?? [], open: openWatch }}>
        <DaemonSettingsPage
          historyMove={settingsMove}
          bossHost={{
            client: remoteSelected ? settingsChatHost?.client ?? null : connectedClient,
            style: (remoteSelected ? settingsChatHost?.rows : chatRows)?.find(row => row.role === 'boss')?.identity?.avatarStyle,
            refresh: (remoteSelected ? settingsChatHost?.chats : chats)?.refresh,
          }}
          archive={{ sources: archivedSources, working: archive.working, projectName, change: changeArchived }}
          previewTaskId={remoteSelected ? undefined : viewedTask?.id}
          projects={projects}
          gitContext={{
            githubBrowser: desktopPreferences.githubBrowser,
            selected: focusedProjectId ?? (remoteSelected ? undefined : viewedTask?.project_id),
            projects: allOrdinaryProjects.filter(project => project.kind !== 'friends'),
            tasks: taskState?.sessions ?? [],
            daemon: daemonIdentity,
            preferences: desktopPreferences.workspace,
            current: (client, id, path) => connectedClientRef.current === client &&
              projectsRef.current.get(id)?.path === path,
            start: (id, draft) => {
              startDraft(id, true, draft)
              if (focusedProjectId !== id) setFocusedProjectId(null)
              setDaemonSettings(null)
            },
            notify: pushNotice,
          }}
          dictation={dictation}
          voiceBriefing={desktopPreferences.voiceBriefing}
          changeVoiceBriefing={next => {
            try {
              localStorage.setItem(voicePreferenceKey(desktopPreferencesOwner), JSON.stringify(next))
              setDesktopPreferences(current => ({ ...current, voiceBriefing: next }))
              return true
            } catch {
              return false
            }
          }}
          dictationPreferences={daemonConfig.kind === 'unconfigured' ? desktopPreferences : null}
          changeDictation={(field, enabled) => {
            try {
              localStorage.setItem('one.' + field + '.' + desktopPreferencesOwner, enabled ? '1' : '0')
              setDesktopPreferences(current => ({ ...current, [field]: enabled }))
              return true
            } catch {
              return false
            }
          }}
          automationsEnabled={desktopPreferences.automationsEnabled}
          changeAutomations={enabled => {
            try {
              localStorage.setItem(automationsPreferenceKey(desktopPreferencesOwner), enabled ? '1' : '0')
            } catch {
              return false
            }
            if (!enabled && githubPage === 'automations') {
              githubReturnFocus.current = null
              setGithubPage(null)
            }
            setDesktopPreferences(current => ({ ...current, automationsEnabled: enabled }))
            return true
          }}
          friendsEnabled={desktopPreferences.friendsEnabled}
          changeFriends={(enabled) => {
            try {
              localStorage.setItem(friendPreferenceKey(desktopPreferencesOwner), enabled ? '1' : '0')
            } catch {
              return false
            }
            setDesktopPreferences((current) => ({ ...current, friendsEnabled: enabled }))
            return true
          }}
          displayPreferences={desktopPreferences}
          changeDisplayPreference={changeDisplayPreference}
          workspacePreferences={desktopPreferences.workspace}
          selectedProvider={selectedTask?.provider}
          providerTerminals={providerTerminals}
          onDisabled={disabled => {
            if (connectedClientRef.current !== connectedClient) return
            moveDisabledDefault(browserComposerPreferenceStorage(), desktopPreferencesOwner, disabled)
            setDraftTasks(rows => moveDisabledDrafts(rows, disabled,
              id => preparedDrafts.current.has(id) || uncertainTaskIds.has(id)))
          }}
          preferencesOwner={desktopPreferencesOwner}
          notificationPreferences={desktopPreferences}
          changeNotificationPreference={changeNotificationPreference}
          changeWorkspacePreference={changeWorkspacePreference}
          gitPreferences={desktopPreferences}
          changeGitPreference={changeGitPreference}
          client={connectedClient}
          listener={managedListener}
          exposure={exposure}
          external={daemonConfig.kind === 'external'}
          resolveAlert={resolveFriendAlert}
          initial={daemonSettings}
          rememberPage={rememberSettingsPage}
          leave={history => {
            setSettingsReturn(history)
            setDaemonSettings(null)
          }}
          routingMode={desktopPreferences.routing}
          changeRoutingMode={(mode) => {
            if (!defaults.setMode(browserComposerPreferenceStorage(), mode)) return false
            setDesktopPreferences((current) => ({ ...current, routing: mode }))
            if (mode === 'disabled') {
              setDraftTasks((tasks) => Object.fromEntries(Object.entries(tasks).map(([id, task]) =>
                [id, task.auto_route ? { ...task, auto_route: false } : task],
              )))
            }
            return true
          }}
          localFiles={daemonConfig.kind === 'unconfigured'}
          openFriendChat={async (id) => {
            if (connectedClientRef.current !== connectedClient) return false
            if (await openTaskVisit(id) !== true) return false
            setDaemonSettings(null)
            return true
          }}
          catalogs={workspaceCatalogs.current}
          close={() => setDaemonSettings(null)}
        />
        </WatchActions.Provider>
      )}
      <SshPrompt />
      {archive.warning && (
        <ArchiveDialog
          key={archive.warning.task.id}
          warning={archive.warning}
          localClient={daemonConfig.kind === 'unconfigured' ? connectedClient : null}
          respond={archive.respond}
        />
      )}
      {!voiceOffer && serverVisible && server && (
        <TaskToast
          key={JSON.stringify(server)}
          message={desktopText(desktopPreferences.locale, 'terminal.localhost_detected', { url: server.url })}
          action={{
            label: [desktopText(desktopPreferences.locale, 'terminal.localhost_open'), openHint].filter(Boolean).join(' '),
            tooltip: tabHint && desktopText(desktopPreferences.locale, 'terminal.localhost_open_in_tab', { keys: tabHint }),
            run: () => openServer(),
          }}
          onDismiss={dismissServer}
        />
      )}
      {archive.failure && (
        <TaskToast message={archive.failure} error onDismiss={archive.dismissFailure} />
      )}
      {!archive.failure && archive.preparing && (
        <TaskToast message={desktopText(desktopPreferences.locale, 'session.archive_preparing')} pending="inspection" />
      )}
      {!archive.failure && !archive.preparing && recoveryWarnings.length > 0 && (
        <TaskToast
          message={recoveryWarnings[0]!.message}
          error
          persistent
          onDismiss={() => {
            try {
              recoveryWarnings[0]?.dismiss?.()
              setRecoveryWarnings((warnings) => warnings.slice(1))
            } catch {
              /* Keep the warning if its recovery record could not be cleared. */
            }
          }}
        />
      )}
      {panelClient && panelTask && pullProjectPath && !selectedTerminalId && !githubPageOpen && !projectFile && (
        <TaskWorkspaceRecovery key={JSON.stringify([chatDaemon, panelTask.id, pullProjectPath])}
          client={panelClient} task={panelTask as AgentSession} project={pullProjectPath}
          current={chatParentCurrent} refresh={refreshSideChats} notify={pushNotice} />
      )}
      {!archive.failure && !archive.preparing && !recoveryWarnings.length && voiceOffer && (
        <TaskToast
          persistent
          message={desktopText(desktopPreferences.locale, 'boss.voice_waiting')}
          action={{ label: desktopText(desktopPreferences.locale, 'boss.voice_play'), run: voiceOffer.accept }}
          onDismiss={dismissVoice}
        />
      )}
      {!voiceOffer && !archive.failure && !archive.preparing && !recoveryWarnings.length && taskToastVisible && (
        <TaskToast
          key={taskToast.version}
          message={taskToast.message}
          pending={!!taskToast.runId}
          preview={taskToast.preview}
          error={!!taskToast.locate || !!taskToast.failedId}
          action={taskToast.archive && archive.undo ? {
            label: desktopText(desktopPreferences.locale, 'common.undo'),
            run: () => void undoArchive('toast'),
          } : restored ? {
            label: [desktopText(desktopPreferences.locale, 'session.view_now'), restoreHint].filter(Boolean).join(' '),
            run: viewRestoredTask,
          } : taskToast.issue ? {
            label: desktopText(desktopPreferences.locale, 'issue.view'),
            run: () => { if (taskToast.issue) viewCreatedIssue(taskToast.issue) },
          } : taskToast.locate && {
            label: desktopText(desktopPreferences.locale, 'project.locate'),
            run: () => { if (taskToast.locate) void projectLocations.locate(taskToast.locate) },
          }}
          onDismiss={() => setTaskToast({ message: '', version: taskToast.version, archive: false })}
        />
      )}
      {promptTemplateBody !== null && (
        <PromptTemplateDialog
          body={promptTemplateBody}
          close={() => setPromptTemplateBody(null)}
          saved={(name) => {
            setPromptTemplateBody(null)
            setTaskToast(({ version }) => ({
              version: version + 1, message: `Saved /${name}`, archive: false,
            }))
          }}
        />
      )}
      {pushRecovery && (
        <BasePushDialog
          failure={pushRecovery.failure}
          notify={pushNotice}
          dismiss={() => setPushRecovery(null)}
          retry={() => void retryPush(pushRecovery)}
        />
      )}
      {syncConflict && (
        <PickerConflictDialog
          key={syncConflict.record}
          recovery={syncConflict}
          change={(next) => setSyncConflict((current) => current === syncConflict ? next : current)}
          prepare={(prompt, current, recheck) => prepareSyncDraft(syncConflict, prompt, current, recheck)}
          notify={(message) =>
            setTaskToast(({ version }) => ({ message, version: version + 1, archive: false }))}
        />
      )}
      {typeof paletteMode === 'object' ? (
        <GitCommitDialog context={paletteMode} onClose={() => setCommandPaletteOpen(false)} />
      ) : commandPaletteOpen && (
        <CommandPalette
          employeeDays={localRoster.employeeSearchDays}
          employees={localRoster.members}
          inspectEmployee={(taskId, messageId) => {
            if (!taskState?.sessions.some(task => task.id === taskId)) {
              pushNotice(desktopText(desktopPreferences.locale, 'boss.history_source_missing'))
              return
            }
            void openTaskVisit(taskId, messageId, undefined, 'inspect')
          }}
          rush={remoteRow && !projectFile && !githubPageOpen
            ? remoteRushFor(remoteRow.task as AgentSession, remoteRow.target, remoteRow.status)
            : viewedTask && !remoteSelected && !projectFile && !githubPageOpen && !managedIds.has(viewedTask.id)
            ? { enabled: rushed.has(viewedTask.id), toggle: () => toggleRush(viewedTask) }
            : undefined}
          identifiers={(() => {
            if (!panelTask || selectedTerminalId || projectFile || githubPageOpen || (!remoteSelected && !viewedTask)) return
            const runtime = remoteSelected ? remoteWorkspace?.catalogs.selection.live : live
            const current = runtime?.taskId === panelTask.id ? runtime.live?.session : null
            return taskIdentifiers((current ?? panelTask) as AgentSession)
          })()}
          modelCommand={!selectedTerminalId && !githubPageOpen && !projectFile && !showWatch && !rushPage
            ? activeModelCommand() : null}
          onChooseModel={() => requestComposerCommand('modelPicker')}
          onToggleUsage={!selectedTerminalId && !githubPageOpen && !projectFile &&
            !showWatch && !rushPage && (remoteSelected ? remoteRow && !remoteRow.status : viewedTask)
            ? () => requestComposerCommand('usage') : undefined}
          onCopyIdentifier={item => {
            void copyIdentifier(item.value).then(ok => pushNotice(ok
              ? desktopText(desktopPreferences.locale, item.copied) : 'Could not copy to clipboard.'))
          }}
          startSync={paletteMode === 'sync'}
          sync={{
            home: daemonConfig.kind === 'external' ? null : localHomePath.current,
            selectedProject: remoteRow
              ? JSON.stringify([remoteRow.target.hostId, remoteRow.target.projectId])
              : viewedTask?.project_id,
            projects: syncProjects(
              allOrdinaryProjects.filter((project) => project.kind !== 'friends'),
              daemonIdentity,
              connectedClient,
              (id, path) => connectedClientRef.current === connectedClient &&
                projectsRef.current.get(id)?.path === path,
              projectName,
              remoteWorkspace?.catalogs,
              async (host, identity) => remoteWorkspace?.remotes.terminalScopeFor(host, identity),
            ),
            merge: desktopPreferences.syncWithMerge,
            recover: (conflict, source) => void recoverSyncConflict(conflict, source),
            notify: (message) =>
              setTaskToast(({ version }) => ({ message, version: version + 1, archive: false })),
            refresh: () => refreshWorkspace.current?.(),
          }}
          compact={compactTarget()}
          {...paletteGitTargets(
            !selectedTerminalId && !!(remoteSelected ? remoteRow && !remoteRow.status : viewedTask),
            !!standaloneDock,
            paletteGitCommands,
          )}
          rightPanel={taskPanelAvailable || bossChat ? {
            open: rightVisible,
            toggle: () => toggleTaskPanel('right'),
          } : undefined}
          onAddRemoteHost={remoteWorkspace ? () => setDaemonSettings({ page: 'daemon', add: true }) : undefined}
          settings={remoteWorkspace ? {
            open: setDaemonSettings,
            friends: desktopPreferences.friendsEnabled,
            boss: experiments.boss,
            dictationExperiment: localDictation,
            computerUse: experiments.computerUse,
            integrations: experiments.integrations,
            sound: desktopPreferences.completionSoundEnabled,
            external: daemonConfig.kind === 'external',
            listener: exposure,
            debugBuild: !!ProcessInfo.processInfo.environment.GODDARD_ONE_DEBUG_VERSION,
            git: desktopPreferences.worktreeManagement,
            commands: !!connectedClient?.connected,
            sidebarDrafts: desktopPreferences.sidebarComposerDrafts,
          } : undefined}
          issues={{
            infer: inferIssueTarget,
            choices: () => browserProjects.map(project => issueTarget(project)),
            created: issueCreated,
            notify: pushNotice,
          }}
          onViewDrafts={rushPage ? undefined : () => draftsNavigation.current(paletteTerminalId ?? undefined)}
          onGoToAutomations={desktopPreferences.automationsEnabled ? () => openAutomations(paletteTerminalId ?? undefined) : undefined}
          onGoToProjects={desktopPreferences.projectsPage && browserProjects.length ? () => openProjects(paletteTerminalId ?? undefined) : undefined}
          onGoToInbox={desktopPreferences.githubInbox ? () => openInbox(paletteTerminalId ?? undefined) : undefined}
          onUnarchive={row => void unarchiveFromPalette(row)}
          undoArchive={archive.undo && { receipts: archive.receipts, run: () => void undoArchive('palette') }}
          terminalBindings={terminalBindings}
          onSplitTerminal={(down) => {
            if (remoteSelected && !selectedTerminalId) {
              remoteTerminal.current?.(down ? 'split-down' : 'split')
              return
            }
            const target = zoomed ? terminals.find((pane) => pane.id === zoomed) : surface
            if (target) splitTerminal(target, down)
          }}
          terminalActions={
            paletteTerminalId ? terminalActions.current.get(paletteTerminalId) : undefined
          }
          tasks={taskState?.sessions ?? []}
          projects={allOrdinaryProjects}
          allProjects={projects}
          projectName={projectName}
          remoteTasks={remotePaletteTasks(remoteWorkspace?.catalogs, focusedProject
            ? new Map(allRemoteRows.map(row => [JSON.stringify([row.target.hostId, row.task.id]), row]))
            : remoteDates.targets, projectName)}
          onSelectRemote={selectRemoteTask}
          sidebarTaskIds={new Set(visibleSidebarIds(true))}
          client={connectedClient}
          focusedProject={focusedProject?.id ?? null}
          onClose={() => {
            setCommandPaletteOpen(false)
            if (paletteMode === 'sync') syncPreviousFocus.current?.()
            syncPreviousFocus.current = null
          }}
          onSelectTask={(id, messageId) => {
            void openTaskVisit(id, messageId)
          }}
          onFocusProject={setFocusedProjectId}
          onNextUnread={
            connectedClient && attentionTarget('preview') ? goToNextUnread : undefined
          }
          onMarkAllRead={
            connectedClient && (paletteAttention?.unread || taskState?.sessions.some((task) => hasUnseenReply(task, unseen.watermarks)))
              ? () => {
                  if (taskState) unseen$.markAllSeen(taskState.sessions)
                  paletteAttention?.markAllRead()
                  attentionNavigation.reset()
                }
              : undefined
          }
          onNewTask={() => newTaskCommand(paletteTerminalId ?? undefined)}
          onNewIncognitoTask={connectedClient?.connected ? () => newIncognitoTaskFromSelection() : undefined}
          onToggleSidebar={toggleSidebar}
          onNewTerminalIn={connectedClient?.connected ? openTerminalProjectPicker : undefined}
          onNewTaskIn={connectedClient?.connected ? () => openTaskProjectPicker() : undefined}
          onNewIncognitoTaskIn={connectedClient?.connected ? () => openTaskProjectPicker(true) : undefined}
          worktrees={{
            target: terminalRoot
              ? { cwd: terminalRoot.path, hostId: terminalHost?.hostId }
              : githubPageOpen || daemonSettings || projectFile || finderProject ? {}
              : remoteSelected ? {
                hostId: remoteFinderHostId,
                projectId: JSON.stringify([remoteFinderHostId, remoteRow?.target.projectId ?? activeRemoteDraft?.projectId]),
                cwd: remoteTaskFileScope?.cwd,
              } : { projectId: selectedTask?.project_id, cwd: gitCwd },
            reveal: (projectId) => {
              setDaemonSettings(null)
              setProjectFile(null)
              setFinderProject(null)
              if (focusedProjectId !== projectId) setFocusedProjectId(null)
            },
            start: (project, checkout) => {
              const remote = project.remote
              if (remote) {
                if (!startRemoteProjectDraft(remote.hostId, remote.identity, remote.projectId, { checkout }))
                  throw new Error('The remote project changed.')
              } else startDraft(project.projectId, true, { worktree: checkout })
            },
          }}
          sameWorktree={connectedClient?.connected && sameWorktree ? {
            name: sameWorktree.name, open: () => startDraftInSameWorktree(),
            openIncognito: () => startDraftInSameWorktree(true),
          } : remoteSameWorktree ? {
            name: remoteSameWorktree.name, open: () => startRemoteDraftInSameWorktree(),
            openIncognito: () => startRemoteDraftInSameWorktree(true),
          } : undefined}
          branchCommand={!daemonSettings && !selectedTerminalId && !githubPageOpen ? branchCommand.current : null}
          workspaceCommand={!daemonSettings && !selectedTerminalId && !githubPageOpen ? workspaceCommand.current : null}
          onMoveToWorktree={activeRemoteDraft?.moveToWorktree && activeRemoteDraft.current()
            ? () => void activeRemoteDraft.moveToWorktree?.().catch((error) =>
              setWorkspaceError(error instanceof Error ? error.message : 'Could not move the remote draft.'),
            )
            : moveTask && moveProject && moveClient?.connected &&
            !movingWorktree && canMoveTaskToWorktree(moveTask)
            ? () => void moveTasksToWorktrees([moveTask], moveOwner) : undefined}
          onOpenProject={connectedClient?.connected ? () => openProjectPicker() : undefined}
          scriptPickerOpen={!!scriptPicker}
          projectOrder={(selected) => projectVisitOrder(selected, switchTasks, recentTaskIds())}
          onRemoveProject={(project) => void removeProject(project)}
          onRunProjectScript={openProjectScripts}
          onResumeProvider={connectedTaskCatalogs().length ? openProviderResume : undefined}
          onReclaim={connectedTaskCatalogs().some((source) => {
            const selected = source.selected()
            return source.tasks.some((task) => reclaimCandidate(task, selected, Math.floor(sidebarNow / 1000)))
          }) ? openReclaimSpace : undefined}
          onInsertPrompt={insertPalettePrompt}
          doubleCheck={panelClient?.connected && !selectedTerminalId && !githubPageOpen &&
            !projectFile && canDoubleCheck(doubleCheckParent)
            ? { hint: checkKeys.current?.hint, run: runDoubleCheck } : undefined}
          recentPrompts={remoteSelected
            ? (remoteHistoryPrivate ? undefined : currentRemoteHistory?.rows)
            : (!selectedTask?.incognito ? recentPrompts : undefined)}
          onRestoreRecentPrompt={remoteSelected
            ? (remoteHistoryPrivate ? undefined : restoreRemotePrompt)
            : selectedTask && !selectedTask.incognito ? (draft) => {
            const composer = localPrompt.current
            if (selectedTaskRef.current?.id === selectedTask.id && composer?.taskId === selectedTask.id &&
                composer.client === connectedClientRef.current) composer.restore(draft)
          } : undefined}
          onSavePrompt={daemonConfig.kind === 'unconfigured' && !remoteSelected && selectedTask
            ? openSavePromptTemplate : undefined}
          onRevealPrompts={daemonConfig.kind === 'unconfigured' ? () => {
            try {
              revealPromptTemplates()
            } catch (cause) {
              setWorkspaceError(cause instanceof Error ? cause.message : 'Could not open the prompts folder.')
            }
          } : undefined}
          onNewCustomCommand={connectedClient?.connected ? () => setDaemonSettings({ page: 'commands', add: true }) : undefined}
          onRunCustomCommand={remoteSelected
            ? taskPanelAvailable && remoteRow && !remoteRow.status && !remoteRow.task.boss_managed &&
              remoteFinderClient?.connected && remoteTaskFileScope && remoteRow.target.identity === panelIdentity
              ? (command) => void runSavedTerminalCommand(command)
              : undefined
            : selectedTask && gitCwd
            ? (command) => void runSavedTerminalCommand(command)
            : undefined}
        />
      )}
      {reclaimSources && (
        <ReclaimSpaceDialog sources={reclaimSources} close={() => setReclaimSources(null)} />
      )}
      {resumePicker && (
        <ProviderResumePicker
          sources={resumePicker.sources}
          initial={selectedTask?.provider ??
            readComposerPreferences(browserComposerPreferenceStorage(), desktopPreferencesOwner).lastProvider}
          current={() => navigationVersion.current === resumePicker.visit}
          close={() => setResumePicker(null)}
        />
      )}
      {scriptPicker && scriptPicker.client === connectedClient && scriptPicker.visit === navigationVersion.current && (
        <ProjectScriptPicker
          key={scriptPicker.code ? 'code' : 'script'}
          code={scriptPicker.code}
          client={scriptPicker.client}
          home={localHomePath.current}
          history={scriptHistory.current}
          projects={orderScriptProjects(
            allOrdinaryProjects.map((project) => ({
              id: project.id, name: localProjectLabel(project), path: project.path,
              owner: { kind: 'local' }, recent: 0, createdAt: project.created_at,
            })),
            remoteSelected ? undefined : selectedTask?.project_id,
            taskState?.sessions ?? [], scriptPicker.recent,
          )}
          selected={remoteSelected ? undefined : selectedTask ?? undefined}
          sessions={taskState?.sessions ?? []}
          back={() => {
            setScriptPicker(null)
            if (scriptPicker.code) return scriptPicker.restoreFocus()
            if (!commandPaletteOpen) setCommandPaletteOpen(true)
          }}
          close={() => {
            setScriptPicker(null)
            setCommandPaletteOpen(false)
            scriptPicker.restoreFocus()
          }}
          run={(project, script, location) => void runProjectScript(project, script, location)}
        />
      )}
      {projectIncognitoDisclosure && (
        <IncognitoDisclosure
          cancel={() => setProjectIncognitoDisclosure(null)}
          confirm={() => {
            setProjectIncognitoDisclosure(null)
            if (connectedClient !== projectIncognitoDisclosure.client ||
                navigationVersion.current !== projectIncognitoDisclosure.visit) return
            acknowledgeIncognitoDisclosure()
            if (projectIncognitoDisclosure.projectless) void startProjectless(true, undefined, true)
            else if (projectIncognitoDisclosure.chooseProject) openTaskProjectPicker(true, true)
            else void newIncognitoTaskFromSelection(true)
          }}
        />
      )}
      {sameWorktreeDisclosure && (
        <IncognitoDisclosure
          cancel={() => {
            setSameWorktreeDisclosure(null)
            if (sameWorktreeDisclosure.remote) {
              if (remoteRow?.target.hostId === sameWorktreeDisclosure.remote.hostId &&
                  remoteRow.target.identity === sameWorktreeDisclosure.remote.identity &&
                  remoteRow.target.sessionId === sameWorktreeDisclosure.taskId) remoteFocus.current?.()
            } else if (selectedTaskId === sameWorktreeDisclosure.taskId)
              setComposerFocus((current) => ({
                taskId: sameWorktreeDisclosure.taskId, sequence: (current?.sequence ?? 0) + 1,
              }))
          }}
          confirm={() => {
            setSameWorktreeDisclosure(null)
            const remote = sameWorktreeDisclosure.remote
            if (remote) {
              if (remoteRow?.target.hostId !== remote.hostId ||
                  remoteRow.target.identity !== remote.identity ||
                  remoteRow.target.sessionId !== sameWorktreeDisclosure.taskId ||
                  remoteSameWorktree?.path !== sameWorktreeDisclosure.path ||
                  remoteWorkspace?.remotes.clientFor(remote.hostId) !== sameWorktreeDisclosure.client) return
              acknowledgeIncognitoDisclosure()
              startRemoteDraftInSameWorktree(true, true)
              return
            }
            if (connectedClient !== sameWorktreeDisclosure.client ||
                selectedTaskId !== sameWorktreeDisclosure.taskId ||
                sameWorktree?.path !== sameWorktreeDisclosure.path) return
            acknowledgeIncognitoDisclosure()
            startDraftInSameWorktree(true, true)
          }}
        />
      )}
      {daemonConfig.kind === 'external' && projectPickerOpen && connectedClient && (
        <ProjectPicker
          client={connectedClient}
          onClose={() => setProjectPickerOpen(false)}
          onSelect={async (path, pickerCurrent) => {
            const startTask = projectPickerOpen === 'task' || projectPickerOpen === 'incognito'
            const visit = navigationVersion.current
            const active = () => pickerCurrent() && connectedClientRef.current === connectedClient &&
              navigationVersion.current === visit
            const project = await addProject(connectedClient, path, startTask, active)
            if (!active()) throw new Error('The selected checkout changed. Reopen the project picker.')
            setTaskState((current) =>
              current && !current.projects.some((item) => item.id === project.id)
                ? { ...current, projects: [...current.projects, project] }
                : current,
            )
            setProjectPickerOpen(false)
            startDraft(project.id, startTask, { incognito: projectPickerOpen === 'incognito' })
            refreshWorkspace.current?.()
          }}
        />
      )}
      <ComputerOverlay
        runtime={remoteSelected && remoteWorkspace ? remoteWorkspace.catalogs.selection.live : live$}
        taskId={selectedTerminalId || githubPageOpen || projectFile ? null : panelTask?.id}
        panel={overlayPanelWidth}
        focusComposer={focusPanelTask}
      />
      <DraftsNavigation.Provider value={null}>{renderRushPage()}</DraftsNavigation.Provider>
      </DesktopSidePanelLayout.Provider>
    </main>
    </GitPanelToggleEnabled.Provider>
    </GitPanelEnabled.Provider>
      </FriendMessageProvider>
    </FileWireframes.Provider>
    </PrepareSyncDraft.Provider>
    </AutoResolveSync.Provider>
    </AutoResolveLanding.Provider>
    </CommitReminder.Provider>
    </LandingTasks.Provider>
    </ShowPushFailure.Provider>
    </LandedActions.Provider>
    </LandingFollowUpAction.Provider>
    </GitSuggestionAction.Provider>
    </GithubInboxProvider>
    </AvailableShortcuts.Provider>
    </WorkspaceCommandHost.Provider>
    </BranchCommandHost.Provider>
    </ModelCommandHost.Provider>
    </ModelShortcutOwner.Provider>
    </DesktopFavorites.Provider>
    </ResponseSpeed.Provider>
    </Briefings.Provider>
    </PromptPosition.Provider>
    </DraftsNavigation.Provider>
    </DesktopLanguage.Provider>
  )
}

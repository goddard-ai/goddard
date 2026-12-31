package transport

import (
	"encoding/json"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type poolLimits struct{ workers, capacity int }

// Match waku-server's independent request budgets across all connections.
var requestLimits = map[string]poolLimits{
	"heavy": {3, 24}, "control": {3, 64}, "long-control": {4, 64}, "health": {2, 16},
	"navigation": {2, 64}, "landing-control": {2, 64}, "file-tree": {1, 8}, "task-save": {1, 64},
	"resource": {2, 24}, "resource-cleanup": {1, 24}, "resource-inventory": {1, 24},
	"archive-snapshot": {2, 24}, "archive-preview": {2, 8}, "worktree-removal": {2, 16},
	"notification-poll": {2, 8}, "pull-request-lookup": {2, 16}, "project-file-index": {2, 16},
	"upstream-fetch": {2, 16}, "usage-history": {2, 8}, "provider-usage": {2, 12},
	"provider-probe": {2, 12}, "provider-version": {2, 12}, "provider-history": {2, 16},
	"slash-catalog": {2, 12}, "evaluation": {2, 16}, "whistle-status": {1, 16},
	"landing": {64, 0},
}

func requestClass(kind string, raw json.RawMessage, agent bool) (string, string) {
	var fields struct {
		Operation struct {
			Type, Action string
			Resources    struct {
				Exclusive []string
				Resident  uint32 `json:"resident_devices"`
			}
			GitRef          string `json:"git_ref"`
			EligibilityOnly bool   `json:"eligibility_only"`
		}
		DiscoverModels, ProbeVersion bool
	}
	switch kind {
	case "workspace", "agentResources", "boss", "probeProvider":
		_ = json.Unmarshal(raw, &fields)
	}
	op := fields.Operation.Type
	if kind == "agentResources" {
		op = fields.Operation.Action
		if op == "lease_status" {
			op = "leaseStatus"
		}
	}
	label := kind
	if kind == "workspace" || kind == "agentResources" {
		label += ":" + op
	}
	if !poolLabels[label] {
		label = "unknown"
	}
	switch kind {
	case "agentAsk":
		return "", label
	case "agentMergeSubmit":
		return "landing", label
	case "getSettings", "getDaemonStats":
		return "health", label
	case "hydrateSession":
		return "navigation", label
	case "saveTaskState", "setDesktopQueuedPrompt", "saveLandingReceipt":
		return "task-save", label
	case "getWhistleStatus":
		return "whistle-status", label
	case "fetchPlanUsage":
		return "provider-usage", label
	case "loadUsageHistory":
		return "usage-history", label
	case "refreshSessionHistory":
		return "provider-history", label
	case "evaluate":
		return "evaluation", label
	case "probeProvider":
		if fields.DiscoverModels {
			return "provider-probe", label
		}
		if fields.ProbeVersion {
			return "provider-version", label
		}
		return "heavy", label
	case "sandboxSignIn", "probeFriend", "sendFriendRequest", "sendFileToFriend", "sendMessageToFriend", "getFriendSessions", "watchFriendSession":
		return "long-control", label
	case "agentResources":
		switch op {
		case "release", "cancel", "finish":
			return "resource-cleanup", label
		case "status":
			return "resource-inventory", label
		case "acquire", "admission":
			resources := fields.Operation.Resources
			if len(resources.Exclusive) > 0 || resources.Resident > 0 {
				return "resource-inventory", label
			}
		}
		return "resource", label
	case "boss":
		switch op {
		case "finalizePlan":
			return "", label
		case "open":
			return "navigation", label
		case "resourceStatus":
			return "resource-inventory", label
		case "clearResourceLock":
			return "resource-cleanup", label
		case "summon", "taskHandoffs", "counsel", "createPlan", "automation", "control", "reportBlocker", "eval":
			return "heavy", label
		}
	case "workspace":
		switch op {
		case "land":
			return "landing", label
		case "landingJob", "landingSnapshot", "cancelQueuedLanding":
			return "landing-control", label
		case "readTextFile", "readBinaryFile":
			return "navigation", label
		case "captureTurnStart", "captureTurn":
			// The checkpoint backend acquires a checkout lane before a worker.
			if !agent {
				return "", label
			}
		case "listTree":
			if !agent {
				return "file-tree", label
			}
		case "captureRef", "captureCommittedRef":
			ref := fields.Operation.GitRef
			id := strings.TrimSuffix(strings.TrimPrefix(ref, "refs/waku/session-"), "-archive")
			if normalized, err := wireuuid.Normalize(id); err == nil && normalized == id && ref == "refs/waku/session-"+id+"-archive" {
				return "archive-snapshot", label
			}
		case "inspectArchivePreview":
			if fields.Operation.EligibilityOnly {
				return "archive-snapshot", label
			}
			return "archive-preview", label
		case "removeWorktree":
			return "worktree-removal", label
		case "listNotifications":
			return "notification-poll", label
		case "listPullRequests":
			return "pull-request-lookup", label
		case "fetchUpstream":
			return "upstream-fetch", label
		case "listProjectFiles":
			return "project-file-index", label
		case "discoverSlashCommands":
			return "slash-catalog", label
		}
		return "heavy", label
	case "transcribe", "downloadWhistleModel", "listProviderSessions", "loadProviderSession", "forkProviderSession",
		"getProjectSyncInfo", "pushProjectSync", "pullProjectSync", "syncProjectWithFriend", "employeeComposerPrompt",
		"agentCreateSession", "agentPrompt", "inspectMergeSubmitBackup", "configureMergeSubmitBackup", "retryMergeSubmitBackup",
		"listSubmittedCommits", "agentProjectMap", "agentWireframe", "wireframeComments", "startIntegrationAuth", "connectIntegration":
		return "heavy", label
	}
	return "control", label
}

// Only protocol names from command_kind and workspace_operation_kind
// may reach the persistent log. Unknown client-supplied tags are private.
var poolLabels = func() map[string]bool {
	out := map[string]bool{}
	for _, tag := range strings.Fields(`
boss employeeComposerPrompt setTaskView attachSession start promptWithConfiguration prompt steer
compact cancel cancelComputerUse refreshBackgroundWork stopBackgroundWork respond
respondUserInput clarifyUserInput cancelUserInput goal claimManagedGoalTurn runComputerTool
rejectComputerTool applyOptions rollback fork getSettings updateSettings getDaemonStats
setDaemonExposure upsertCustomCommand removeCustomCommand listCustomCommands probeProvider
sandboxSignIn sandboxAuthStatus fetchPlanUsage consumeCodexResetCredit probeComputerPermissions
transcribe getWhistleStatus downloadWhistleModel loadUsageHistory loadSkills setSkillsEnabled
trashSkills loadTaskState saveTaskState saveLandingReceipt applySidebarIntent updateTaskMetadata
switchSessionProvider removeSession removeProject refreshSessionHistory hydrateSession
readTranscriptWindow readTranscriptPayload findTranscript indexSession searchSessionMessages
listProviderSessions loadProviderSession evaluate testEvalConnection getInferenceCredential
loadEvalUsage routeTask recordRouteOverride recordRouteClass listIntegrations connectIntegration
setIntegrationProviders disconnectIntegration startIntegrationAuth loadComposerDrafts
saveComposerDrafts applyComposerDraftChanges storeBlob importAttachment importPathAttachment
readBlob readAttachment sweepBlobs forkSessionFromResponse rewindSessionToMessage
forkProviderSession workspace openTerminal openCommandTerminal writeTerminal resizeTerminal
closeTerminal closeSession agentCreateSession agentPrompt agentWireframe wireframeComments
agentRenameSelf agentScratch agentProposeArchive agentMergeSubmit inspectMergeSubmitBackup
configureMergeSubmitBackup retryMergeSubmitBackup listSubmittedCommits cancelQueuedPrompt
setDesktopQueuedPrompt getFriends sendFriendRequest respondFriendRequest withdrawFriendRequest
removeFriend sendFileToFriend sendMessageToFriend cancelTransfer probeFriend
setFriendDisplayName setFriendNickname getAutomations upsertAutomation removeAutomation
runAutomationNow agentReadSession agentSearchSessions agentHistorySearch agentProjectMap
agentAsk agentResources agentListModels agentComputerUse agentComputerUseRun
agentComputerUseReset getProjectSyncInfo pushProjectSync pullProjectSync syncProjectWithFriend
shareProjectWithFriend unshareProjectWithFriend enableFriendSync disableFriendSync
setFriendSyncConfig friendSyncNow friendSyncAlertAction getFriendSyncBranches
setFriendSessionSharing getFriendSessions watchFriendSession unwatchFriendSession getPairing
respondPairRequest revokePairedClient
`) {
		out[tag] = true
	}
	for _, tag := range strings.Fields(`
recoverTaskWorkspace startLanding landingJob landingQueue landingSnapshot cancelQueuedLanding
listTree browseDirectory readTextFile readBinaryFile writeTextFile listProjectFiles
searchDirectories discoverSlashCommands createProjectlessWorkspace migrateProjectlessWorkspace
archiveProjectlessWorkspace restoreProjectlessWorkspace deleteProjectlessWorkspace
inspectBranchMetadata inspectUpstreamStatus inspectBranches checkoutBranch resetWorktree
createWorktree createWorktreeFromCheckout removeWorktree ensureWorktree gitCommonDir
listWorktrees listRepoBranches fetchRemote deleteBranches pruneWorktrees repairWorktrees
inspectCommit inspectCheckoutStatus inspectArchivePreview inspectReclaimable reclaimPaths
inspectTaskScratch reclaimTaskScratch generateCommitMessage generateSessionTitle
generateTerminalCommand commit push pushBase syncBase basePushState fetchUpstream
inspectGitPanel inspectTurnLand stageFile unstageFile discardFile readFileAtRef ignoreFile
pullUpstream abortSync land rebaseOnto listCommits searchCommits listBaseCommits
listUpstreamCommits resolveRemoteFile fileDiff commitDiff commitEntry resolveReferenceWorkspace
resolveReferenceFile qaDefaults qaStart qaFinish qaCheck qaPromote reviewQueue reviewApprove
reviewReject reviewPromote captureTurnStart captureTurn captureRef captureCommittedRef
restoreRef hasRef sessionTurnRefs deleteRef deleteTurnRefsAfter deleteSessionRefs
copySessionRefs collectReviewDiff listPullRequests resolveGitHubRepo listGitHubActivity
getGitHubRelease getGitHubWorkflowRun listIssues getIssue listIssueTemplates createIssue
listRepoPullRequests getPullRequest postWorkItemComment fetchPullRequestHead listNotifications
markNotificationRead markNotificationDone markRepoNotificationsRead markAllNotificationsRead
`) {
		out["workspace:"+tag] = true
	}
	for _, tag := range strings.Fields(`
acquire admission attach finish reanchor release cancel status leaseStatus
`) {
		out["agentResources:"+tag] = true
	}
	return out
}()

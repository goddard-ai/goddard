import type { DesktopLocale } from './desktop-language'
import {
  prepareLandingResolution,
  sendToWorktreeOwner,
  type OwnerDelivery,
  type LandingResolution,
} from './auto-resolve-landing'
import type { AgentSession, Project, readComposerPreferences } from '@waku/client'
import { activateNewTask, newTask, prepareNewTask } from './new-task'
import { preparePickerResolution, type SyncResolution } from './palette-sync'
import { addProject } from './projects'
import { sendRemotePrompt } from './send-prompt'

export type AutomaticConflict = SyncResolution | LandingResolution
export type ResolutionTask = { project: Project; task: AgentSession }

// Reopening an existing conflict must never resubmit a resolution prompt.
export function automaticResolution(enabled: boolean, source: 'new' | 'saved') {
  return enabled && source === 'new'
}

export async function startSyncResolution(
  recovery: AutomaticConflict,
  storage: Storage,
  preferences: ReturnType<typeof readComposerPreferences>,
  saved: (resolution: ResolutionTask) => void,
  owner?: OwnerDelivery,
  locale: DesktopLocale = 'en',
) {
  const {
    scope: { client },
    target: { cwd },
  } = recovery
  async function submit(prompt: string, current: () => boolean, recheck: () => Promise<void>) {
    function check() {
      if (!current()) throw new Error('The selected sync checkout changed.')
    }
    if (owner && ('landingTaskId' in recovery || 'baseTaskId' in recovery)) {
      const landing = 'landingTaskId' in recovery ? recovery : undefined
      const id = 'landingTaskId' in recovery ? recovery.landingTaskId : recovery.baseTaskId
      if (await sendToWorktreeOwner(client, cwd, id, prompt, owner, current, recheck, landing))
        return
      if (!owner.freshFallback) throw new Error('No started task owns the conflicted worktree.')
    }
    const project = await addProject(client, cwd, true, current)
    check()
    if (project.path !== cwd || project.kind === 'friends')
      throw new Error('The selected sync checkout changed.')

    // Never send a project draft or its attachments as part of conflict resolution.
    const prepared = prepareNewTask(
      {
        ...newTask(project.id, preferences.lastProvider),
        model: preferences.lastModel,
        reasoning_effort: preferences.lastReasoningEffort,
        service_tier: preferences.lastServiceTier,
        context_window: preferences.lastContextWindow,
      },
      prompt,
    )
    await activateNewTask(client, prepared)
    saved({ project, task: prepared.task })
    check()
    await sendRemotePrompt(
      client,
      prepared.task,
      prompt,
      async () => {
        check()
        await recheck()
        check()
      },
      [],
      undefined,
      check,
      { ...prepared, expectedProjectPath: cwd },
    )
  }
  if ('landingTaskId' in recovery) return prepareLandingResolution(recovery, storage, submit, locale)
  return preparePickerResolution(recovery, storage, submit, locale)
}

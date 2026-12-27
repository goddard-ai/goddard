import type { AgentSession, Project, readComposerPreferences } from '@waku/client'
import { checkPickerConflict } from './git-sync'
import { activateNewTask, newTask, prepareNewTask } from './new-task'
import { preparePickerResolution, type PickerConflict } from './palette-sync'
import { addProject } from './projects'
import { sendRemotePrompt } from './send-prompt'

export type ResolutionTask = { project: Project; task: AgentSession }

// Reopening an existing conflict must never resubmit a resolution prompt.
export function automaticResolution(enabled: boolean, source: 'new' | 'saved') {
  return enabled && source === 'new'
}

export async function startSyncResolution(
  recovery: PickerConflict,
  storage: Storage,
  preferences: ReturnType<typeof readComposerPreferences>,
  saved: (resolution: ResolutionTask) => void,
) {
  const {
    scope: { client },
    target: { cwd },
    record,
  } = recovery
  await preparePickerResolution(recovery, storage, async (prompt, current) => {
    function check() {
      if (!current()) throw new Error('The selected sync checkout changed.')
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
        await checkPickerConflict(client, cwd, record)
        check()
      },
      [],
      undefined,
      check,
      { ...prepared, expectedProjectPath: cwd },
    )
  })
}

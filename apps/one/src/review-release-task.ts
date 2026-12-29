import type { AgentSession, ComposerPreferences } from '@waku/client'
import type { GithubDestination, GithubProject } from './github-project-owner'
import { newTask } from './new-task'
import { startRemoteTask } from './remote-new-task'

// A release owns a fresh local-checkout session on the selected daemon.
// Do not consume or replace an existing new-task draft for the same project.
export async function startReleaseSession(
  destination: GithubDestination,
  project: Pick<GithubProject, 'id' | 'path'>,
  prompt: string,
  current: () => boolean,
  preferences: Pick<
    ComposerPreferences,
    'lastProvider' | 'lastModel' | 'lastReasoningEffort' | 'lastServiceTier' | 'lastContextWindow'
  >,
  mode: AgentSession['runtime_mode'],
) {
  const { client } = destination
  const owner = { projectId: project.id, cwd: project.path }
  if (!client || !current() || !destination.current(owner))
    throw Error('The project or daemon connection changed.')
  const draft = {
    ...newTask(project.id, preferences.lastProvider),
    runtime_mode: mode,
    model: preferences.lastModel,
    reasoning_effort: preferences.lastReasoningEffort,
    service_tier: preferences.lastServiceTier,
    context_window: preferences.lastContextWindow,
  }
  // After the save starts, finish dispatch even if the user navigates away.
  // A replaced daemon or checkout still invalidates every step.
  let claimed = false
  return startRemoteTask(
    client,
    () => (claimed || current()) && destination.current(owner),
    draft,
    project.path,
    prompt,
    [],
    undefined,
    () => {
      claimed = true
    },
  )
}

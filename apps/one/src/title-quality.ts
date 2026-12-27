import { stripInjectedPromptBlocks, type AgentSession, type WakuClient } from '@waku/client'
import { proxy } from 'onyxia/valtio'
import { routingReady } from './auto-route'
import { titleModel, supportsTitleModel } from './title-model'
import { titleContext, turnEvaluation } from './turn-evaluation'

const instructions =
  "Has the current title become materially misleading about the task's product goal? Use taskContext.originalRequest, currentGoal, and chronological recentRequests to distinguish a genuine change in purpose from routine progress. Preserve the title's recognizable subject when it still identifies the intended capability, fix, or user outcome. Rebasing, merging, committing, pushing, testing, cleanup, and other routine implementation or delivery steps do not justify a rename. A title centered on such steps instead of the product goal should be rewritten toward that goal. When uncertain, keep the current title."

type StorageLike = Pick<Storage, 'getItem' | 'setItem'> | null

export function titleReviewPolicy() {
  const state = proxy({ enabled: false, revision: 0 })
  let key = ''
  function restore(profile: string, imported: boolean, storage: StorageLike) {
    key = 'one.titleRewrites.' + profile
    let saved
    try {
      saved = storage?.getItem(key)
    } catch {}
    state.enabled = saved === 'true' || (saved !== 'false' && imported)
    state.revision++
  }
  function set(enabled: boolean, storage: StorageLike) {
    if (!key || !storage) return false
    try {
      storage.setItem(key, String(enabled))
    } catch {
      return false
    }
    state.enabled = enabled
    state.revision++
    return true
  }
  return { state, restore, set }
}
// Desktop-wide opt-in. Provider selection and credentials belong to the task's daemon.
export const titleReviews = titleReviewPolicy()

function eligible(task: AgentSession) {
  return (
    task.title === 'New task' &&
    task.status === 'idle' &&
    task.turns.at(-1)?.status === 'completed' &&
    !task.incognito &&
    !task.boss_managed &&
    task.archived_at == null &&
    task.workspace?.kind !== 'newWorktree' &&
    supportsTitleModel(task.provider)
  )
}
function sameTask(task: AgentSession, next: AgentSession) {
  return (
    next.id === task.id &&
    next.project_id === task.project_id &&
    next.provider === task.provider &&
    next.history_generation === task.history_generation &&
    next.title === task.title &&
    next.status === task.status &&
    next.archived_at == null &&
    !next.incognito &&
    !next.boss_managed &&
    JSON.stringify(next.workspace) === JSON.stringify(task.workspace)
  )
}

export function createTitleReviewer(policy = titleReviews) {
  const inFlight = new Set<string>()
  return async function review(client: WakuClient, task: AgentSession, owned: () => boolean) {
    const revision = policy.state.revision
    const current = () =>
      policy.state.enabled && revision === policy.state.revision && client.connected && owned()
    if (!current() || !eligible(task) || inFlight.has(task.id)) return false
    inFlight.add(task.id)
    try {
      return await reviewTurn(client, task, current, true)
    } catch {
      // Title cleanup is best effort. Never fall back to an unevaluated rewrite.
      return false
    } finally {
      inFlight.delete(task.id)
    }
  }
}

async function reviewTurn(
  client: WakuClient,
  task: AgentSession,
  current: () => boolean,
  allowRecheck: boolean,
): Promise<boolean> {
  const turn = task.turns.at(-1)!
  // A provider can supply the real title while the initial prompt placeholder
  // is under review. Discard the outdated judgment and assess the new title once.
  async function recheck(fresh: AgentSession) {
    if (
      !allowRecheck ||
      !current() ||
      !eligible(fresh) ||
      !sameTask(task, fresh) ||
      fresh.turns.at(-1)?.id !== turn.id
    )
      return false
    return reviewTurn(client, fresh, current, false)
  }

  const response = await client.request({ type: 'getSettings' })
  if (!current() || response.type !== 'settings' || !routingReady(response.settings)) return false
  const provider = task.provider
  const model = titleModel(provider, response.settings.title_models?.[provider])
  if (!model?.trim()) return false
  const probe = await client.request({
    type: 'probeProvider',
    provider,
    binaryOverride: response.settings.provider_binary_overrides?.[provider] ?? null,
    discoverModels: false,
    probeVersion: false,
  })
  if (
    !current() ||
    probe.type !== 'providerProbe' ||
    probe.probe.provider !== provider ||
    !probe.probe.installed ||
    !probe.probe.path
  )
    return false
  const title = task.auto_title?.trim() ? task.auto_title : 'New task'
  const taskContext = titleContext(task)
  const state = { ...turnEvaluation(task, turn.id), title, taskContext }
  const evaluated = await client.request(
    {
      type: 'evaluate',
      state,
      questions: { 'needs-rewrite': { type: 'noul', instructions, criteria: null } },
      feature: 'title-quality',
      timeoutSecs: null,
    },
    task.id,
  )
  if (!current() || evaluated.type !== 'evaluation') return false
  const answer = evaluated.evaluation.answers['needs-rewrite']
  if (answer?.type !== 'noul' || !(answer.noul >= 0.8)) return false
  const catalog = await client.request({ type: 'loadTaskState' })
  if (!current() || catalog.type !== 'taskState') return false
  const row = catalog.sessions.find((s) => s.id === task.id)
  if (!row || !sameTask(task, row)) return false
  if ((row.auto_title ?? null) !== (task.auto_title ?? null)) {
    if (!allowRecheck) return false
    const latest = await client.request({ type: 'hydrateSession', sessionId: task.id })
    return latest.type === 'session' && latest.session ? recheck(latest.session) : false
  }
  const cwd =
    task.workspace?.kind === 'worktree'
      ? task.workspace.path
      : catalog.projects.find((p) => p.id === task.project_id)?.path
  if (!cwd) return false
  const writer = await client.request({
    type: 'workspace',
    operation: {
      type: 'generateSessionTitle',
      cwd,
      current_title: title,
      user_request: JSON.stringify(taskContext),
      completion: state.response,
      invocation: { provider, binary: probe.probe.path, model, reasoning_effort: null },
    },
  })
  if (!current() || writer.type !== 'workspace' || writer.result.type !== 'sessionTitle')
    return false
  const nextTitle = stripInjectedPromptBlocks(writer.result.title)
  if (!nextTitle || nextTitle === title) return false
  const result = await client.request({ type: 'hydrateSession', sessionId: task.id })
  if (!current() || result.type !== 'session' || !result.session) return false
  const fresh = result.session
  if (!eligible(fresh) || !sameTask(task, fresh) || fresh.turns.at(-1)?.id !== turn.id) return false
  if ((fresh.auto_title ?? null) !== (task.auto_title ?? null)) return recheck(fresh)
  // A stable runtime owns the transcript. Use a conditional metadata edit
  // when advertised, and never retry a rejected edit as a snapshot save.
  const saved = client.checkedAutoTitleAvailable
    ? await client.request({
        type: 'updateTaskMetadata',
        updates: [
          {
            session_id: fresh.id,
            edit: {
              type: 'rewriteAutoTitle',
              metadata_revision: fresh.metadata_revision ?? 0,
              history_generation: fresh.history_generation ?? 0,
              turn_id: turn.id,
              expected_auto_title: fresh.auto_title ?? null,
              title: nextTitle,
            },
          },
        ],
      })
    : await client.request({
        type: 'saveTaskState',
        projects: [],
        sessions: [
          {
            ...fresh,
            auto_title: nextTitle,
            auto_title_is_prompt: false,
            updated_at: Math.max(fresh.updated_at, Math.floor(Date.now() / 1000)),
            detail_loaded: false,
            messages: [],
            turns: [],
            transcript_blocks: [],
            queued_messages: [],
          },
        ],
        sessionTails: [],
        liveSessionIds: [task.id],
      })
  return (
    current() &&
    saved.type === 'taskStateSaved' &&
    saved.sessions.some((s) => s.id === task.id && s.auto_title === nextTitle)
  )
}

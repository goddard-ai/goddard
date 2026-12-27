import {
  activitiesForBlock,
  atomPayloadContent,
  stripInjectedPromptBlocks,
  type AgentSession,
  type ActivityItem,
} from '@waku/client'
import { agents } from './coding-providers'

function head(text: string, limit: number) {
  let offset = 0
  for (const char of text) {
    if (!limit--) break
    offset += char.length
  }
  return text.slice(0, offset)
}
function tail(text: string, limit: number) {
  return Array.from(text.slice(-2 * limit))
    .slice(-limit)
    .join('')
}

function exploration(activity: ActivityItem) {
  return ['fileRead', 'fileSearch', 'fileList'].includes(activity.kind)
}

// Never include raw tool arguments. The prepared target can identify the
// subject without exposing embedded file contents or credentials.
function toolSequence(work: ActivityItem[]) {
  const steps = work
    .filter((a) => a.kind !== 'projectMap' && (a.failed || !exploration(a)))
    .slice(-40)
  const runs: { label: string; count: number }[] = []
  for (const a of steps) {
    let label = a.tool_name ?? a.title
    if (a.display_target != null) {
      const target = head(a.display_target, 80)
      label += '(' + target + (target === a.display_target ? '' : '…') + ')'
    }
    if (a.failed) label += ' (failed)'
    const last = runs.at(-1)
    if (last?.label === label) last.count++
    else runs.push({ label, count: 1 })
  }
  return runs.map(({ label, count }) => (count > 1 ? label + ' ×' + count : label))
}

type Message = AgentSession['messages'][number]
function requestText(message: Message) {
  return stripInjectedPromptBlocks(
    atomPayloadContent(message.display_content ?? message.content, message.atoms),
  )
}

export function turnEvaluation(task: AgentSession, turnId: string, summary: string | null = null) {
  const messages = task.messages.filter((m) => !m.hidden)
  const first = messages.findIndex((m) => m.turn_id === turnId && m.role === 'user')
  const prompts = messages.filter((m) => m.turn_id === turnId && m.role === 'user')
  const prior = messages.slice(0, Math.max(0, first)).filter((m) => m.role === 'user')
  const response = messages
    .filter((m) => m.turn_id === turnId && m.role === 'assistant')
    .map((m) => m.display_content ?? m.content)
    .join('\n\n')
  const activities = task.transcript_blocks
    .filter((block) => block.turn_id === turnId)
    .flatMap(activitiesForBlock)
  const work = activities.filter((a) => a.kind !== 'reasoning')
  const files = task.turns.find((turn) => turn.id === turnId)?.checkpoint?.files ?? []
  const usage = task.context_usage
  return {
    prompt: prompts.length ? head(prompts.map(requestText).join('\n\n'), 4000) : null,
    priorPrompts: prior.slice(-3).map((m) => head(requestText(m), 500)),
    response: tail(response, 10000),
    finish: { success: true, summary },
    provider: agents[task.provider][0],
    model: task.model ?? null,
    contextUsage: usage ? { tokens: usage.tokens, window: usage.window ?? null } : null,
    toolCalls: work.length,
    explorationCalls: work.filter((a) => !a.failed && exploration(a)).length,
    toolSequence: toolSequence(work),
    toolErrors: activities
      .filter((a) => a.failed)
      .slice(-8)
      .map((a) => ({
        tool: a.tool_name ?? null,
        title: a.title,
        outputTail: a.output == null ? null : tail(a.output, 200),
      })),
    filesChanged: files.slice(0, 50).map((f) => f.path + ' +' + f.additions + '/-' + f.deletions),
    filesChangedTotal: files.length,
  }
}
export function titleContext(task: AgentSession) {
  const requests = task.messages.filter((m) => m.role === 'user' && !m.hidden)
  return {
    originalRequest: requests[0] ? head(requestText(requests[0]), 4000) : null,
    currentGoal: task.thread_goal ? head(task.thread_goal.objective, 2000) : null,
    recentRequests: requests.slice(-6).map((m) => head(requestText(m), 1000)),
  }
}

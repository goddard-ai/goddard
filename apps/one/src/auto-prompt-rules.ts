import { activitiesForBlock } from '@waku/client'
import { agents } from './coding-providers'
import type { AutoPromptRule, EvalQuestion, WakuClient } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'

export type PromptEdit =
  | { before?: AutoPromptRule; save: AutoPromptRule }
  | { before: AutoPromptRule; action: 'remove' | 'toggle' }
export function newQuestion() {
  return { id: crypto.randomUUID() as string, instructions: '', weight: '' }
}
export function promptDraft(before?: AutoPromptRule) {
  return {
    before,
    id: before?.id ?? crypto.randomUUID(),
    name: before?.name ?? '',
    prompt: before?.prompt ?? '',
    threshold: String(before?.threshold ?? ''),
    questions: before?.questions.map((q) => ({ ...q, weight: String(q.weight ?? '') })) ?? [
      newQuestion(),
    ],
  }
}
function numeric(text: string) {
  if (!text.trim()) return undefined
  return /^[+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?$/i.test(text.trim()) ? Number(text) : NaN
}
export function collectPrompt(
  locale: DesktopLocale,
  draft: ReturnType<typeof promptDraft>,
): AutoPromptRule {
  const name = draft.name.trim().replace(/[\r\n]/g, ' ')
  const prompt = draft.prompt.trim()
  if (!name || !prompt) throw Error(desktopText(locale, 'auto_prompts.need_prompt'))
  if (!draft.questions.length || draft.questions.some((q) => !q.instructions.trim()))
    throw Error(desktopText(locale, 'auto_prompts.need_questions'))
  const questions = draft.questions.map((q) => {
    const weight = numeric(q.weight)
    if (weight !== undefined && (!Number.isFinite(weight) || weight <= 0))
      throw Error(desktopText(locale, 'auto_prompts.invalid_weight'))
    return { id: q.id, instructions: q.instructions.trim(), weight }
  })
  const threshold = numeric(draft.threshold)
  if (threshold !== undefined && !(threshold >= 0 && threshold <= 1))
    throw Error(desktopText(locale, 'auto_prompts.invalid_threshold'))
  return { id: draft.id, name, prompt, questions, threshold, enabled: false }
}
export function readyRule(rule: AutoPromptRule) {
  return (
    !!rule.name.trim() &&
    !!rule.prompt.trim() &&
    rule.questions.length > 0 &&
    rule.questions.every(
      (q) => !!q.instructions.trim() && Number.isFinite(q.weight) && (q.weight ?? 0) > 0,
    ) &&
    rule.threshold != null &&
    rule.threshold >= 0 &&
    rule.threshold <= 1
  )
}
function signature(rule?: AutoPromptRule) {
  return JSON.stringify(
    rule && [
      rule.id,
      rule.name,
      rule.prompt,
      rule.enabled,
      rule.threshold,
      rule.questions.map((q) => [q.id, q.instructions, q.weight]),
    ],
  )
}
export function updateRules(rules: AutoPromptRule[], edit: PromptEdit) {
  const id = 'save' in edit ? edit.save.id : edit.before.id
  const matches = rules.filter((r) => r.id === id)
  if (matches.length > 1 || signature(matches[0]) !== signature(edit.before))
    throw Error('The automation rule changed.')
  if ('save' in edit) {
    const next = { ...edit.save, enabled: false }
    return edit.before ? rules.map((r) => (r.id === id ? next : r)) : [...rules, next]
  }
  if (edit.action === 'remove') return rules.filter((r) => r.id !== id)
  if (!edit.before.enabled && !readyRule(edit.before)) throw Error('Incomplete automation rule.')
  return rules.map((r) => (r.id === id ? { ...r, enabled: !r.enabled } : r))
}
export async function completePrompt(
  client: WakuClient,
  locale: DesktopLocale,
  rule: AutoPromptRule,
) {
  const questions: Record<string, EvalQuestion> = {}
  for (const q of rule.questions)
    if (q.weight == null)
      questions['weight:' + q.id] = {
        type: 'choice',
        instructions:
          'For the auto prompt in `prompt`, how important is this question relative to the other questions in `questions` for deciding whether to send it: ' +
          q.instructions,
        criteria: {
          '1': 'Supporting evidence',
          '2': 'Important evidence',
          '3': 'Essential evidence',
        },
      }
  if (rule.threshold == null)
    questions.threshold = {
      type: 'choice',
      instructions:
        'Given `prompt` and every question in `questions`, how strong should the combined evidence be before this prompt is sent automatically?',
      criteria: {
        '0.65': 'A missed opportunity costs more than an unnecessary follow-up',
        '0.80': 'A balanced default for an automatic follow-up',
        '0.90': 'An unnecessary follow-up is especially costly',
      },
    }
  if (!Object.keys(questions).length) return rule
  const failure = Error(desktopText(locale, 'auto_prompts.suggest_incomplete'))
  const reply = await client
    .request({
      type: 'evaluate',
      feature: 'auto-prompt-suggest',
      state: { prompt: rule.prompt, questions: rule.questions.map((q) => q.instructions) },
      questions,
      timeoutSecs: null,
    })
    .catch(() => null)
  if (reply?.type !== 'evaluation') throw failure
  function choice(key: string) {
    const answer = reply?.type === 'evaluation' ? reply.evaluation.answers[key] : undefined
    const question = questions[key]
    if (
      answer?.type !== 'choice' ||
      question?.type !== 'choice' ||
      !Object.hasOwn(question.criteria, answer.choice)
    )
      throw failure
    const selected = answer.probabilities[answer.choice]
    const runnerUp = Math.max(
      0,
      ...Object.entries(answer.probabilities)
        .filter(([key]) => key !== answer.choice)
        .map(([, value]) => value),
    )
    if (
      !Number.isFinite(answer.confidence) ||
      (answer.confidence ?? 0) < 0.5 ||
      selected === undefined ||
      !Number.isFinite(selected) ||
      !(selected - runnerUp >= 0.15)
    )
      throw failure
    return Number(answer.choice)
  }
  return {
    ...rule,
    threshold: rule.threshold ?? choice('threshold'),
    questions: rule.questions.map((q) => ({ ...q, weight: q.weight ?? choice('weight:' + q.id) })),
  }
}

export async function previewPrompt(
  client: WakuClient,
  locale: DesktopLocale,
  rule: AutoPromptRule,
  sessionId: string | undefined,
  current: () => boolean,
) {
  if (!readyRule(rule)) throw Error(desktopText(locale, 'auto_prompts.need_values'))
  if (!sessionId) throw Error(desktopText(locale, 'auto_prompts.need_task'))
  const reply = await client.request({ type: 'hydrateSession', sessionId })
  if (!current() || reply.type !== 'session' || reply.session?.id !== sessionId)
    throw Error(desktopText(locale, 'auto_prompts.need_task'))
  const task = reply.session
  const turn = task.turns.at(-1)
  if (turn?.status !== 'completed')
    throw Error(desktopText(locale, 'auto_prompts.need_completed_turn'))
  const text = (role: 'user' | 'assistant') =>
    task.messages
      .filter((m) => m.turn_id === turn.id && m.role === role)
      .map((m) => m.display_content ?? m.content)
      .join('\n\n')
  const state = {
    prompt: Array.from(text('user')).slice(0, 2400).join(''),
    response: Array.from(text('assistant').slice(-8000)).slice(-4000).join(''),
    provider: agents[task.provider][0],
    toolErrors: task.transcript_blocks
      .filter((b) => b.turn_id === turn.id)
      .flatMap(activitiesForBlock)
      .filter((a) => a.failed)
      .slice(-8)
      .map((a) => ({
        tool: a.tool_name ?? null,
        title: a.title,
        outputTail: a.output == null ? null : Array.from(a.output.slice(-800)).slice(-400).join(''),
      })),
    filesChanged: turn.checkpoint?.files.slice(0, 30).map((f) => f.path) ?? [],
  }
  const questions: Record<string, EvalQuestion> = {}
  for (const q of rule.questions)
    questions[q.id] = { type: 'noul', instructions: q.instructions, criteria: null }
  const result = await client.request(
    { type: 'evaluate', feature: 'auto-prompt-preview', state, questions, timeoutSecs: null },
    sessionId,
  )
  const failure = Error(desktopText(locale, 'auto_prompts.preview_incomplete'))
  if (!current() || result.type !== 'evaluation') throw failure
  let weighted = 0,
    total = 0
  const answers = rule.questions.map((q) => {
    const answer = result.evaluation.answers[q.id]
    if (answer?.type !== 'noul' || !(answer.noul >= 0 && answer.noul <= 1)) throw failure
    const weight = q.weight ?? 1
    weighted += weight * answer.noul
    total += weight
    return { id: q.id, label: q.instructions, value: answer.noul }
  })
  const score = weighted / total
  if (!Number.isFinite(score)) throw failure
  return { answers, score, send: score >= (rule.threshold ?? 1) }
}

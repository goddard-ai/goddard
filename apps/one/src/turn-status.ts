import type { EvalAnswer, EvalQuestion } from '@waku/client'
import { markers, statusInstructions } from './status-catalog'
import { desktopText, type DesktopLocale } from './desktop-language'
import { promptText, type PromptId } from './suggested-prompts'

type Id = keyof typeof markers
type Marker = { id: Id; score: number }
type Overrides = Parameters<typeof promptText>[2]
const endings = [
  'complete',
  'answered',
  'proposed',
  'nothing-to-do',
  'pushed-back',
  'awaiting-input',
  'aligned',
  'partial',
] as const
const inputs = ['go-ahead', 'decision', 'details', 'action-needed'] as const
const failures = ['errors-remain', 'errors-need-help'] as const
const flags = [
  'failed',
  'blocked',
  'bug-identified',
  'drifted',
  'needs-review',
  'thrash',
  'assumed',
] as const
const followUps = [
  'proceed',
  'make-it-happen',
  'keep-going',
  'fix-bug',
  'fix-errors',
  'run-tests',
  'you-decide',
  'diagnose',
  'done',
] as const
export type StatusAction = (typeof followUps)[number]
const checkKey = 'missing-verification-check'

function checkCandidates(state: { response: string; prompt: string | null }) {
  const names = new Set<string>()
  for (const text of [state.response, state.prompt]) {
    if (!text) continue
    for (const line of text.split(/\r?\n/).reverse()) {
      for (const match of line.matchAll(/`([^`]*)`/g)) {
        const name = match[1]!.trim()
        if (!name || Array.from(name).length > 160 || /\p{Cc}/u.test(name)) continue
        names.add(name)
        if (names.size === 12) return [...names]
      }
    }
  }
  return [...names]
}
function choice(instructions: string, options: readonly Id[]): EvalQuestion {
  return {
    type: 'choice',
    instructions,
    criteria: {
      ...Object.fromEntries(options.map((id) => [id, markers[id].instructions])),
      other: null,
    },
  }
}
export function statusQuestions(
  state: { response: string; prompt: string | null },
  overrides: Overrides = {},
) {
  const questions: Record<string, EvalQuestion> = {
    ending: choice(statusInstructions.ending, endings),
    'proposal-action': { type: 'noul', instructions: statusInstructions.proposal },
    'awaiting-input-kind': choice(statusInstructions.input, inputs),
    'partial-kind': choice(statusInstructions.partial, ['needs-continuation']),
    'failure-kind': choice(statusInstructions.failure, failures),
  }
  for (const id of flags) questions[id] = { type: 'noul', instructions: markers[id].instructions }
  const names = checkCandidates(state)
  if (names.length)
    questions[checkKey] = {
      type: 'choice',
      instructions: markers['not-tested'].instructions,
      criteria: {
        ...Object.fromEntries(names.map((name, index) => ['check-' + (index + 1), name])),
        other: null,
      },
    }
  for (const id of followUps) {
    const condition = overrides[id]?.condition
    if (condition)
      questions['suggest-prompt-' + id] = {
        type: 'noul',
        instructions: 'Is suggesting this follow-up appropriate? ' + condition,
      }
  }
  return questions
}

function cleared(answer: EvalAnswer | undefined, options: readonly Id[]): Marker | undefined {
  if (answer?.type !== 'choice') return
  const id = options.find((id) => id === answer.choice)
  if (!id) return
  const score = answer.probabilities[id] ?? 0
  if (score >= markers[id].threshold && score <= 1) return { id, score }
}
function followUp(ids: Id[], proposal: boolean): StatusAction | undefined {
  if (
    ids.includes('bug-identified') &&
    !ids.some((id) =>
      [
        'awaiting-input',
        'decision',
        'details',
        'action-needed',
        'blocked',
        'errors-need-help',
      ].includes(id),
    )
  )
    return 'fix-bug'
  for (const id of ids) {
    switch (id) {
      case 'go-ahead':
        return 'proceed'
      case 'proposed':
        if (proposal) return 'make-it-happen'
        break
      case 'aligned':
        return 'make-it-happen'
      case 'decision':
      case 'awaiting-input':
        return 'you-decide'
      case 'action-needed':
        return 'done'
      case 'partial':
      case 'needs-continuation':
        return 'keep-going'
      case 'errors-remain':
        return 'fix-errors'
      case 'errors-need-help':
      case 'failed':
      case 'blocked':
        return 'diagnose'
    }
  }
}
export function statusVerdict(
  answers: Record<string, EvalAnswer>,
  questions: Record<string, EvalQuestion>,
) {
  const noul = (key: string, threshold: number) => {
    const a = answers[key]
    return a?.type === 'noul' && a.noul >= threshold && a.noul <= 1
  }
  const ending = cleared(answers.ending, endings)
  let visible: Marker[] = []
  if (ending) {
    const subtype =
      ending.id === 'awaiting-input'
        ? cleared(answers['awaiting-input-kind'], inputs)
        : ending.id === 'partial'
          ? cleared(answers['partial-kind'], ['needs-continuation'])
          : undefined
    visible.push(subtype ?? ending)
  }
  const error = cleared(answers['failure-kind'], failures)
  for (const id of flags) {
    if (id === 'failed' && error) {
      visible.push(error)
      continue
    }
    if (id === 'blocked' && ending?.id === 'complete') continue
    const a = answers[id]
    if (a?.type === 'noul' && noul(id, markers[id].threshold)) visible.push({ id, score: a.noul })
  }
  if (visible.length > 1)
    visible = visible.filter((m) => !['complete', 'answered', 'nothing-to-do'].includes(m.id))
  const ids = visible.map((m) => m.id)
  const reserved = !!ending && ['awaiting-input', 'aligned', 'proposed'].includes(ending.id)
  let action = followUp(ids, noul('proposal-action', 0.75))
  let check: string | undefined
  const candidate = answers[checkKey],
    question = questions[checkKey]
  if (
    !action &&
    !reserved &&
    (!ending || !['answered', 'nothing-to-do', 'pushed-back'].includes(ending.id)) &&
    candidate?.type === 'choice' &&
    question?.type === 'choice'
  ) {
    const score = candidate.probabilities[candidate.choice] ?? 0
    const name =
      Object.hasOwn(question.criteria, candidate.choice) && question.criteria[candidate.choice]
    if (name && score >= markers['not-tested'].threshold && score <= 1) {
      check = name
      action = 'run-tests'
    }
  }
  if (action && questions['suggest-prompt-' + action] && !noul('suggest-prompt-' + action, 0.5)) {
    action = undefined
    check = undefined
  }
  const withoutCheck = visible
  if (check && candidate?.type === 'choice') {
    visible = visible.filter((m) => m.id !== 'complete')
    visible.push({ id: 'not-tested', score: candidate.probabilities[candidate.choice]! })
  }
  const sidebar =
    ids.find((id) => markers[id].tone === 'danger') ??
    ids.find((id) =>
      ['awaiting-input', ...inputs, 'aligned', 'partial', 'needs-continuation'].includes(id),
    )
  return {
    withoutCheck: withoutCheck.sort((a, b) => b.score - a.score),
    visible: visible.sort((a, b) => b.score - a.score),
    action,
    check,
    reserved: reserved || !!action,
    sidebar,
  }
}

export function statusPrompt(
  locale: DesktopLocale,
  id: PromptId,
  overrides: Overrides,
  check?: string,
) {
  const template = promptText(locale, id, overrides)
  if (id !== 'run-tests' || !check) return template
  const named = desktopText(locale, 'suggestions.named_check_to_run', { check })
  const custom = overrides[id]?.prompt
  return { ...template, prompt: custom ? custom + '\n\n' + named : named }
}

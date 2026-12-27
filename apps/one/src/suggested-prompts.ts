import { proxy } from 'onyxia/valtio'
import { desktopText, type DesktopLocale } from './desktop-language'

// Label key, prompt key and evaluator condition from Rust action_predictions.
const defaults = {
  'do-that': [
    'suggestions.do_that',
    'suggestions.do_that',
    'The assistant clearly recommends one specific, actionable next step that it can carry out, and the user can authorize it without resolving a choice or providing missing information. Do not suggest this for advice the assistant cannot perform or when there is no clear recommendation.',
  ],
  proceed: [
    'suggestions.proceed',
    'suggestions.proceed',
    'The agent is waiting for permission to continue with an agreed approach.',
  ],
  'make-it-happen': [
    'suggestions.make_it_happen',
    'suggestions.make_it_happen',
    "The agent agrees with or recommends one concrete approach it can carry out. The work is ready to start with the user's go-ahead.",
  ],
  'keep-going': [
    'suggestions.keep_going',
    'suggestions.keep_going',
    'Requested work remains unfinished and the agent can make progress without more user input.',
  ],
  done: [
    'suggestions.done',
    'suggestions.done',
    'The requested work is complete and the task can be closed.',
  ],
  'run-tests': [
    'suggestions.run_tests',
    'suggestions.run_tests',
    'Executable code changed and relevant tests have not been run.',
  ],
  'fix-bug': [
    'suggestions.fix_bug',
    'suggestions.fix_bug',
    'The turn identified a specific, unfixed bug the assistant can work on.',
  ],
  'fix-errors': [
    'suggestions.fix_errors',
    'suggestions.fix_errors',
    'An unresolved error prevents completion of the requested work.',
  ],
  'commit-changes': [
    'suggestions.commit_changes',
    'suggestions.commit_changes',
    'Changes are ready to be committed.',
  ],
  'add-tests': [
    'suggestions.add_tests',
    'suggestions.add_tests',
    'The changes need additional test coverage.',
  ],
  'review-changes': [
    'suggestions.review_changes',
    'suggestions.review_changes',
    'Completed changes would benefit from review.',
  ],
  'open-pr': [
    'suggestions.open_pr',
    'suggestions.open_pr',
    'The branch is ready to push and open a pull request.',
  ],
  'you-decide': [
    'suggestions.you_decide',
    'suggestions.you_decide_prompt',
    "The agent asks for a decision it can reasonably make on the user's behalf.",
  ],
  'implement-plan': [
    'suggestions.implement_plan',
    'suggestions.implement_plan_prompt',
    'A plan is ready for implementation.',
  ],
  'approve-plan': [
    'boss.plan_finalize',
    'boss.plan_approve_prompt',
    'The plan is ready for finalization. This suggestion is controlled by the plan workflow, not Jev.',
  ],
  diagnose: [
    'suggestions.diagnose',
    'suggestions.diagnose_prompt',
    'The agent is blocked and further diagnosis could identify a way forward.',
  ],
  'whats-next': [
    'suggestions.whats_next',
    'suggestions.whats_next_prompt',
    'The user would benefit from asking the agent what to do next.',
  ],
  'address-review': [
    'suggestions.address_review',
    'suggestions.address_review_prompt',
    'Review feedback is available and needs to be addressed.',
  ],
  'fix-ci': [
    'suggestions.fix_ci',
    'suggestions.fix_ci_prompt',
    'CI is failing and the agent should investigate and fix it.',
  ],
} as const

type Id = keyof typeof defaults
const ids = Object.keys(defaults) as Id[]
export type PromptText = { label: string; prompt: string; condition: string }
type Overrides = Partial<Record<Id, Partial<PromptText>>>
type StorageLike = Pick<Storage, 'getItem' | 'setItem'> | null
function valid(value: unknown, limit: number): value is string {
  return typeof value === 'string' && !!value.trim() && Array.from(value.trim()).length <= limit
}
function fields(value: unknown) {
  const raw = value as Partial<PromptText> | null
  const result: Partial<PromptText> = {}
  if (valid(raw?.label, 96)) result.label = raw.label.trim()
  if (valid(raw?.prompt, 2000)) result.prompt = raw.prompt.trim()
  if (valid(raw?.condition, 2000)) result.condition = raw.condition.trim()
  return result
}
export function importedPrompts(value: unknown) {
  const raw = value as Record<string, Record<string, string>> | null
  const imported: Overrides = {}
  for (const id of ids) {
    const custom = fields({
      label: raw?.suggested_prompt_labels?.[id],
      prompt: raw?.suggested_prompts?.[id],
      condition: raw?.suggested_prompt_conditions?.[id],
    })
    if (Object.keys(custom).length) imported[id] = custom
  }
  return imported
}
export function promptText(locale: DesktopLocale, id: Id, overrides: Overrides): PromptText {
  const [label, prompt, condition] = defaults[id]
  return {
    label: desktopText(locale, label),
    prompt: desktopText(locale, prompt),
    condition,
    ...overrides[id],
  }
}
export function shortLabel(text: string) {
  const chars = Array.from(text)
  return (
    chars.slice(0, 96).join('').replaceAll('\n', ' ') +
    (chars.length > 96 || text.includes('\n') ? '…' : '')
  )
}
export function promptRows(locale: DesktopLocale, overrides: Overrides) {
  return ids.map((id) => {
    const value = promptText(locale, id, overrides)
    const chars = Array.from(value.prompt)
    return {
      id,
      value,
      custom: !!overrides[id],
      title: shortLabel(value.label),
      description: chars.slice(0, 120).join('') + (chars.length > 120 ? '…' : ''),
    }
  })
}
const fold = (text: string) => text.trim().replace(/[A-Z]/g, (c) => c.toLowerCase())
export function createSuggestedPrompts() {
  const state = proxy<{ overrides: Overrides }>({ overrides: {} })
  let prefix = ''
  function restore(owner: string, imported: Overrides, storage: StorageLike) {
    prefix = 'one.suggestedPrompts.' + owner + '.'
    const next = { ...imported }
    for (const id of ids) {
      try {
        const raw = storage?.getItem(prefix + id)
        if (!raw) continue
        const stored = JSON.parse(raw)
        if (!stored || typeof stored !== 'object' || Array.isArray(stored)) continue
        const custom = fields(stored)
        // An explicit reset must keep taking precedence over the Rust import.
        if (!Object.keys(stored).length) delete next[id]
        else if (Object.keys(custom).length) next[id] = custom
      } catch {}
    }
    state.overrides = next
  }
  function save(locale: DesktopLocale, id: Id, draft: PromptText | null, storage: StorageLike) {
    const custom: Partial<PromptText> = {}
    if (draft) {
      const { label, prompt, condition } = fields(draft)
      if (!label || !condition) return desktopText(locale, 'suggestions.fields_invalid')
      if (!prompt) return desktopText(locale, 'suggestions.prompt_invalid')
      if (
        ids.some(
          (other) =>
            other !== id &&
            fold(promptText(locale, other, state.overrides).prompt) === fold(prompt),
        )
      )
        return desktopText(locale, 'suggestions.prompt_duplicate')
      const base = promptText(locale, id, {})
      if (label !== base.label) custom.label = label
      if (prompt !== base.prompt) custom.prompt = prompt
      if (condition !== base.condition) custom.condition = condition
    }
    const failure = 'Could not save suggestion preferences.'
    if (!prefix || !storage) return failure
    try {
      storage.setItem(prefix + id, JSON.stringify(custom))
    } catch {
      return failure
    }
    if (Object.keys(custom).length) state.overrides[id] = custom
    else delete state.overrides[id]
    return ''
  }
  return { state, restore, save }
}
export const suggestedPrompts = createSuggestedPrompts()

export type PromptId = Id
export function isPromptId(value: string): value is PromptId {
  return Object.hasOwn(defaults, value)
}
export function submittedPrompt(locale: DesktopLocale, text: string) {
  const submitted = fold(text)
  return ids.find(
    (id) => fold(promptText(locale, id, suggestedPrompts.state.overrides).prompt) === submitted,
  )
}

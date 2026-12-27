import type { PendingUserInput } from '@waku/client'

type InputOwner = Pick<PendingUserInput, 'requestId'>

export type InputDraft = {
  owner: InputOwner
  index: number
  selections: Record<string, string[]>
  custom: Record<string, string>
}

// Navigation and reconnects can unmount a still-open question. Only an
// observed settlement or replacement retires its particular request object.
const retired = new WeakSet<InputOwner>()

export function retireInput(input: InputOwner | null) {
  if (input) retired.add(input)
}

export function readInputDraft(drafts: Map<string, InputDraft>, key: string) {
  const draft = drafts.get(key)
  return draft && !retired.has(draft.owner) ? draft : undefined
}

export function saveInputDraft(drafts: Map<string, InputDraft>, key: string, draft: InputDraft) {
  if (retired.has(draft.owner)) return
  drafts.delete(key)
  drafts.set(key, draft)
  if (drafts.size > 32) drafts.delete(drafts.keys().next().value!)
}

export function finishInputDraft(drafts: Map<string, InputDraft>, key: string, owner: InputOwner) {
  retireInput(owner)
  if (drafts.get(key)?.owner === owner) drafts.delete(key)
}

type AnswerKey = Pick<
  KeyboardEvent,
  'key' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey' | 'repeat' | 'defaultPrevented'
>

// Enter in the answer field submits only custom text. A selected option
// still needs the explicit Next or Submit button when the field is empty.
export function answerEnter(event: AnswerKey, composing: boolean, mac: boolean, answer: string) {
  if (
    event.defaultPrevented ||
    composing ||
    event.key !== 'Enter' ||
    event.shiftKey ||
    event.altKey
  )
    return
  if (mac ? event.ctrlKey : event.metaKey) return
  return !event.repeat && answer.trim() ? 'advance' : 'consume'
}

// Provider question IDs are arbitrary strings, including Object property names.
export function questionAnswer(
  id: string,
  { custom, selections }: Pick<InputDraft, 'custom' | 'selections'>,
) {
  return {
    answer: Object.hasOwn(custom, id) ? custom[id]! : '',
    selected: Object.hasOwn(selections, id) ? selections[id]! : [],
  }
}

export function inputAnswers(
  questions: ReadonlyArray<{ id: string }>,
  { custom, selections }: Pick<InputDraft, 'custom' | 'selections'>,
) {
  return questions.map(({ id }) => {
    const { answer, selected } = questionAnswer(id, { custom, selections })
    return { questionId: id, answers: answer.trim() ? [answer.trim()] : selected }
  })
}

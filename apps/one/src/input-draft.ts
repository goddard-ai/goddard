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

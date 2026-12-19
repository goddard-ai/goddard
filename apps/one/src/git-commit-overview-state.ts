import type { CommitEntry, WakuClient } from '@waku/client'
import type { ReviewFile } from './workspace-review-data'

export type CommitRequest = {
  client: WakuClient
  cwd: string
  githubBase: string | null
  commit: CommitEntry
  restore: () => void
}
export type CommitView = {
  request: CommitRequest
  files: ReviewFile[] | null
  error: string | null
  completeContext: boolean
  selected: number
}
type Action =
  | { type: 'open'; request: CommitRequest }
  | { type: 'close'; request: CommitRequest }
  | { type: 'loaded'; request: CommitRequest; files: ReviewFile[]; completeContext: boolean }
  | { type: 'failed'; request: CommitRequest; error: string }
  | { type: 'select'; request: CommitRequest; index: number }

export function commitView(state: CommitView | null, action: Action): CommitView | null {
  if (action.type === 'open')
    return {
      request: action.request,
      files: null,
      error: null,
      completeContext: false,
      selected: 0,
    }
  if (!state || state.request !== action.request) return state
  switch (action.type) {
    case 'close':
      return null
    case 'loaded':
      return { ...state, files: action.files, completeContext: action.completeContext }
    case 'failed':
      return { ...state, error: action.error }
    case 'select':
      return state.files?.[action.index] ? { ...state, selected: action.index } : state
  }
}

export function commitBody(body: string) {
  return body
    .replace(/\r\n/g, '\n')
    .split('\n\n')
    .map((paragraph) => paragraph.replace(/\n$/, '').replaceAll('\n', ' '))
    .join('\n\n')
}

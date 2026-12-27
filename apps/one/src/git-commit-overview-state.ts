import type { CommitEntry, WakuClient } from '@waku/client'
import { expandDiffFile, type DiffFile } from './git-diff-stack'
import type { ExpansionDirection } from './git-review-context'

export type CommitRequest = {
  client: WakuClient
  cwd: string
  local: boolean
  githubBase?: string | null
  commit: CommitEntry
  restore: () => void
}
export type CommitView = {
  githubBase: string | null
  request: CommitRequest
  files: DiffFile[] | null
  error: string | null
  completeContext: boolean
  collapsed: ReadonlySet<number>
  jump: number
  selected: number
}
type Action =
  | { type: 'open'; request: CommitRequest }
  | { type: 'origin'; request: CommitRequest; githubBase: string }
  | { type: 'close'; request: CommitRequest }
  | { type: 'loaded'; request: CommitRequest; files: DiffFile[]; completeContext: boolean }
  | { type: 'failed'; request: CommitRequest; error: string }
  | { type: 'toggle'; request: CommitRequest; index?: number }
  | {
      type: 'expand'
      request: CommitRequest
      index: number
      key: string
      direction: ExpansionDirection
    }
  | { type: 'select'; request: CommitRequest; index: number }

export function commitView(state: CommitView | null, action: Action): CommitView | null {
  if (action.type === 'open')
    return {
      request: action.request,
      githubBase: action.request.githubBase ?? null,
      files: null,
      error: null,
      completeContext: false,
      selected: 0,
      collapsed: new Set(),
      jump: 0,
    }
  if (!state || state.request !== action.request) return state
  switch (action.type) {
    case 'origin':
      return { ...state, githubBase: action.githubBase }
    case 'close':
      return null
    case 'loaded':
      return { ...state, files: action.files, completeContext: action.completeContext }
    case 'failed':
      return { ...state, error: action.error }
    case 'toggle': {
      const files = state.files
      if (!files?.length) return state
      const index = action.index
      if (index === undefined)
        return {
          ...state,
          collapsed: state.collapsed.size === files.length ? new Set() : new Set(files.keys()),
        }
      if (!files[index]) return state
      const collapsed = new Set(state.collapsed)
      if (!collapsed.delete(index)) collapsed.add(index)
      return { ...state, collapsed }
    }
    case 'expand': {
      const file = state.files?.[action.index]
      if (!file || !state.files) return state
      const files = expandDiffFile(state.files, action.index, action.key, action.direction)
      return { ...state, files }
    }
    case 'select':
      return state.files?.[action.index]
        ? { ...state, selected: action.index, jump: state.jump + 1 }
        : state
  }
}

export function commitBody(body: string) {
  return body
    .replace(/\r\n/g, '\n')
    .split('\n\n')
    .map((paragraph) => paragraph.replace(/\n$/, '').replaceAll('\n', ' '))
    .join('\n\n')
}

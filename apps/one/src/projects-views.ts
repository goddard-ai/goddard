import type { WorkItemQueryState } from '@waku/client'
import { proxy } from 'onyxia/valtio'
import type { GitSelection } from './git-settings'

export const projectTabs = ['issues', 'pull_requests', 'activity', 'review'] as const
export type ProjectTab = (typeof projectTabs)[number]
type Filters = Partial<Record<ProjectTab, string>> & { tab?: ProjectTab }

function newView() {
  return {
    filters: proxy<Filters>({}),
    query: 'open' as WorkItemQueryState,
    selection: { keys: new Set<string>() } as GitSelection,
  }
}

// Window-local UI state only. Reopening a page must resolve the repository
// and queue again without reviving old clients, actions or confirmations.
export function createProjectsViews() {
  const views = new Map<string, ReturnType<typeof newView>>()
  return (scope: string) => {
    let view = views.get(scope)
    if (!view) {
      view = newView()
      views.set(scope, view)
    }
    return view
  }
}

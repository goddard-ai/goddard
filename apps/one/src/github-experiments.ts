export const githubCards = {
  githubReferences: {
    label: 'GitHub references',
    description: 'Complete issue and pull request numbers with #, show linked references in chat, and include their context in agent prompts.',
  },
  sidebarPullRequests: {
    label: 'Task pull requests',
    description: 'Show linked pull requests on tasks, inspect checks and review comments, and prepare fixes from the PR panel.',
  },
  githubInbox: {
    label: 'GitHub inbox',
    description: 'Receive GitHub notifications, manage unread and done threads, and return to the task that owns a pull request.',
  },
}

export const githubIcon = 'M15 22v-4a4.8 4.8 0 0 0-1-3.5c3.3-.4 6.8-1.6 6.8-7A5.4 5.4 0 0 0 19.3 4 5 5 0 0 0 19.2.5S18 0 15 2a13.4 13.4 0 0 0-7 0C5 0 3.8.5 3.8.5A5 5 0 0 0 3.7 4a5.4 5.4 0 0 0-1.5 3.5c0 5.4 3.5 6.6 6.8 7A4.8 4.8 0 0 0 8 18v4M8 19c-3 .9-3-1.5-4-2'
export type GithubExperiment = keyof typeof githubCards
export type GithubPreferences = Record<GithubExperiment, boolean>
export const githubFields = Object.keys(githubCards) as GithubExperiment[]

function preferenceKey(owner: string, field: GithubExperiment) {
  return JSON.stringify(['goddard.one.github.v1', owner, field])
}

// Store only explicitly changed flags so other features retain their GPUI defaults.
export function readGithubOverrides(owner: string, storage: Pick<Storage, 'getItem'>) {
  const overrides: Partial<GithubPreferences> = {}
  for (const field of githubFields) {
    const raw = storage.getItem(preferenceKey(owner, field))
    if (raw === '1' || raw === '0') overrides[field] = raw === '1'
  }
  return overrides
}

export function saveGithubOverride(
  owner: string, field: GithubExperiment, enabled: boolean, storage: Pick<Storage, 'setItem'>,
) {
  storage.setItem(preferenceKey(owner, field), enabled ? '1' : '0')
}

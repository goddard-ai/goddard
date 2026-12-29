import { desktopText, type DesktopLocale } from './desktop-language'

export function gitPanelEnabled(value: unknown, development: boolean) {
  return typeof value === 'boolean' ? value : development
}

function managementCard(locale: DesktopLocale) {
  return {
    label: desktopText(locale, 'experiments.git_worktree_management_title'),
    description: desktopText(locale, 'experiments.git_worktree_management_description'),
  }
}

export function gitCard(field: GitExperiment, locale: DesktopLocale) {
  return field === 'worktreeManagement' ? managementCard(locale) : gitCardsByField[field]
}

const gitCardsByField = {
  gitPanel: {
    label: 'Git panel',
    description: 'A ⌘⌥G panel beside the session with the commit graph, expandable diffs, upstream tracking, and a /land command to land a worktree on its base.',
  },
  worktreeManagement: managementCard('en'),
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
export type GitExperiment = keyof typeof gitCardsByField
export const generalGitFields = [
  'syncWithMerge', 'autoFetchRemotes', 'autoResolveInChat',
  'autoResolveLandConflicts', 'autoCommitReminderOnLand',
] as const
export type GeneralGitField = typeof generalGitFields[number]
export type GitPreference = GitExperiment | GeneralGitField
export type GitPreferences = Record<GitPreference, boolean>
export const gitFields = Object.keys(gitCardsByField) as GitExperiment[]

function preferenceKey(owner: string, field: GitPreference) {
  return JSON.stringify([field === 'gitPanel' || field === 'worktreeManagement' || !(field in gitCardsByField) ? 'goddard.one.git.v1' : 'goddard.one.github.v1', owner, field])
}

// Store only explicitly changed flags so other features retain their GPUI defaults.
export function readGitOverrides(owner: string, storage: Pick<Storage, 'getItem'>) {
  const overrides: Partial<GitPreferences> = {}
  for (const field of [...gitFields, ...generalGitFields]) {
    const raw = storage.getItem(preferenceKey(owner, field))
    if (raw === '1' || raw === '0') overrides[field] = raw === '1'
  }
  return overrides
}

export function saveGitOverride(
  owner: string, field: GitPreference, enabled: boolean, storage: Pick<Storage, 'setItem'>,
) {
  storage.setItem(preferenceKey(owner, field), enabled ? '1' : '0')
}

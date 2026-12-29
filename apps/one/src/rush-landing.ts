import type { DesktopLocale } from './desktop-language'
import type { LandingOwner } from './auto-resolve-landing'
import type { AutomaticConflict } from './auto-resolve-sync'
import { paletteGit } from './palette-git'
import type { RushTarget } from './rush-attention'
import type { rushCheckout } from './rush-checkout'

type Checkout = NonNullable<ReturnType<typeof rushCheckout>>

export function rushLanding(
  { task, client }: RushTarget,
  checkout: Checkout | null,
  valid: () => boolean,
  remote: { scope: string | null; ready: boolean; current: () => boolean } | null,
) {
  const workspace = task.workspace
  if (
    !checkout ||
    workspace?.kind !== 'worktree' ||
    workspace.adoptedBy ||
    task.archived_at != null
  )
    return null
  const { daemon, cwd, base, projectPath, incognito } = checkout.target
  if (
    !checkout.target.linked ||
    cwd !== workspace.path ||
    base !== (workspace.baseBranch ?? null) ||
    incognito !== !!task.incognito ||
    (remote && (!remote.scope || !remote.ready))
  )
    return null
  const current = () =>
    valid() && client.connected && checkout.current() && (!remote || remote.current())
  return {
    daemon,
    key: JSON.stringify([daemon, cwd]),
    current,
    commands(
      notify: (message: string) => void,
      refresh: () => void,
      review: () => void,
      resolve: ((conflict: AutomaticConflict) => void) | undefined,
      remind: ((owner: LandingOwner) => void) | undefined,
      locale: DesktopLocale,
    ) {
      if (!current()) return null
      return paletteGit(
        task,
        client,
        daemon,
        projectPath,
        current,
        notify,
        (open) => {
          if (!current()) return
          refresh()
          if (open) review()
        },
        () => {},
        remote?.scope,
        undefined,
        resolve,
        remind,
        locale,
      )
    },
  }
}

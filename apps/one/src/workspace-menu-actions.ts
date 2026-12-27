import { desktopText, type DesktopLocale } from './desktop-language'

type App = { id: string; label: string }

// Keep the native submenu and its keyboard alternatives on the same actions.
// Recheck the conflict at activation, including after a menu has stayed open.
export function workspaceMenuActions<T extends App>(
  locale: DesktopLocale,
  directory: boolean,
  apps: { apps: T[]; preferred?: T },
  current: () => boolean,
  handlers: {
    open: (app: T) => void
    save: () => void
    copy: (contents: boolean) => void
    reveal: () => void
  },
) {
  const guarded = (run: () => void) => () => {
    if (current()) run()
  }
  const open = (app: T) => ({
    app,
    label: desktopText(locale, 'files.open_in', { app: app.label }),
    run: guarded(() => handlers.open(app)),
  })
  const files = [
    ...(!directory
      ? [{ id: 'save', label: desktopText(locale, 'files.save_as'), run: guarded(handlers.save) }]
      : []),
    {
      id: 'path',
      label: desktopText(locale, 'files.copy_path'),
      run: guarded(() => handlers.copy(false)),
    },
    ...(!directory
      ? [
          {
            id: 'contents',
            label: desktopText(locale, 'files.copy_file_contents'),
            run: guarded(() => handlers.copy(true)),
          },
        ]
      : []),
    {
      id: 'reveal',
      label: desktopText(locale, 'common.reveal_in_finder'),
      run: guarded(handlers.reveal),
    },
  ]
  return { preferred: apps.preferred && open(apps.preferred), apps: apps.apps.map(open), files }
}

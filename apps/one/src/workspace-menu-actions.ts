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
  return { files, ...workspaceOpenActions(locale, apps, current, handlers.open) }
}

export function workspaceOpenActions<T extends App>(
  locale: DesktopLocale,
  apps: { apps: T[]; preferred?: T },
  current: () => boolean,
  launch: (app: T) => void,
) {
  const open = (app: T) => ({
    app,
    label: desktopText(locale, 'files.open_in', { app: app.label }),
    run: () => {
      if (current()) launch(app)
    },
  })
  const preferred = apps.preferred && open(apps.preferred)
  const choices = apps.apps.map(open)
  return {
    preferred,
    apps: choices,
    // The pointer menu has an Open With submenu. List its choices once
    // in the keyboard popup, starting with the preferred app.
    keyboardApps: () =>
      preferred ? [preferred, ...choices.filter((item) => item.app.id !== preferred.app.id)] : choices,
  }
}

export function treeMenuTarget<T>(
  entry: T | undefined,
  local: boolean,
  loading: boolean,
  error: string | null,
) {
  return local && !loading && error === null ? entry : undefined
}

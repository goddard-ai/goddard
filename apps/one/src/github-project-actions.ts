import { desktopText, type DesktopLocale } from './desktop-language'
import { githubItemUrl } from './github-browser'
import { githubSummaryPrompt } from './github-task-draft'

type Row = { number: number; title: string; url: string }
type Actions = {
  start(prompt: string): void
  open(url: string): void
  copy(url: string): Promise<boolean>
  notify(message: string): void
}

export function githubProjectActions(
  locale: DesktopLocale,
  webUrl: string,
  kind: 'issue' | 'pullRequest',
  row: Row,
  actions: Actions,
) {
  const url = githubItemUrl(webUrl, kind, row.number)
  if (!url || url !== row.url) return []
  return [
    {
      label: desktopText(locale, 'github.start_task'),
      icon: 'plus',
      run() {
        try {
          actions.start(githubSummaryPrompt(kind, row))
        } catch (cause) {
          actions.notify(
            cause instanceof Error ? cause.message : desktopText(locale, 'github.unavailable'),
          )
        }
      },
    },
    {
      label: desktopText(locale, 'github.open_external'),
      icon: 'external',
      run: () => actions.open(url),
    },
    {
      label: desktopText(locale, 'github.copy_url'),
      icon: 'copy',
      async run() {
        try {
          if (await actions.copy(url)) return
        } catch {
          // The native clipboard can reject or return false.
        }
        actions.notify('Could not copy to clipboard.')
      },
    },
  ] as const
}

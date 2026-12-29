import { expect, test } from 'bun:test'
import { githubProjectActions } from './github-project-actions'
import { desktopText } from './desktop-language'

const webUrl = 'https://enterprise.test/org/project'
const issue = { number: 14, title: 'Keep #23 intact', url: webUrl + '/issues/14' }
const pull = { ...issue, url: webUrl + '/pull/14' }

function fixture() {
  const events: string[] = []
  const actions = {
    start(prompt: string) {
      events.push('start ' + prompt)
    },
    open(url: string) {
      events.push('open ' + url)
    },
    async copy(url: string) {
      events.push('copy ' + url)
      return true
    },
    notify(message: string) {
      events.push('notice ' + message)
    },
  }
  return { events, actions }
}

test('Projects menus prepare drafts directly from the selected summary and keep opening and copying separate', async () => {
  for (const [kind, row, word] of [
    ['issue', issue, 'issue'],
    ['pullRequest', pull, 'pull request'],
  ] as const) {
    const { events, actions } = fixture()
    const menu = githubProjectActions('en', webUrl, kind, row, actions)
    expect(menu.map((entry) => entry.label)).toEqual(['Start a task', 'Open on GitHub', 'Copy URL'])
    expect(events).toEqual([])
    menu[0]!.run()
    expect(events).toEqual(['start Work on ' + word + ' #14: Keep #23 intact\n' + row.url])
    menu[1]!.run()
    await menu[2]!.run()
    expect(events.slice(1)).toEqual(['open ' + row.url, 'copy ' + row.url])
  }
})

test('Projects omits actions for untrusted or mismatched URLs', () => {
  const { actions } = fixture()
  for (const url of [
    pull.url,
    webUrl + '/issues/15',
    'file:///tmp/item',
    'https://other.test/org/project/issues/14',
  ])
    expect(githubProjectActions('en', webUrl, 'issue', { ...issue, url }, actions)).toEqual([])
})

test('localized Projects actions report changed owners and clipboard failures without fallback navigation', async () => {
  const { actions, events } = fixture()
  for (const locale of ['ja', 'zh-CN'] as const) {
    const menu = githubProjectActions(locale, webUrl, 'issue', issue, {
      ...actions,
      start() {
        throw Error('Changed project')
      },
      async copy() {
        if (locale === 'ja') throw Error()
        return false
      },
    })
    expect(menu.map((item) => item.label)).toEqual(
      ['github.start_task', 'github.open_external', 'github.copy_url'].map((key) =>
        desktopText(locale, key as 'github.start_task' | 'github.open_external' | 'github.copy_url'),
      ),
    )
    menu[0]!.run()
    await menu[2]!.run()
    expect(events.splice(0)).toEqual(['notice Changed project', 'notice Could not copy to clipboard.'])
  }
})

import { expect, test } from 'bun:test'
import { desktopMessages } from '../scripts/desktop-messages'
import { desktopLocale, desktopText, findStatus, requestText } from './desktop-language'
import messages from './desktop-messages.json'

test('the bundled desktop strings match the Rust catalogs', async () => {
  // Regenerate with bun apps/one/scripts/desktop-messages.ts after catalog edits.
  expect(await desktopMessages()).toEqual(messages)
})

test('desktop preferences override the first system language using Rust locale rules', () => {
  expect(desktopLocale('english', 'ja-JP')).toBe('en')
  expect(desktopLocale('japanese', 'zh_CN')).toBe('ja')
  expect(desktopLocale('simplified-chinese', 'en')).toBe('zh-CN')
  expect(desktopLocale(undefined, 'ja_JP')).toBe('ja')
  expect(desktopLocale('system', 'zh-Hans-CN')).toBe('zh-CN')
  expect(desktopLocale('system', 'zh_SG')).toBe('zh-CN')
  expect(desktopLocale('system', 'zh-Hant-TW')).toBe('en')
  expect(desktopLocale('system')).toBe('en')
})

test('localized requests preserve literal provider text and fall back on unknown or incomplete keys', () => {
  const command = 'git show HEAD@{1} -- "%{tool} $&"'
  expect(requestText('ja', undefined, command)).toBe(command)
  expect(requestText('ja', { key: 'unknown.permission' }, command)).toBe(command)
  expect(requestText('ja', { key: 'constructor' }, command)).toBe(command)
  expect(requestText('ja', { key: 'permission.run_tool' }, command)).toBe(command)
  expect(requestText('ja', { key: 'permission.run_tool', args: { tool: command } }, command)).toBe(
    command + ' を実行しますか？',
  )
  expect(
    requestText('zh-CN', { key: 'session.agent_rename_request', args: { title: 'A {title}' } }, ''),
  ).toBe('将此任务重命名为“A {title}”？')
  expect(
    requestText(
      'en',
      { key: 'session.agent_archive_request_detail_reason', args: { tasks: 'X', reason: 'Y' } },
      '',
    ),
  ).toBe('The agent wants to archive X.\nReason: Y')
})

test('translated question progress and Computer Use scopes use the desktop catalog', () => {
  expect(desktopText('en', 'user_input.progress', { current: 1, total: 3 })).toBe('1 of 3')
  expect(desktopText('ja', 'user_input.progress', { current: 1, total: 3 })).toBe('1 / 3')
  expect(desktopText('zh-CN', 'user_input.next')).toBe('下一步')
  expect(requestText('ja', { key: 'computer_use.approval_existing_profile' }, '')).toContain(
    'Cookie',
  )
  expect(
    requestText('zh-CN', { key: 'computer_use.allow_control', args: { app: 'Finder' } }, ''),
  ).toBe('允许 Goddard 控制“Finder”吗？')
})

test('commit prompts preserve model names and distinguish the staged and all-files choices', () => {
  expect(desktopText('ja', 'commit.generates_with', { name: 'Codex CLI · GPT-5.6-Luna' }))
    .toBe('Codex CLI · GPT-5.6-Luna で生成')
  expect(desktopText('zh-CN', 'git_panel.commit_all', { count: 12 })).toBe('提交所有更改（12 个文件）')
  expect(desktopText('en', 'git_panel.commit_all_one')).toBe('Commit all changes (1 file)')
  expect(desktopText('ja', 'commit.include_unstaged')).toBe('ステージしていない変更を含める')
})

test('Find renders the active locale from the same live search state', () => {
  const result = { current: 1, total: 42, limited: true }
  expect(findStatus('en', '', result)).toBe('')
  expect(findStatus('ja', 'query')).toBe('検索中…')
  expect(findStatus('zh-CN', 'query', { current: null, total: 0, limited: false })).toBe('无结果')
  expect(findStatus('en', 'query', result)).toBe('2 of 42+')
  expect(findStatus('ja', 'query', result)).toBe('42+ 件中 2 件目')
  expect(findStatus('zh-CN', 'query', { ...result, limited: false })).toBe('2 / 42')
})

test('new task greetings keep the selectable project in each language’s word order', () => {
  const greeting = (locale: 'en' | 'ja' | 'zh-CN') =>
    desktopText(locale, 'onboarding.what_should_we_build_in') +
    'Atlas' +
    desktopText(locale, 'onboarding.question_mark')
  expect(greeting('en')).toBe('What should we build in\u00a0Atlas?')
  expect(greeting('ja')).toBe('Atlas\u00a0で何を作りましょうか？')
  expect(greeting('zh-CN')).toBe('想在\u00a0Atlas 中构建什么？')
  expect(desktopText('en', 'onboarding.what_should_we_build')).toBe('What should we build?')
})

test('temporary chat disclosure and task creation use the desktop locale', () => {
  expect(desktopText('en', 'command_palette.new_incognito_task')).toBe('New temporary chat')
  expect(desktopText('ja', 'session.incognito_disclosure_title')).toBe('一時チャットを開始しますか？')
  expect(desktopText('zh-CN', 'session.incognito_disclosure_continue')).toBe('继续使用临时聊天')
  for (const locale of ['ja', 'zh-CN'] as const) {
    for (const key of [
      'session.incognito_disclosure_description',
      'session.incognito_disclosure_memory',
      'session.incognito_disable',
      'commands.incognito_too_late',
      'commands.incognito_description',
      'project.browse_folders',
    ] as const) {
      expect(desktopText(locale, key)).not.toBe(desktopText('en', key))
    }
  }
})

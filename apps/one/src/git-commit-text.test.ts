import { expect, test } from 'bun:test'
import { commitBody, commitClipboardMessage } from './git-commit-text'
import { sidebarAge } from './sidebar-age'

test('hover and overview reflow paragraphs while copy keeps the original message', () => {
  const subject = 'Review #{path} with 日本語'
  const body = 'first line\r\nsecond\r\n\r\n  indented\nlast\n'
  expect(commitBody(body)).toBe('first line second\n\n  indented last')
  expect(commitClipboardMessage({ subject, body })).toBe(subject + '\n\n' + body.trim())
  expect(commitClipboardMessage({ subject, body: ' \n ' })).toBe(subject)
})

test('desktop ages use the selected language and saturate future author timestamps', () => {
  const now = 1730000000000
  const offsets = [-1, 59, 60, 3599, 3600, 86399, 86400, 172800]
  const ages = (locale: 'ja' | 'zh-CN') =>
    offsets.map((seconds) => sidebarAge(now - seconds * 1000, now, locale))
  expect(ages('ja')).toEqual([
    'たった今',
    'たった今',
    '1 分前',
    '59 分前',
    '1 時間前',
    '23 時間前',
    '1 日前',
    '2 日前',
  ])
  expect(ages('zh-CN')).toEqual([
    '刚刚',
    '刚刚',
    '1 分钟前',
    '59 分钟前',
    '1 小时前',
    '23 小时前',
    '1 天前',
    '2 天前',
  ])
})

import { expect, test } from 'bun:test'
import { appearanceRows } from './appearance-settings'
import { defaultFonts } from './desktop-font'
import { desktopText } from './desktop-language'
import {
  markdownPreview,
  restoreMarkdownPreview,
  setMarkdownPreview,
  showMarkdownPreview,
} from './markdown-preview-preference'

function fixture() {
  const values = new Map<string, string>()
  return {
    values,
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value)
    },
  }
}

test('Source and Preview share the existing viewer preference and honor the GPUI fallback', () => {
  const db = fixture()
  const key = 'goddard.one.file-markdown-preview:/fixture'
  db.values.set(key, 'false')
  restoreMarkdownPreview('local', '/fixture', true, db)
  expect(markdownPreview.enabled).toBe(false)
  setMarkdownPreview(true, db)
  expect(db.values.get(key)).toBe('true')
  restoreMarkdownPreview('local', '/fixture', false, db)
  expect(markdownPreview.enabled).toBe(true)
  restoreMarkdownPreview('other', '/different', false, db)
  expect(markdownPreview.enabled).toBe(false)
  db.values.set(key, 'invalid')
  restoreMarkdownPreview('local', '/fixture', true, db)
  expect(markdownPreview.enabled).toBe(true)
})

test('a directory-free preview keeps daemon owners separate and allows an unsaved edit to be retried', () => {
  const db = fixture()
  const fail = () => {
    throw new Error('unavailable')
  }
  restoreMarkdownPreview('one', null, true, { getItem: fail })
  setMarkdownPreview(false, { setItem: fail })
  expect(markdownPreview).toEqual({ enabled: false, unsaved: true })
  setMarkdownPreview(markdownPreview.enabled, db)
  expect(markdownPreview.unsaved).toBe(false)
  restoreMarkdownPreview('two', null, true, db)
  expect(markdownPreview.enabled).toBe(true)
  restoreMarkdownPreview('one', null, true, db)
  expect(markdownPreview.enabled).toBe(false)
})

test('targeted links show source until preview is chosen for that exact navigation', () => {
  for (const path of ['guide.MD', 'guide.markdown', 'guide.mdx', 'guide.mdown']) {
    expect(showMarkdownPreview(true, path)).toBe(true)
    expect(showMarkdownPreview(true, path, 'line')).toBe(false)
    expect(showMarkdownPreview(true, path, 'line', 'line')).toBe(true)
    expect(showMarkdownPreview(true, path, 'heading', 'line')).toBe(false)
    expect(showMarkdownPreview(false, path, 'line', 'line')).toBe(false)
  }
  expect(showMarkdownPreview(true, 'file.md.txt')).toBe(false)
})

test('localized transcript group and preview modes lead to the Markdown control', () => {
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    const query =
      desktopText(locale, 'settings.group_transcript') +
      ' ' +
      desktopText(locale, 'settings.markdown_files_preview')
    const rows = appearanceRows(locale, query, defaultFonts)
    expect(rows.map((row) => row.field)).toEqual(['markdown'])
    expect(rows[0]!.options).toEqual([
      { value: 'true', label: desktopText(locale, 'settings.markdown_files_preview') },
      { value: 'false', label: desktopText(locale, 'settings.markdown_files_source') },
    ])
  }
})

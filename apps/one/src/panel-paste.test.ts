import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { encodePanelLayout } from './panel-layout'
import {
  closePanelTab,
  dropStalePastes,
  openPanelTab,
  openPastedTab,
  type PanelTabs,
  type PastedTextTab,
} from './panel-tabs'

const scope = 'task:t'
const client = {} as WakuClient
const files = { scope, kind: 'files' as const, id: 'files:' + scope }
const empty: PanelTabs = { tabs: [], selected: {} }
function paste(id: string, reference = 'private-ref'): PastedTextTab {
  return {
    id,
    scope,
    kind: 'paste',
    label: 'Pasted text',
    client,
    attachment: {
      name: 'paste.txt',
      path: '/private/path',
      mention: 'private',
      is_dir: false,
      is_image: false,
      blob_reference: reference,
      pasted_text_preview: 'private text',
    },
    current: () => true,
    restoreFocus: () => {},
  }
}

test('a paste shares the strip and reopens without reordering or rereading the document', () => {
  const first = paste('first')
  const mixed = openPanelTab(openPastedTab(empty, first), files)
  const second = openPastedTab(mixed, paste('second', 'another'))
  const revisit = paste('unused')
  const reopened = openPastedTab(second, revisit)
  expect(reopened.tabs.map((item) => item.id)).toEqual(['first', files.id, 'second'])
  expect(reopened.selected[scope]).toBe('first')
  const tab = reopened.tabs[0]
  if (tab.kind !== 'paste') throw Error('missing paste')
  expect(tab.attachment).toBe(first.attachment)
  expect(tab.restoreFocus).toBe(revisit.restoreFocus)
  expect(closePanelTab(reopened, tab).selected[scope]).toBe(files.id)
  expect(closePanelTab(second, second.tabs[2]).selected[scope]).toBe(files.id)
})

test('paste ownership includes client, path, reference and task, and expired visits drop their previews', () => {
  let live = true
  const first = { ...paste('first'), current: () => live }
  const second = { ...paste('other-host'), client: {} as WakuClient }
  const third = { ...paste('other-task'), scope: 'task:other' }
  const fourth = paste('other-path')
  fourth.attachment.path = '/elsewhere'
  const mixed = [first, second, third, fourth].reduce(openPastedTab, openPanelTab(empty, files))
  expect(mixed.tabs).toHaveLength(5)
  expect(mixed.selected[third.scope]).toBe(third.id)
  expect(dropStalePastes(mixed)).toBe(mixed)
  live = false
  const cleaned = dropStalePastes(mixed)
  expect(cleaned.tabs.map((tab) => tab.id)).toEqual([files.id, second.id, third.id, fourth.id])
  expect(openPastedTab(cleaned, first)).toBe(cleaned)
  expect(dropStalePastes({ ...mixed, selected: { [scope]: first.id } }).selected[scope]).toBe(
    files.id,
  )
})

test('panel persistence omits paste metadata and remaps mixed tab selection', () => {
  const owner = {
    scope,
    task: 't',
    treeScope: 'host',
    storageScope: 'host',
    cwd: '/repo',
    local: true,
  }
  const mixed = openPanelTab(openPastedTab(empty, paste('private-tab')), files)
  const encoded = encodePanelLayout(owner, mixed.tabs, files.id, undefined)
  expect(JSON.parse(encoded)).toEqual({
    visible: true,
    git_panel_open: false,
    surfaces: ['files'],
    active_surface: 0,
  })
  expect(encodePanelLayout(owner, mixed.tabs, 'private-tab', undefined)).not.toContain('private')
})

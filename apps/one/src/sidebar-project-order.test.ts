import { expect, test } from 'bun:test'
import { savedProjectOrder, sidebarProjectGroups } from './sidebar-project-order'

const projects = [
  { id: 'older', starred: false },
  { id: 'star', starred: true },
  { id: 'new', starred: false },
  { id: 'empty', starred: false },
  { id: 'second-star', starred: true },
]
const activity = new Map([
  ['older', 2],
  ['star', 1],
  ['new', 4],
  ['second-star', 3],
])
function groups(order: string[], chats = true, remote = true) {
  return sidebarProjectGroups(projects, order, (id) => activity.get(id) ?? 0, chats, remote).map(
    (entry) => (typeof entry === 'string' ? entry : entry.id),
  )
}

test('GPUI manual order preserves Chats and orders starred projects within their own tier', () => {
  const state = Object.freeze({
    sidebar_project_ordering: 'manual',
    sidebar_project_order: Object.freeze(['older', 'removed', 'chats', 'star', 'new']),
  })
  expect(groups(savedProjectOrder(state).projectOrder)).toEqual([
    'star',
    'second-star',
    'older',
    'chats',
    'new',
    'empty',
    'remote',
  ])
  expect(projects[0]?.id).toBe('older')
})

test('recent order ignores stale manual positions and keeps Chats below remote groups', () => {
  for (const state of [
    {},
    { sidebar_project_ordering: 'recent', sidebar_project_order: ['older', 'chats'] },
    { sidebar_project_ordering: 'manual', sidebar_project_order: 'older' },
  ]) {
    const saved = savedProjectOrder(state)
    expect(groups(saved.projectOrdering === 'manual' ? saved.projectOrder : [])).toEqual([
      'second-star',
      'star',
      'new',
      'older',
      'empty',
      'remote',
      'chats',
    ])
  }
})

test('unknown, duplicate and host-scoped positions cannot add or hide sidebar groups', () => {
  const { projectOrder: order } = savedProjectOrder({
    sidebar_project_ordering: 'manual',
    sidebar_project_order: [
      'older',
      { hostId: 'east', id: 'new' },
      null,
      'empty',
      'older',
      'remote',
    ],
  })
  expect(groups(order)).toEqual(['second-star', 'star', 'empty', 'older', 'new', 'remote', 'chats'])
  expect(groups(order, false, false)).toEqual(['second-star', 'star', 'empty', 'older', 'new'])
  expect(sidebarProjectGroups([], ['chats'], () => 0, true, false)).toEqual(['chats'])
})

import { expect, test } from 'bun:test'
import {
  readDesktopTaskSelection,
  readDesktopTaskProject,
  writeDesktopTaskProject,
  readRemoteDesktopSelection,
  writeRemoteDesktopSelection,
  restorableDesktopTask,
  writeDesktopTaskSelection,
} from './desktop-task-selection'

const task = { id: 'task', messages: [], turns: [], detail_loaded: false }

function storageFixture() {
  const values = new Map<string, string>()
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value) },
  }
}

test('a fresh One scope restores the Rust selection and an explicit clear supersedes it', () => {
  const storage = storageFixture()
  const legacy = () => ({ app_state_version: 1, selected_session: task.id })
  expect(readDesktopTaskSelection(storage, 'preview-a', [task], legacy)).toBe(task.id)
  writeDesktopTaskSelection(storage, 'preview-a', null)
  expect(readDesktopTaskSelection(storage, 'preview-a', [task], legacy)).toBeNull()
  expect(readDesktopTaskSelection(storage, 'preview-b', [task], legacy)).toBe(task.id)
  writeDesktopTaskSelection(storage, 'preview-b', task.id)
  expect(readDesktopTaskSelection(storage, 'preview-b', [task])).toBe(task.id)
  expect(readDesktopTaskSelection(storage, 'preview-a', [task])).toBeNull()
})

test('missing, archived, private and unstarted tasks are ineligible for restoration', () => {
  expect(restorableDesktopTask([], task.id)).toBeNull()
  expect(restorableDesktopTask([{ ...task, incognito: true }], task.id)).toBeNull()
  expect(restorableDesktopTask([{ ...task, archived_at: 1 }], task.id)).toBeNull()
  expect(restorableDesktopTask([{ ...task, detail_loaded: true }], task.id)).toBeNull()
  expect(readDesktopTaskSelection(storageFixture(), 'preview', [task], () => ({
    app_state_version: 99, selected_session: task.id,
  }))).toBeNull()
})

test('remote task selections persist only in their desktop scope and cannot become local task IDs', () => {
  const storage = storageFixture()
  const remote = { hostId: 'remote', scope: 'remote-terminal-v1:' + 'a'.repeat(64), taskId: task.id }
  writeRemoteDesktopSelection(storage, 'preview-a', remote)
  expect(readRemoteDesktopSelection(storage, 'preview-a')).toEqual(remote)
  expect(readRemoteDesktopSelection(storage, 'preview-b')).toBeNull()
  expect(readDesktopTaskSelection(storage, 'preview-a', [task])).toBeNull()
  writeDesktopTaskSelection(storage, 'preview-a', task.id)
  expect(readRemoteDesktopSelection(storage, 'preview-a')).toBeNull()
  expect(readDesktopTaskSelection(storage, 'preview-a', [task])).toBe(task.id)
})

test('the last task project is scoped and validated independently of the selected task', () => {
  const storage = storageFixture()
  const projects = [{ id: 'legacy-project' }, { id: 'new-project' }]
  const legacy = () => ({ app_state_version: 1, selected_project: 'legacy-project' })
  expect(readDesktopTaskProject(storage, 'preview-a', projects, legacy)).toBe('legacy-project')
  writeDesktopTaskProject(storage, 'preview-a', 'new-project')
  writeDesktopTaskSelection(storage, 'preview-a', null)
  expect(readDesktopTaskProject(storage, 'preview-a', projects, legacy)).toBe('new-project')
  expect(readDesktopTaskProject(storage, 'preview-b', projects, legacy)).toBe('legacy-project')
  expect(readDesktopTaskProject(storage, 'preview-a', [projects[0]!], legacy)).toBeNull()
})

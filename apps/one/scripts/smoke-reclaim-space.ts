import { existsSync } from 'node:fs'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import type { WakuClient } from '@waku/client'
import { newTask, prepareNewTask } from '../src/new-task'
import { inspectReclaimSpace, reclaimSpace } from '../src/reclaim-space'

export async function checkReclaimSpace(client: WakuClient, projectId: string, checkout: string, data: string) {
  const generated = join(checkout, 'node_modules')
  const tracked = join(checkout, 'unstaged.txt')
  const trackedContents = await readFile(tracked, 'utf8')
  await mkdir(generated)
  await writeFile(join(checkout, '.gitignore'), 'node_modules/\n')
  await writeFile(join(generated, 'reproducible'), 'generated content\n')
  await writeFile(join(checkout, 'keep-reclaim-fixture.txt'), 'untracked work\n')
  const { task, messageId } = prepareNewTask(newTask(projectId), 'Retain this transcript')
  const old = Math.floor(Date.now() / 1000) - 72 * 3600
  task.status = 'idle'
  task.created_at = task.updated_at = task.last_reply_at = old
  task.turns = task.turns.map((turn) => ({ ...turn, status: 'completed', completed_at: old }))
  task.workspace = { kind: 'worktree', path: checkout, name: 'reclaim-worktree' }
  const saved = await client.request({
    type: 'saveTaskState', projects: [], sessions: [task], liveSessionIds: [task.id], sessionTails: [],
  })
  if (saved.type !== 'taskStateSaved') throw new Error('Could not save the reclaim fixture task.')
  const scratch = join(data, 'scratch', task.id, 'fixture')
  await mkdir(scratch, { recursive: true })
  await writeFile(join(scratch, 'reproducible'), 'scratch content\n')
  const preview = await inspectReclaimSpace(client, [task], null, () => client.connected)
  if (preview.length !== 1 ||
      !preview[0]?.paths.some((row) => row.path === generated) || !preview[0]?.scratch?.bytes ||
      !existsSync(generated) || !existsSync(scratch))
    throw new Error('Reclaim inspection did not list both fixture locations without deleting them.')
  const result = await reclaimSpace(client, preview, () => null, () => client.connected)
  const hydrated = await client.request({ type: 'hydrateSession', sessionId: task.id })
  if (!result.bytes || result.failures.length || existsSync(generated) || existsSync(scratch) ||
      await readFile(tracked, 'utf8') !== trackedContents ||
      await readFile(join(checkout, 'keep-reclaim-fixture.txt'), 'utf8') !== 'untracked work\n' ||
      hydrated.type !== 'session' ||
      !hydrated.session?.messages.some((message) => message.id === messageId))
    throw new Error(`Reclaim did not preserve tracked files and history: ${result.failures.join(', ')}`)
}

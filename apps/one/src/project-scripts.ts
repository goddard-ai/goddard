import type { AgentSession, CustomCommand, Project, WakuClient } from '@waku/client'
import { readWorkspaceFileForCopy } from './workspace-tree-actions-core'

export type ProjectScript = {
  name: string
  command: string
  detail: string
  source: 'package.json' | 'Makefile' | 'just'
}

function shellWord(name: string) {
  return name && !/[^A-Za-z0-9@%_+=:,./-]/.test(name) ? name : "'" + name.replaceAll("'", "'\\''") + "'"
}

export function projectScriptCommand(script: ProjectScript): CustomCommand {
  return {
    id: crypto.randomUUID(),
    name: script.name,
    icon: script.source === 'package.json' ? 'package' : script.source === 'Makefile' ? 'wrench' : 'terminal',
    script: script.command,
    close_on_success: false,
  }
}

function packageScripts(contents: string, runner: string): ProjectScript[] {
  let value: unknown
  try {
    value = JSON.parse(contents)
  } catch {
    return []
  }
  if (!value || typeof value !== 'object' || !('scripts' in value)) return []
  const { scripts } = value
  if (!scripts || typeof scripts !== 'object' || Array.isArray(scripts)) return []
  return Object.entries(scripts).sort(([left], [right]) => left < right ? -1 : Number(left > right))
    .map(([name, detail]) => ({
      name, command: `${runner} run ${shellWord(name)}`,
      detail: typeof detail === 'string' ? detail.trim() : '',
      source: 'package.json',
    }))
}

function makeTargets(contents: string) {
  const targets = new Set<string>()
  for (const line of contents.split(/\r?\n/)) {
    const rule = /^([^\s#:][^:]*):(?!=|:=)/.exec(line)
    if (!rule) continue
    for (const name of rule[1]!.split(/\s+/)) {
      if (/^[A-Za-z0-9_]/.test(name) && !/[%$()]/.test(name)) targets.add(name)
    }
  }
  return Array.from(targets)
}

function justRecipes(contents: string) {
  const recipes = new Set<string>()
  for (const line of contents.split(/\r?\n/)) {
    if (/^(?:set|unset|alias|mod|import|export) /.test(line)) continue
    const recipe = /^@?([A-Za-z_][A-Za-z0-9_-]*)[^:]*:(?!=)/.exec(line)
    if (recipe) recipes.add(recipe[1]!)
  }
  return Array.from(recipes)
}

/** The listing supplies lockfile names without reading the lockfile bodies. */
export async function discoverProjectScripts(client: WakuClient, root: string): Promise<ProjectScript[]> {
  const reply = await client.request({
    type: 'workspace',
    operation: { type: 'browseDirectory', path: root },
  })
  if (reply.type !== 'workspace' || reply.result.type !== 'directory')
    throw new Error('Could not list project scripts.')
  const files = new Set(reply.result.entries.filter((entry) => !entry.isDir).map((entry) => entry.name))
  async function readFirst(names: string[]) {
    for (const name of names) {
      if (!files.has(name)) continue
      try {
        return await readWorkspaceFileForCopy(client, root, name)
      } catch {
        if (!client.connected) throw new Error('The project daemon disconnected.')
      }
    }
    return ''
  }
  const runner = files.has('bun.lock') || files.has('bun.lockb') ? 'bun'
    : files.has('pnpm-lock.yaml') ? 'pnpm'
      : files.has('yarn.lock') ? 'yarn' : 'npm'
  const [manifest, makefile, justfile] = await Promise.all([
    readFirst(['package.json']),
    readFirst(['GNUmakefile', 'makefile', 'Makefile']),
    readFirst(['justfile', '.justfile']),
  ])
  return [
    ...packageScripts(manifest, runner),
    ...makeTargets(makefile).map((name): ProjectScript =>
      ({ name, command: 'make ' + shellWord(name), detail: '', source: 'Makefile' })),
    ...justRecipes(justfile).map((name): ProjectScript =>
      ({ name, command: 'just ' + shellWord(name), detail: '', source: 'just' })),
  ]
}

export type ScriptLocation = { name: string; path: string; owner?: string }

export async function projectScriptLocations(
  client: WakuClient,
  project: Pick<Project, 'id' | 'path'>,
  selected: AgentSession | undefined,
  sessions: readonly AgentSession[],
): Promise<ScriptLocation[]> {
  const task = selected?.project_id === project.id && !selected.boss_managed ? selected : null
  const workspace = task?.workspace
  const taskWorktree = workspace?.kind === 'worktree' && !workspace.adoptedBy ? workspace : null
  const locations: ScriptLocation[] = taskWorktree
    ? [{ name: taskWorktree.name || 'Task worktree', path: taskWorktree.path, owner: task!.id }]
    : []
  locations.push({ name: 'Local checkout', path: project.path,
    owner: task && (!workspace || workspace.kind === 'local') ? task.id : undefined })
  const reply = await client.request({
    type: 'workspace', operation: { type: 'listWorktrees', cwd: project.path, skip_status: true },
  })
  if (reply.type !== 'workspace' || reply.result.type !== 'repoWorktrees' || !reply.result.entries) return locations
  const main = reply.result.entries.find((row) => row.isMain)
  const relative = main && project.path.startsWith(main.path + '/') ? project.path.slice(main.path.length) : ''
  const managed = main?.path.replace(/\/([^/]+)$/, '/worktrees/$1')
  for (const row of reply.result.entries) {
    const path = row.path + relative
    if (row.isMain || locations.some((location) => location.path === path) ||
        (managed && (row.path === managed || row.path.startsWith(managed + '/'))) ||
        sessions.some((session) => session.workspace?.kind === 'worktree' &&
          (session.workspace.path === row.path || session.workspace.path.startsWith(row.path + '/'))))
      continue
    locations.push({ name: row.branch || row.path.split('/').at(-1) || row.path, path })
  }
  return locations
}

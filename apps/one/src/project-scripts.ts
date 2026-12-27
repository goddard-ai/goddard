import { restoredDirectory } from './terminal-relaunch'
import { localCheckoutKey } from './local-checkout'
import type { AgentSession, CustomCommand, Project, RepoWorktree, WakuClient } from '@waku/client'
import { readWorkspaceFileForCopy } from './workspace-tree-actions-core'

export type ProjectScript = {
  name: string
  command: string
  detail: string
  source: 'package.json' | 'Makefile' | 'just'
}

function shellWord(name: string) {
  return name && !/[^A-Za-z0-9@%_+=:,./-]/.test(name)
    ? name
    : "'" + name.replaceAll("'", "'\\''") + "'"
}

export function projectScriptCommand(script: ProjectScript | string): CustomCommand {
  if (typeof script === 'string') {
    if (!script.trim()) throw new Error('Enter a shell command.')
    return { id: crypto.randomUUID(), icon: 'terminal', script, close_on_success: false }
  }
  return {
    id: crypto.randomUUID(),
    name: script.name,
    icon:
      script.source === 'package.json'
        ? 'package'
        : script.source === 'Makefile'
          ? 'wrench'
          : 'terminal',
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
  return Object.entries(scripts)
    .sort(([left], [right]) => (left < right ? -1 : Number(left > right)))
    .map(([name, detail]) => ({
      name,
      command: `${runner} run ${shellWord(name)}`,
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
export async function discoverProjectScripts(
  client: WakuClient,
  root: string,
): Promise<ProjectScript[]> {
  const reply = await client.request({
    type: 'workspace',
    operation: { type: 'browseDirectory', path: root },
  })
  if (reply.type !== 'workspace' || reply.result.type !== 'directory')
    throw new Error('Could not list project scripts.')
  const files = new Set(
    reply.result.entries.filter((entry) => !entry.isDir).map((entry) => entry.name),
  )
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
  const runner =
    files.has('bun.lock') || files.has('bun.lockb')
      ? 'bun'
      : files.has('pnpm-lock.yaml')
        ? 'pnpm'
        : files.has('yarn.lock')
          ? 'yarn'
          : 'npm'
  const [manifest, makefile, justfile] = await Promise.all([
    readFirst(['package.json']),
    readFirst(['GNUmakefile', 'makefile', 'Makefile']),
    readFirst(['justfile', '.justfile']),
  ])
  return [
    ...packageScripts(manifest, runner),
    ...makeTargets(makefile).map((name): ProjectScript => ({
      name,
      command: 'make ' + shellWord(name),
      detail: '',
      source: 'Makefile',
    })),
    ...justRecipes(justfile).map((name): ProjectScript => ({
      name,
      command: 'just ' + shellWord(name),
      detail: '',
      source: 'just',
    })),
  ]
}

export type ScriptLocation = { name: string; path: string; owner?: string }

export async function projectScriptLocations(
  client: WakuClient,
  project: Pick<Project, 'id' | 'path'>,
  selected: AgentSession | undefined,
  sessions: readonly AgentSession[],
): Promise<ScriptLocation[]> {
  const entries = await listScriptWorktrees(client, project.path)
  const locations = scriptLocations(entries, project, selected, sessions)
  // Git lists the repository root even when a branch lacks the project subdirectory.
  // Bound concurrent directory reads and preserve the picker order.
  const available: ScriptLocation[] = []
  for (let i = 0; i < locations.length; i += 4) {
    const batch = locations.slice(i, i + 4)
    const valid = await Promise.all(
      batch.map((row) => scriptDirectoryAvailable(client, project.path, row)),
    )
    available.push(...batch.filter((_, index) => valid[index]))
  }
  return available
}

export async function scriptDirectoryAvailable(
  client: WakuClient,
  root: string,
  row: ScriptLocation,
) {
  if (row.owner || row.path === root) return true
  // A missing directory must never redirect a script into the main checkout.
  return (await restoredDirectory(client, row.path, root)) === row.path
}

export async function listScriptWorktrees(client: WakuClient, cwd: string) {
  const reply = await client.request({
    type: 'workspace',
    operation: { type: 'listWorktrees', cwd, skip_status: true },
  })
  return reply.type === 'workspace' && reply.result.type === 'repoWorktrees'
    ? (reply.result.entries ?? [])
    : []
}

export function scriptLocations(
  entries: readonly RepoWorktree[],
  project: Pick<Project, 'id' | 'path'>,
  selected: AgentSession | undefined,
  sessions: readonly AgentSession[],
): ScriptLocation[] {
  const task = selected?.project_id === project.id && !selected.boss_managed ? selected : null
  const workspace = task?.workspace
  const taskWorktree = workspace?.kind === 'worktree' && !workspace.adoptedBy ? workspace : null
  const locations: ScriptLocation[] = taskWorktree
    ? [{ name: taskWorktree.name || 'Task worktree', path: taskWorktree.path, owner: task!.id }]
    : []
  locations.push({
    name: 'Local checkout',
    path: project.path,
    owner: task && (!workspace || workspace.kind === 'local') ? task.id : undefined,
  })
  const main = entries.find((row) => row.isMain)
  const root = main && localCheckoutKey(main.path)
  const local = localCheckoutKey(project.path)
  const relative = root && local.startsWith(root + '/') ? local.slice(root.length) : ''
  const managed = root?.replace(/\/([^/]+)$/, '/worktrees/$1')
  const bound = sessions.flatMap((session) =>
    session.workspace?.kind === 'worktree' ? [localCheckoutKey(session.workspace.path)] : [],
  )
  for (const row of entries) {
    const path = row.path + relative
    const checkout = localCheckoutKey(row.path)
    if (
      row.isMain ||
      locations.some((location) => localCheckoutKey(location.path) === checkout + relative) ||
      (managed && (checkout === managed || checkout.startsWith(managed + '/'))) ||
      bound.some((item) => item === checkout || item.startsWith(checkout + '/'))
    )
      continue
    locations.push({ name: row.branch || row.path.split('/').at(-1) || row.path, path })
  }
  return locations
}

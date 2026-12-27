import { desktopText, type DesktopLocale } from './desktop-language'
import { isWindowsWorkspacePath } from './file-finder-search'
import { isProjectlessPath } from './projectless'

export type ProjectName = (id: string, hostId?: string) => string | undefined

export type ProjectCatalog = {
  hostId?: string
  projects: readonly { id: string; name: string; path: string }[]
  projectlessRoot?: string | null
}

function ancestors(path: string) {
  const normalized = isWindowsWorkspacePath(path) ? path.replaceAll('\\', '/') : path
  const parts = normalized.split('/').filter((part) => part && part !== '.')
  parts.pop()
  if (normalized.startsWith('/')) parts.unshift('/')
  return parts
}

// Match Project::resolve_display_names across the merged daemon catalogs.
// A group grows by one parent at a time, keeping daemon-assigned names.
export function projectDisplayNames(catalogs: ProjectCatalog[], locale: DesktopLocale) {
  const labels = new Map<string, string>()
  const groups = new Map<string, Map<string, string[]>>()
  const key = (id: string, hostId?: string) => JSON.stringify([hostId, id])
  for (const { hostId, projects, projectlessRoot } of catalogs) {
    for (const { id, name, path } of projects) {
      const owner = key(id, hostId)
      if (isProjectlessPath(path, projectlessRoot)) {
        labels.set(owner, desktopText(locale, 'project.no_project_name'))
        continue
      }
      let paths = groups.get(name)
      if (!paths) {
        paths = new Map()
        groups.set(name, paths)
      }
      const owners = paths.get(path) ?? []
      owners.push(owner)
      paths.set(path, owners)
    }
  }
  for (const [name, paths] of groups) {
    if (paths.size === 1) {
      for (const owners of paths.values()) for (const owner of owners) labels.set(owner, name)
      continue
    }
    const rows = Array.from(paths, ([path, owners]) => ({ parents: ancestors(path), owners }))
    for (let depth = 1; ; depth++) {
      const names = rows.map(({ parents }) =>
        [...parents.slice(-depth), name].join('/').replace(/^\/\//, '/'),
      )
      if (new Set(names).size < rows.length && rows.some((row) => row.parents.length > depth))
        continue
      rows.forEach(({ owners }, index) => {
        for (const owner of owners) labels.set(owner, names[index]!)
      })
      break
    }
  }
  return (id: string, hostId?: string) => labels.get(key(id, hostId))
}

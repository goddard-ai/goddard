export function terminalCardHeight(height: number) {
  return Math.min(340, Math.max(220, height * 0.4))
}

export function terminalCardLocation(
  cwd: string,
  projects: readonly { path: string; name: string }[],
) {
  let anchor: { path: string; name: string } | undefined
  for (const project of projects) {
    if (
      (cwd === project.path || cwd.startsWith(project.path + '/')) &&
      (!anchor || project.path.length > anchor.path.length)
    )
      anchor = project
  }
  if (!anchor) return cwd.split('/').filter(Boolean).at(-1) ?? '/'
  const parts = cwd.slice(anchor.path.length).split('/').filter(Boolean)
  const root = anchor.name || anchor.path.split('/').at(-1) || '/'
  const label = [root, ...parts].join('/')
  if (Array.from(label).length <= 32 || parts.length < 2) return label
  while (parts.length > 1) {
    parts.shift()
    if (Array.from([root, '…', ...parts].join('/')).length <= 32) break
  }
  return [root, '…', ...parts].join('/')
}

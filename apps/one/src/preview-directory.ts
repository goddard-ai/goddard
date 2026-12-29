// macOS normally compares file names case-insensitively. Be conservative on
// case-sensitive volumes too, including when a parent is a symlink.
export function previewDirectory(
  directory: string | undefined,
  home: string | undefined | null,
  resolve: (path: string) => string | null,
) {
  if (!directory?.startsWith('/') || !home || directory.split('/').includes('..')) return null
  const path = resolve(directory)
  if (!path || path === '/') return null
  const candidate = path.normalize().toLowerCase()
  const user = resolve(home)?.normalize().toLowerCase()
  if (!user || candidate === user) return null
  for (const name of [
    '.goddard',
    '.waku',
    'Library/Application Support/Goddard',
    'Library/Application Support/Goddard Debug',
    'Library/Application Support/Waku',
    'Library/Application Support/Waku Debug',
  ]) {
    const protectedPath = resolve(`${home}/${name}`)?.normalize().toLowerCase()
    if (!protectedPath || candidate === protectedPath || candidate.startsWith(protectedPath + '/'))
      return null
  }
  return path
}

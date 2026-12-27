export function abbreviateHomePath(cwd: string, home: string | null) {
  const normalizedHome = home?.replace(/\/+$/, '') || (home === '/' ? '/' : null)
  return normalizedHome && cwd === normalizedHome
    ? '~'
    : normalizedHome && cwd.startsWith(normalizedHome === '/' ? '/' : normalizedHome + '/')
      ? '~' + (normalizedHome === '/' ? cwd : cwd.slice(normalizedHome.length))
      : cwd
}

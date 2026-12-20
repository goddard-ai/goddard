/** Match the desktop's new setting, legacy fallback, and build-specific default. */
export function githubReferencesEnabled(
  value: { github_references_enabled?: unknown; github_enabled?: unknown },
  development: boolean,
) {
  return typeof value.github_references_enabled === 'boolean'
    ? value.github_references_enabled
    : typeof value.github_enabled === 'boolean'
      ? value.github_enabled
      : development
}

/** The filename stem and slash command, using the desktop's naming rules. */
export function promptTemplateName(name: string): string {
  return name.trim().toLowerCase().replace(/[^a-z0-9]+/g, '-')
    .replace(/^-|-$/g, '').slice(0, 48).replace(/-$/, '')
}

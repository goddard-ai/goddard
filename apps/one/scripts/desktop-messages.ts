// Compile the ported surfaces from the same catalogs as the Rust desktop.
// Keep YAML parsing and filesystem reads out of the native runtime.
const keys = [
  'common.cancel',
  'git_panel.sync_changes',
  'git_panel.syncing_rebase',
  'git_panel.syncing_merge',
  'git_panel.aborting',
  'git_panel.commit',
  'git_panel.push_changes',
  'git_panel.nothing_staged',
  'git_panel.nothing_staged_description',
  'git_panel.commit_all_one',
  'git_panel.commit_all',
  'a11y.answer',
  'archive.confirm_title_named',
  'common.deny',
  'session.archive',
  'computer_use.allow_for_task',
  'computer_use.always_allow_app',
  'computer_use.allow_control',
]

export async function desktopMessages() {
  const read = async (name: string) =>
    Bun.YAML.parse(
      await Bun.file(new URL('../../../locales/' + name + '.yml', import.meta.url)).text(),
    ) as Record<string, unknown>
  const [app, ja, zh] = await Promise.all([read('app'), read('ja'), read('zh-CN')])
  const catalog: Record<string, Record<string, string>> = {}
  for (const key of Object.keys(app)) {
    if (
      !keys.includes(key) &&
      !/^(commit\.|permission\.|user_input\.|session\.agent_(rename|archive)_|computer_use\.approval_)/.test(
        key,
      )
    )
      continue
    const en = (app[key] as { en: string }).en
    const japanese = ja[key]
    const chinese = zh[key]
    if (typeof en !== 'string' || typeof japanese !== 'string' || typeof chinese !== 'string')
      throw new Error('Incomplete desktop translation for ' + key)
    catalog[key] = { en, ja: japanese, 'zh-CN': chinese }
  }
  return catalog
}

if (import.meta.main) {
  const messages = await desktopMessages()
  await Bun.write(
    new URL('../src/desktop-messages.json', import.meta.url),
    JSON.stringify(messages, null, 2) + '\n',
  )
}

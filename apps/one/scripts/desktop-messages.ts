// Compile the ported surfaces from the same catalogs as the Rust desktop.
// Keep YAML parsing and filesystem reads out of the native runtime.
const keys = [
  'common.close',
  'project.no_project_name',
  'files.open_on_github',
  'files.show_tree',
  'files.hide_tree',
  'files.resize_tree',
  'files.workspace_files',
  'files.loading',
  'files.loading_file',
  'files.file_unavailable',
  'files.preview_image',
  'files.preview_markdown',
  'files.preview_wireframe',
  'files.edit_markdown_source',
  'diff.no_changes',
  'diff.loading',
  'diff.expand_all_files',
  'diff.collapse_all_files',
  'git_panel.files',
  'git_panel.view_on_github',
  'git_panel.open_file_in',
  'sidebar.just_now',
  'sidebar.minutes_ago',
  'sidebar.hours_ago',
  'sidebar.days_ago',
  'git_panel.unpushed',
  'git_panel.copy_commit_hash',
  'git_panel.copy_commit_message',
  'git_panel.open_commit_diff',
  'common.retry',
  'activity.loading',
  'sync.behind_one',
  'sync.behind_many',
  'sync.ahead_one',
  'sync.ahead_many',
  'git_panel.commits',
  'git_panel.search_commits',
  'git_panel.clear_search',
  'git_panel.search_default_base',
  'git_panel.search_all_refs',
  'git_panel.searching_commits',
  'git_panel.search_failed',
  'git_panel.no_matching_commits',
  'git_panel.search_more',
  'git_panel.no_commits',
  'git_panel.up_to_date',
  'git_panel.not_a_repository',
  'common.cancel',
  'errors.remote_host_path',
  'common.copied',
  'files.open_in',
  'files.open_with',
  'files.save_as',
  'files.copy_path',
  'files.copy_file_contents',
  'files.copy_contents_failed',
  'files.save_as_failed',
  'common.reveal_in_finder',
  'git_panel.changes',
  'git_panel.staged',
  'git_panel.stage',
  'git_panel.unstage',
  'git_panel.open_changes',
  'git_panel.open_file',
  'git_panel.open_file_head',
  'git_panel.stage_changes',
  'git_panel.unstage_changes',
  'git_panel.add_to_gitignore',
  'git_panel.reveal_in_files',
  'git_panel.discard_changes',
  'git_panel.discard_title',
  'git_panel.discard_description',
  'git_panel.discard_confirm',
  'git_panel.discard_untracked_title',
  'git_panel.discard_untracked_description',
  'git_panel.discard_untracked_confirm',
  'git_panel.sync_changes',
  'git_panel.syncing_rebase',
  'git_panel.syncing_merge',
  'git_panel.aborting',
  'git_panel.rebase_conflict',
  'git_panel.merge_conflict',
  'git_panel.conflict_description',
  'git_panel.resolve_in_chat',
  'git_panel.merge_instead',
  'git_panel.abort_rebase',
  'git_panel.abort_merge',
  'git_panel.resolve_rebase_prompt',
  'git_panel.resolve_merge_prompt',
  'git_panel.resolve_land_rebase_prompt',
  'git_panel.resolve_land_merge_prompt',
  'git_panel.rebase_onto_conflict_description',
  'git_panel.resolve_rebase_onto_prompt',
  'git_panel.resolve_merge_onto_prompt',
  'git_panel.auto_resolving_in_chat',
  'git_panel.auto_resolving_rebase_in_chat',
  'git_panel.commit',
  'git_panel.land_queue',
  'git_panel.land_queue_submit',
  'git_panel.land_queue_more',
  'git_panel.land_onto',
  'git_panel.landing',
  'git_panel.landing_onto',
  'git_panel.landed',
  'git_panel.already_landed',
  'git_panel.land_confirm_title',
  'git_panel.land_confirm_description',
  'git_panel.land_confirm_description_one',
  'git_panel.land_requesting',
  'git_panel.land_queued_next',
  'git_panel.land_queued_position',
  'git_panel.land_cancel_queued',
  'git_panel.land_canceling',
  'git_panel.land_canceled',
  'git_panel.land_status_unavailable',
  'git_panel.land_refresh_status',
  'git_panel.land_conflict_description',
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

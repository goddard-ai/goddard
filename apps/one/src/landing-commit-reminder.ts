import { desktopText, type DesktopLocale } from './desktop-language'
import { atomPayloadContent, type AgentSession } from '@waku/client'
import { sendToWorktreeOwner, type LandingOwner, type OwnerDelivery } from './auto-resolve-landing'
import { beginGitOperation, watchGitCheckout } from './git-operation'
import { remoteGitOwnerMatches } from './remote-git-owner'

function needsReminder(owner: AgentSession) {
  const last = owner.messages.at(-1)
  if (!last) return true
  if (last.notice?.type === 'landed' && last.notice.commits.length) return false
  const text = atomPayloadContent(last.display_content ?? last.content, last.atoms)
  // Scan plain provider text, including code blocks, but exclude UUIDs and other hyphenated IDs.
  const plain = text.replace(/\b[a-f\d]+(?:-[a-f\d]+)+\b/gi, ' ')
  return !/\b[a-f\d]{7,40}\b/i.test(plain)
}

export async function remindAfterLanding(
  owner: LandingOwner,
  storage: Storage,
  delivery: OwnerDelivery,
  locale: DesktopLocale = 'en',
) {
  const { scope, landingTaskId } = owner
  const { client, daemon, cwd, remoteOwner } = scope
  const checkout = JSON.stringify([daemon, cwd])
  const finish = beginGitOperation(checkout)
  if (!finish) return false
  const visit = watchGitCheckout(
    client,
    () =>
      client.connected &&
      scope.current() &&
      (remoteOwner === undefined ||
        (!!remoteOwner && remoteGitOwnerMatches(storage, checkout, remoteOwner))),
  )
  async function dirty() {
    if (!visit.current()) return false
    const reply = await client.request(
      {
        type: 'workspace',
        operation: { type: 'inspectCheckoutStatus', cwd, base: null },
      },
      landingTaskId,
    )
    return (
      visit.current() &&
      reply.type === 'workspace' &&
      reply.result.type === 'checkoutStatus' &&
      reply.result.status?.uncommitted_changes === true
    )
  }
  try {
    if (!(await dirty())) return false
    return await sendToWorktreeOwner(
      client,
      cwd,
      landingTaskId,
      desktopText(locale, 'git_panel.already_landed_commit_prompt'),
      delivery,
      visit.current,
      async () => {
        if (!(await dirty())) throw new Error('The worktree changed before the commit reminder.')
      },
      owner,
      needsReminder,
    )
  } finally {
    visit.stop()
    finish()
  }
}

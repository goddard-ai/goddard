import type { AgentSession } from '@waku/client'
import { composerMatcher, resolveShortcut } from './composer-shortcuts'
import { shortcutLabel } from './shortcut-sequence'

// Keep the provider instructions identical to src/app/composer.rs.
export const doubleCheckPrompt =
  "Double check the parent task's current position. Read its relevant transcript and identify the strongest reasonable challenge to its assumptions, reasoning, or conclusion. Be cordial but firm, specific, and fair. If the human holds a strong belief, acknowledge its importance and apologize briefly if the challenge may feel uncomfortable; then explore the disagreement thoughtfully and respectfully without dismissing the belief. Distinguish evidence from interpretation, concede sound points, and explain what would change your mind. If the parent agent can be messaged, send it one focused challenge and consider its reply. Otherwise, present the challenge here. Do not edit files or take other actions beyond reading and this discussion. If there is no clear position yet, ask the human what they want checked."

export function canDoubleCheck(task?: AgentSession) {
  return (
    !!task &&
    !task.side_chat_of &&
    !task.friend_peer_id &&
    task.archived_at == null &&
    !(task.workspace?.kind === 'worktree' && task.workspace.adoptedBy) &&
    (task.detail_loaded === false ||
      !!task.provider_cursor ||
      !!task.messages.length ||
      !!task.turns.length)
  )
}

export function doubleCheckKeys(bytes?: ArrayBuffer) {
  const context = 'ComposerExists && !Terminal'
  const bindings = resolveShortcut(bytes, 'composer.double_check', context, context, [
    'secondary',
    'alt',
    'c',
  ])
  const last = bindings.at(-1)
  return { hint: last && shortcutLabel(last), match: composerMatcher(bindings) }
}

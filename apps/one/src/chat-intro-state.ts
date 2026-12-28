import type { ChatRole, ChatRow } from './managed-chats'

export type ChatIntros = Record<ChatRole, boolean>

function key(owner: string, role: ChatRole) {
  return 'goddard.one.chat-intro.v1.' + JSON.stringify([owner, role])
}

// The Rust preference belongs to the desktop, shared across all of its hosts.
export function readChatIntros(
  owner: string,
  legacy: unknown,
  storage: Pick<Storage, 'getItem'>,
): ChatIntros {
  function dismissed(role: ChatRole) {
    const field = role === 'boss' ? 'boss_intro_dismissed' : 'counsel_intro_dismissed'
    if (legacy && typeof legacy === 'object' && (legacy as Record<string, unknown>)[field] === true)
      return true
    try {
      return storage.getItem(key(owner, role)) === '1'
    } catch {
      return false
    }
  }
  return { boss: dismissed('boss'), counsel: dismissed('counsel') }
}

export function saveChatIntro(owner: string, role: ChatRole, storage: Pick<Storage, 'setItem'>) {
  try {
    storage.setItem(key(owner, role), '1')
  } catch {
    // The in-memory dismissal still lasts until the next launch.
  }
}

export function chatIntroFor(
  rows: readonly ChatRow[],
  sessionId: string | undefined,
  dismissed: ChatIntros | null,
) {
  if (!sessionId || !dismissed) return
  return rows.find((row) => row.sessionId === sessionId && !dismissed[row.role])
}

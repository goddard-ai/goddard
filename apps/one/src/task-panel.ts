export type TaskPanel = 'git' | 'right'

export function taskPanelShortcut(
  event: Pick<KeyboardEvent, 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey' | 'code' | 'key'>,
  gitEnabled: boolean,
): TaskPanel | null {
  if (!event.metaKey || event.ctrlKey || !event.altKey || event.shiftKey) return null
  // Option can change the produced character on macOS.
  if (event.code === 'KeyB' || event.key.toLowerCase() === 'b') return 'right'
  if (gitEnabled && (event.code === 'KeyG' || event.key.toLowerCase() === 'g')) return 'git'
  return null
}

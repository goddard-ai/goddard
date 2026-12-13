import { NSPasteboard, NSPasteboard_PasteboardType } from 'one/macos/AppKit'

/** Text on a mixed clipboard keeps the desktop's normal paste priority. */
export function clipboardHasImageWithoutText(): boolean {
  const board = NSPasteboard.general
  return (
    !board.types?.includes(NSPasteboard_PasteboardType.string) &&
    board.canReadItem(['public.image'])
  )
}

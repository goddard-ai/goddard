import type { FriendInfo, TransferInfo } from '@waku/client'

export type FileOffer = { friend: FriendInfo; path: string; directory: boolean }

export function fileOfferCommand(offer: FileOffer, title: string, note: string) {
  return {
    type: 'sendFileToFriend' as const,
    nodeId: offer.friend.nodeId,
    path: offer.path,
    title: title.trim() || null,
    note: note.trim() || null,
  }
}

export function activeTransfer(t: TransferInfo) {
  return t.status === 'pending' || t.status === 'transferring'
}

export function transferProgress(transfers: TransferInfo[]) {
  let count = 0,
    done = 0,
    total = 0
  for (const t of transfers) {
    if (!activeTransfer(t)) continue
    count++
    done += t.bytesDone
    total += t.bytesTotal
  }
  return count ? { count, fraction: total > 0 ? Math.min(1, done / total) : null } : null
}

function bytes(value: number) {
  const units = ['B', 'KB', 'MB', 'GB']
  let unit = 0
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024
    unit++
  }
  return value.toFixed(1) + ' ' + units[unit]
}

export function transferStatus(t: TransferInfo) {
  if (t.status === 'transferring')
    return t.bytesTotal > 0 ? bytes(t.bytesDone) + ' / ' + bytes(t.bytesTotal) : 'Transferring…'
  return { pending: 'Pending', done: 'Done', failed: 'Failed', cancelled: 'Cancelled' }[t.status]
}

export function revealTransfer(t: TransferInfo, local: boolean) {
  return local &&
    t.direction === 'incoming' &&
    t.status === 'done' &&
    t.destDir?.startsWith('/') &&
    !t.destDir.includes('\0')
    ? t.destDir
    : null
}

import { expect, test } from 'bun:test'
import type { TransferInfo } from '@waku/client'
import {
  activeTransfer,
  transferProgress,
  transferStatus,
  fileOfferCommand,
  revealTransfer,
} from './friend-transfers'

const incoming: TransferInfo = {
  id: 'a',
  direction: 'incoming',
  peerId: 'p',
  peerName: 'Test',
  title: 'Sample',
  note: null,
  bytesDone: 1024,
  bytesTotal: 2048,
  status: 'transferring',
  destDir: '/tmp/example',
}

test('the footer counts only live transfers and weights by bytes', () => {
  const unknown = { ...incoming, id: 'b', status: 'pending' as const, bytesTotal: 0, bytesDone: 0 }
  const done = { ...incoming, status: 'done' as const }
  expect(transferProgress([done])).toBeNull()
  expect(transferProgress([unknown])).toEqual({ count: 1, fraction: null })
  expect(transferProgress([incoming, { ...unknown, bytesTotal: 2048 }, done])).toEqual({
    count: 2,
    fraction: 0.25,
  })
  expect(transferProgress([{ ...incoming, bytesDone: 3000 }])?.fraction).toBe(1)
  for (const status of ['done', 'failed', 'cancelled'] as const)
    expect(activeTransfer({ ...incoming, status })).toBe(false)
})
test('transfer labels follow the desktop binary units', () => {
  expect(transferStatus(incoming)).toBe('1.0 KB / 2.0 KB')
  expect(transferStatus({ ...incoming, bytesDone: 512, bytesTotal: 2 ** 30 })).toBe(
    '512.0 B / 1.0 GB',
  )
  expect(transferStatus({ ...incoming, bytesTotal: 0 })).toBe('Transferring…')
  expect(transferStatus({ ...incoming, status: 'cancelled' })).toBe('Cancelled')
})
test('only completed incoming local transfers can reveal an absolute destination', () => {
  const done = { ...incoming, status: 'done' as const }
  expect(revealTransfer(done, true)).toBe(done.destDir)
  expect(revealTransfer(done, false)).toBeNull()
  expect(revealTransfer(incoming, true)).toBeNull()
  expect(revealTransfer({ ...done, direction: 'outgoing' }, true)).toBeNull()
  for (const destDir of [null, 'relative', '/bad\0path'])
    expect(revealTransfer({ ...done, destDir }, true)).toBeNull()
})
test('send uses the selected path and confirmed recipient, trimming only title and note', () => {
  const offer = {
    path: '/tmp/a folder ',
    directory: true,
    friend: { nodeId: 'p', name: 'Test', online: false },
  }
  expect(fileOfferCommand(offer, '  ', '\n')).toEqual({
    type: 'sendFileToFriend',
    nodeId: 'p',
    path: offer.path,
    title: null,
    note: null,
  })
  expect(fileOfferCommand(offer, ' title ', ' a\nb ')).toMatchObject({
    title: 'title',
    note: 'a\nb',
  })
})

import { toQR } from 'toqr'

export function pairingAddress(hostname: string, endpoint: string | null, port: string) {
  // One exposes NWEndpoint's description but not its Swift hostPort enum payload.
  const address = endpoint?.match(/^(\d{1,3}(?:\.\d{1,3}){3})(?:%[a-zA-Z0-9._-]+)?:\d+$/)?.[1]
  const valid =
    address &&
    address.split('.').every((part) => Number(part) <= 255 && String(Number(part)) === part) &&
    !address.startsWith('127.') &&
    address !== '0.0.0.0'
  return 'ws://' + (valid ? address : hostname) + ':' + port
}

export function pairingCode(address: string, name: string, token: string, encode = toQR) {
  const params = new URLSearchParams({ address, token, name })
  const cells = encode('goddard://connect?' + params.toString(), 0) // EC level M
  const size = Math.sqrt(cells.length)
  if (!Number.isInteger(size) || size < 21) throw new Error('Invalid QR matrix.')
  let path = ''
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size;) {
      if (!cells[y * size + x]) {
        x++
        continue
      }
      const start = x
      while (x < size && cells[y * size + x]) x++
      path += 'M' + start + ' ' + y + 'h' + (x - start) + 'v1H' + start + 'Z'
    }
  }
  return { size, path }
}

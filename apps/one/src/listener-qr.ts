import { toQR } from 'toqr'

export function pairingAddress(hostname: string, addresses: string[], port: string) {
  const candidates = addresses.filter((address) => {
    const parts = address.split('.')
    return (
      parts.length === 4 &&
      parts.every((part) => /^\d{1,3}$/.test(part) && Number(part) <= 255) &&
      (parts[0] === '10' ||
        (parts[0] === '192' && parts[1] === '168') ||
        (parts[0] === '172' && Number(parts[1]) >= 16 && Number(parts[1]) <= 31))
    )
  })
  // With multiple networks, avoid guessing which interface reaches the phone.
  return 'ws://' + (candidates.length === 1 ? candidates[0] : hostname) + ':' + port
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

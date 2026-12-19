import { DispatchQueue } from 'one/macos/Dispatch'
import { NWConnection, NWEndpoint_Host, NWParameters } from 'one/macos/Network'

// Match src/daemon.rs local_ipv4. Ask the kernel to select a UDP route
// without sending any payload. The endpoint never carries the pairing token.
export async function pairingEndpoint(signal: AbortSignal) {
  const connection = NWConnection.initHostPortUsing(
    NWEndpoint_Host.init('192.0.0.1'),
    80,
    NWParameters.udp,
  )
  try {
    connection.start(DispatchQueue.main)
    for (let attempt = 0; attempt < 25 && !signal.aborted; attempt++) {
      const endpoint = connection.currentPath?.localEndpoint
      if (endpoint) return endpoint.debugDescription
      await new Promise<void>((resolve) => setTimeout(resolve, 20))
    }
    return null
  } finally {
    connection.cancel()
  }
}

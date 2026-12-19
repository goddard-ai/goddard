import { PROTOCOL_VERSION } from '@waku/client'
import {
  openDirectRemote,
  RemoteAuthCancelled,
  RemoteCompatibilityError,
  RemoteTransportCleanupError,
  type RemoteLinkFactory,
} from './remote-daemons'

type BootstrapResource = { version: string; script: string }
type Forward = { port: number; close(): void | Promise<void> }
export type SshMaster = {
  run(script: string, signal: AbortSignal): Promise<{ status: number; stdout: string }>
  uploadDaemon(version: string, signal: AbortSignal): Promise<void>
  forward(port: number, signal: AbortSignal): Promise<Forward>
  close(): void | Promise<void>
}
export type SshPlatform = {
  start(destination: string, interactive: boolean, signal: AbortSignal): Promise<SshMaster>
}

function parseResource(value: unknown): BootstrapResource {
  if (!value || typeof value !== 'object' || Array.isArray(value))
    throw new Error('Invalid SSH bootstrap.')
  const resource = value as Record<string, unknown>
  if (
    typeof resource.version !== 'string' ||
    !/^[0-9A-Za-z.+-]+$/.test(resource.version) ||
    typeof resource.script !== 'string' ||
    !resource.script.includes('%VERSION%') ||
    !resource.script.includes('%PROTOCOL%')
  )
    throw new Error('Invalid SSH bootstrap.')
  return { version: resource.version, script: resource.script }
}

function parseProvision(stdout: string): { token: string; port: number } {
  if (stdout.length > 65536) throw new Error('Invalid remote daemon response.')
  const [rawToken, rawPort, rawProtocol] = stdout.split('\n')
  const token = rawToken?.trim()
  const portText = rawPort?.trim() ?? ''
  const port = Number(portText)
  if (!token || !/^\d+$/.test(portText) || !Number.isSafeInteger(port) || port < 1 || port > 65535)
    throw new Error('Invalid remote daemon response.')
  const protocol = rawProtocol?.trim() ?? ''
  if (/^\d+$/.test(protocol) && Number(protocol) !== PROTOCOL_VERSION)
    throw new RemoteCompatibilityError('protocol')
  return { token, port }
}

/** The platform owns the SSH master; this function owns its forward and daemon client. */
export function createSshRemoteFactory(
  platform: SshPlatform,
  loadResource: () => Promise<unknown>,
  openDaemon: RemoteLinkFactory = openDirectRemote,
): RemoteLinkFactory {
  return async (host, interactive, signal) => {
    if (host.transport.kind !== 'ssh') return openDaemon(host, interactive, signal)
    const destination = host.transport.destination
    if (
      !destination ||
      destination.startsWith('-') ||
      /\s|[\u0000-\u001f\u007f]/u.test(destination)
    )
      throw new Error('The SSH destination is invalid.')
    let master: SshMaster | undefined
    let forward: Forward | undefined
    let link: Awaited<ReturnType<RemoteLinkFactory>> | undefined
    let closing: Promise<void> | undefined
    function close() {
      return (closing ??= (async () => {
        let failed = false
        for (const resource of [link, forward, master]) {
          if (!resource) continue
          try {
            await resource.close()
          } catch {
            failed = true
          }
        }
        link = undefined
        forward = undefined
        master = undefined
        if (failed) throw new Error('Could not close the SSH connection.')
      })())
    }
    try {
      const resource = parseResource(await loadResource())
      if (signal.aborted) throw new Error('Connection cancelled.')
      const script = resource.script
        .replaceAll('%VERSION%', resource.version)
        .replaceAll('%PROTOCOL%', String(PROTOCOL_VERSION))
      master = await platform.start(destination, interactive, signal)
      if (signal.aborted) throw new Error('Connection cancelled.')
      let result = await master.run(script, signal)
      if (signal.aborted) throw new Error('Connection cancelled.')
      if (result.status === 8) {
        await master.uploadDaemon(resource.version, signal)
        if (signal.aborted) throw new Error('Connection cancelled.')
        result = await master.run(script, signal)
      }
      if (result.status !== 0 || signal.aborted) throw new Error('Remote provisioning failed.')
      const remote = parseProvision(result.stdout)
      forward = await master.forward(remote.port, signal)
      if (
        !Number.isInteger(forward.port) ||
        forward.port < 1 ||
        forward.port > 65535 ||
        signal.aborted
      )
        throw new Error('SSH forward is unavailable.')
      link = await openDaemon(
        {
          ...host,
          transport: { kind: 'direct', address: `127.0.0.1:${forward.port}`, token: remote.token },
        },
        false,
        signal,
      )
      if (signal.aborted) throw new Error('Connection cancelled.')
      return {
        client: link.client,
        load: () => link!.load(),
        subscribe: (change, disconnected) => link!.subscribe(change, disconnected),
        close,
      }
    } catch (cause) {
      try {
        await close()
      } catch {
        throw new RemoteTransportCleanupError('Could not close the SSH connection.')
      }
      if (
        cause instanceof RemoteAuthCancelled ||
        cause instanceof RemoteTransportCleanupError ||
        cause instanceof RemoteCompatibilityError
      )
        throw cause
      throw new Error('Could not connect to the remote host over SSH.')
    }
  }
}

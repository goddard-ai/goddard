import type { Askpass } from './ssh-askpass'
import type { SshMaster, SshPlatform } from './ssh-transport'
import {
  RemoteAuthCancelled,
  RemoteCompatibilityError,
  RemoteTransportCleanupError,
} from './remote-daemons'

type Input = { text: string } | { file: string }
export type SshSystem = {
  createControlDirectory(): Promise<string>
  removeControlDirectory(path: string): Promise<void>
  controlExists(path: string): boolean
  allocatePort(signal: AbortSignal): Promise<number>
  daemonPath(): string
  run(
    executable: string,
    args: string[],
    input: Input | null,
    signal: AbortSignal,
    auth?: { directory: string; ask: Askpass },
  ): Promise<{ status: number; stdout: string }>
}

function platform(value: string): string | null {
  const [os, machine] = value.trim().split(/\s+/)
  const arch =
    machine === 'arm64' || machine === 'aarch64'
      ? 'arm64'
      : machine === 'x86_64' || machine === 'amd64'
        ? 'x86_64'
        : null
  return (os === 'Darwin' || os === 'Linux') && arch ? `${os}/${arch}` : null
}

/** Own one OpenSSH control master and all forwards created on it. */
export function createBatchSshPlatform(system: SshSystem, ask?: Askpass): SshPlatform {
  return {
    async start(destination, interactive, signal): Promise<SshMaster> {
      if (interactive && !ask)
        throw new Error('Interactive SSH authentication is not available yet.')
      if (
        !destination ||
        destination.startsWith('-') ||
        /\s|[\u0000-\u001f\u007f]/u.test(destination)
      )
        throw new Error('The SSH destination is invalid.')
      const directory = await system.createControlDirectory()
      const control = `${directory}/control`
      const options = [
        '-o',
        `ControlPath=${control}`,
        '-o',
        'ControlPersist=600',
        '-o',
        'ConnectTimeout=15',
        '-o',
        'ServerAliveInterval=15',
        '-o',
        'ServerAliveCountMax=3',
      ]
      const run = (args: string[], input: Input | null, abort: AbortSignal) =>
        system.run('/usr/bin/ssh', [...options, '-o', 'BatchMode=yes', ...args], input, abort)
      const cleanupSignal = () => new AbortController().signal
      let closing: Promise<void> | undefined
      function close() {
        return (closing ??= (async () => {
          let failed = false
          if (system.controlExists(control)) {
            try {
              await run(['-O', 'exit', destination], null, cleanupSignal())
            } catch {
              failed = true
            }
          }
          if (!failed && system.controlExists(control)) failed = true
          if (!failed) {
            try {
              await system.removeControlDirectory(directory)
            } catch {
              failed = true
            }
          }
          if (failed) throw new Error('Could not close the SSH control connection.')
        })())
      }
      let cancelled = false
      try {
        if (signal.aborted) throw new Error('Connection cancelled.')
        const start = ['-o', 'ControlMaster=yes', '-Nf', destination]
        const started =
          interactive && ask
            ? await system.run(
                '/usr/bin/ssh',
                [
                  ...options,
                  '-o',
                  'BatchMode=no',
                  '-o',
                  'NumberOfPasswordPrompts=1',
                  '-o',
                  'StrictHostKeyChecking=accept-new',
                  ...start,
                ],
                null,
                signal,
                {
                  directory,
                  async ask(prompt, abort) {
                    const answer = await ask(prompt, abort)
                    if (answer === null && !abort.aborted) cancelled = true
                    return answer
                  },
                },
              )
            : await run(start, null, signal)
        if (started.status !== 0 || signal.aborted) throw new Error('SSH connection failed.')
        return {
          run: (script, abort) => run([destination, 'sh -s'], { text: script }, abort),
          async uploadDaemon(version, abort) {
            if (!/^[0-9A-Za-z.+-]+$/.test(version)) throw new Error('Invalid daemon version.')
            const local = await system.run('/usr/bin/uname', ['-sm'], null, abort)
            if (abort.aborted) throw new Error('SSH upload was cancelled.')
            const remote = await run([destination, 'uname -sm'], null, abort)
            if (abort.aborted) throw new Error('SSH upload was cancelled.')
            if (
              local.status !== 0 ||
              remote.status !== 0 ||
              !platform(local.stdout) ||
              platform(local.stdout) !== platform(remote.stdout)
            )
              throw new RemoteCompatibilityError('platform')
            const command = `mkdir -p "$HOME/.goddard/bin" && cat >"$HOME/.goddard/bin/goddard-daemon.new" && chmod 755 "$HOME/.goddard/bin/goddard-daemon.new" && mv "$HOME/.goddard/bin/goddard-daemon.new" "$HOME/.goddard/bin/goddard-daemon" && printf '%s' '${version}' >"$HOME/.goddard/bin/.version"`
            const uploaded = await run([destination, command], { file: system.daemonPath() }, abort)
            if (uploaded.status !== 0) throw new Error('Could not upload the daemon.')
          },
          async forward(remotePort, abort) {
            if (!Number.isInteger(remotePort) || remotePort < 1 || remotePort > 65535)
              throw new Error('Invalid remote port.')
            for (let attempt = 0; attempt < 3; attempt++) {
              const localPort = await system.allocatePort(abort)
              if (
                abort.aborted ||
                !Number.isInteger(localPort) ||
                localPort < 1 ||
                localPort > 65535
              )
                throw new Error('Invalid local SSH port.')
              const spec = `127.0.0.1:${localPort}:127.0.0.1:${remotePort}`
              const result = await run(['-O', 'forward', '-L', spec, destination], null, abort)
              if (result.status !== 0) continue
              let cancelling: Promise<void> | undefined
              return {
                port: localPort,
                close: () =>
                  (cancelling ??= (async () => {
                    // A master lost to a keepalive timeout takes its listeners with it.
                    if (!system.controlExists(control)) return
                    const removed = await run(
                      ['-O', 'cancel', '-L', spec, destination],
                      null,
                      cleanupSignal(),
                    )
                    if (removed.status !== 0 && system.controlExists(control))
                      throw new Error('Could not remove the SSH forward.')
                  })()),
              }
            }
            throw new Error('Could not establish the SSH forward.')
          },
          close,
        }
      } catch (cause) {
        if (cause instanceof RemoteTransportCleanupError) throw cause
        try {
          await close()
        } catch {
          throw new RemoteTransportCleanupError('Could not close the SSH control connection.')
        }
        if (cancelled && !signal.aborted) throw new RemoteAuthCancelled()
        throw new Error('Could not establish the SSH connection.')
      }
    },
  }
}

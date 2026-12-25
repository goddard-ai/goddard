import { rejects } from 'node:assert/strict'
import { existsSync } from 'node:fs'
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { createServer } from 'node:net'
import { userInfo } from 'node:os'
import { join } from 'node:path'
import { createBatchSshPlatform, type SshSystem } from '../src/ssh-batch-platform'
import { createSshRemoteFactory } from '../src/ssh-transport'

async function allocatePort(signal: AbortSignal): Promise<number> {
  signal.throwIfAborted()
  const server = createServer()
  return new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(0, '127.0.0.1', () => {
      const address = server.address()
      server.close((error) => {
        if (error) reject(error)
        else if (typeof address === 'object' && address) resolve(address.port)
        else reject(new Error('Could not allocate a loopback port.'))
      })
    })
  })
}

export async function checkSshRemote(
  address: string,
  token: string,
  sessionId: string,
) {
  const endpoint = new URL(address.includes('://') ? address : `ws://${address}`)
  const remotePort = Number(endpoint.port)
  if (!remotePort) throw new Error('The SSH fixture requires an explicit daemon port.')
  // Use a short path for OpenSSH control sockets.
  const directory = await mkdtemp('/tmp/goddard-one-ssh-')
  const controller = AbortSignal.timeout(20_000)
  const env = { PATH: '/usr/bin:/bin', HOME: directory }
  let server: ReturnType<typeof Bun.spawn> | undefined
  try {
    const port = await allocatePort(controller)
    const hostKey = join(directory, 'host')
    const clientKey = join(directory, 'client')
    for (const key of [hostKey, clientKey]) {
      const result = Bun.spawnSync(
        ['/usr/bin/ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', key],
        { env },
      )
      if (result.exitCode !== 0) throw new Error('Could not generate the SSH fixture keys.')
    }
    const authorized = join(directory, 'authorized')
    const known = join(directory, 'known')
    const config = join(directory, 'sshd.conf')
    const publicKey = await readFile(`${clientKey}.pub`, 'utf8')
    await writeFile(
      authorized,
      `from="127.0.0.1",restrict,port-forwarding,permitopen="127.0.0.1:${remotePort}" ${publicKey}`,
      { mode: 0o600 },
    )
    await writeFile(known, `[127.0.0.1]:${port} ${await readFile(`${hostKey}.pub`, 'utf8')}`)
    await writeFile(config, [
      'ListenAddress 127.0.0.1',
      `Port ${port}`,
      `HostKey ${hostKey}`,
      `AuthorizedKeysFile ${authorized}`,
      `PidFile ${join(directory, 'sshd.pid')}`,
      'AuthenticationMethods publickey',
      'PasswordAuthentication no',
      'KbdInteractiveAuthentication no',
      'UsePAM no',
      // The private fixture directory lives under the shared /tmp directory.
      'StrictModes no',
      'AllowTcpForwarding local',
    ].join('\n') + '\n')
    server = Bun.spawn(['/usr/sbin/sshd', '-D', '-e', '-f', config], {
      env, signal: controller, stdout: 'ignore', stderr: 'pipe',
    })
    const reader = (server.stderr as ReadableStream<Uint8Array>).getReader()
    const decoder = new TextDecoder()
    let startup = ''
    while (!startup.includes('Server listening')) {
      const next = await reader.read()
      if (next.done) throw new Error('The isolated SSH server did not start.')
      startup += decoder.decode(next.value, { stream: true })
    }
    void (async () => {
      while (!(await reader.read()).done) {}
    })().catch(() => {})

    const control = join(directory, 'master')
    const fixtureOptions = [
      '-F', '/dev/null', '-p', String(port), '-i', clientKey,
      '-o', 'IdentitiesOnly=yes', '-o', 'IdentityAgent=none',
      '-o', 'StrictHostKeyChecking=yes', '-o', `UserKnownHostsFile=${known}`,
      '-o', 'GlobalKnownHostsFile=/dev/null',
    ]
    let forwardPort = 0
    const system: SshSystem = {
      async createControlDirectory() {
        await mkdir(control)
        return control
      },
      removeControlDirectory: (path) => rm(path, { recursive: true }),
      controlExists: existsSync,
      async allocatePort(signal) {
        forwardPort = await allocatePort(signal)
        return forwardPort
      },
      daemonPath() {
        throw new Error('The SSH forwarding fixture does not install the daemon.')
      },
      async run(executable, args, input, signal) {
        const argv = executable === '/usr/bin/ssh' ? [...fixtureOptions, ...args] : args
        const stdin = input ? ('text' in input ? new Blob([input.text]) : Bun.file(input.file)) : 'ignore'
        const child = Bun.spawn([executable, ...argv], {
          env,
          signal: AbortSignal.any([signal, AbortSignal.timeout(5000)]),
          stdin,
          stdout: 'pipe',
          stderr: 'ignore',
        })
        const [status, stdout] = await Promise.all([child.exited, new Response(child.stdout).text()])
        return { status, stdout }
      },
    }
    // Return the already-running daemon's coordinates to exercise SSH without
    // running installation or modifying the login user's home directory.
    const open = createSshRemoteFactory(createBatchSshPlatform(system), async () => ({
      version: 'fixture',
      script: `# %VERSION%\nprintf '%s\\n' '${token}' '${remotePort}' '%PROTOCOL%'\n`,
    }))
    const link = await open({
      id: 'ssh-fixture',
      name: 'SSH smoke fixture',
      transport: { kind: 'ssh', destination: `${userInfo().username}@127.0.0.1` },
    }, false, controller)
    try {
      const result = await link.client.request({ type: 'hydrateSession', sessionId })
      if (result.type !== 'session' || result.session?.id !== sessionId)
        throw new Error('One could not hydrate the saved task through SSH.')
    } finally {
      await link.close()
    }
    if (existsSync(control)) throw new Error('One left behind the SSH control directory.')
    await rejects(() => Bun.connect({
      hostname: '127.0.0.1',
      port: forwardPort,
      socket: { open(socket) { socket.end() }, data() {} },
    }), { code: 'ECONNREFUSED' })
  } finally {
    if (server) {
      server.kill()
      await server.exited
    }
    await rm(directory, { recursive: true, force: true })
  }
}

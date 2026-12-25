import { rejects } from 'node:assert/strict'
import { existsSync } from 'node:fs'
import { mkdir, mkdtemp, readFile, rm, symlink, writeFile } from 'node:fs/promises'
import { createServer } from 'node:net'
import { userInfo } from 'node:os'
import { join } from 'node:path'
import type { AgentSession, Project } from '@waku/client'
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
  bundle: string,
  task: AgentSession,
  project: Project,
) {
  // Use a short path for OpenSSH control sockets.
  const directory = await mkdtemp('/tmp/goddard-one-ssh-')
  const controller = AbortSignal.timeout(20_000)
  const env = { PATH: '/usr/bin:/bin', HOME: directory }
  let server: ReturnType<typeof Bun.spawn> | undefined
  const remote = join(directory, '.goddard')
  const pidFile = join(remote, 'daemon.pid')
  try {
    const resource: unknown = JSON.parse(await readFile(
      join(bundle, 'Contents/Resources/ssh/bootstrap.json'), 'utf8',
    ))
    const version = (resource as { version?: unknown })?.version
    if (typeof version !== 'string' || !/^[0-9A-Za-z.+-]+$/.test(version))
      throw new Error('The bundle does not have a valid SSH bootstrap version.')
    const bin = join(remote, 'bin')
    await mkdir(bin, { recursive: true })
    await symlink(join(bundle, 'Contents/MacOS/goddard-daemon'), join(bin, 'bundled-daemon'))
    await writeFile(join(bin, '.version'), version)
    await writeFile(
      join(bin, 'goddard-daemon'),
      `#!/bin/sh
exec "$HOME/.goddard/bin/bundled-daemon" --parent-pid ${process.pid} "$@"
`,
      { mode: 0o700 },
    )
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
      `from="127.0.0.1",restrict,port-forwarding,permitopen="127.0.0.1:*" ${publicKey}`,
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
      // Isolate paths even when sshd sets HOME to the login user's home.
      `ForceCommand /usr/bin/env -i PATH=/usr/bin:/bin HOME=${directory} GODDARD_DATA_DIR=${remote} GODDARD_DEV_DATA_DIR=${remote} GODDARD_RELEASES_URL=http://127.0.0.1:0 /bin/sh -s`,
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
    const open = createSshRemoteFactory(createBatchSshPlatform(system), async () => resource)
    const host = {
      id: 'ssh-fixture',
      name: 'SSH smoke fixture',
      transport: { kind: 'ssh' as const, destination: `${userInfo().username}@127.0.0.1` },
    }
    const link = await open(host, false, controller)
    let pid: string
    try {
      const catalog = await link.load()
      if (catalog.projects.length || catalog.sessions.length)
        throw new Error('The SSH fixture daemon did not start with an empty catalog.')
      const saved = await link.client.request({
        type: 'saveTaskState',
        projects: [project],
        sessions: [task],
        liveSessionIds: [task.id],
        sessionTails: [],
      })
      if (saved.type !== 'taskStateSaved') throw new Error('Could not save a task over SSH.')
      pid = await readFile(pidFile, 'utf8')
    } finally {
      await link.close()
    }
    const reconnected = await open(host, false, controller)
    try {
      const result = await reconnected.client.request({ type: 'hydrateSession', sessionId: task.id })
      if (
        result.type !== 'session' || result.session?.id !== task.id ||
        result.session.title !== task.title
      ) throw new Error('One could not hydrate the saved task after reconnecting over SSH.')
      if (await readFile(pidFile, 'utf8') !== pid)
        throw new Error('The packaged bootstrap did not reuse the live daemon.')
    } finally {
      await reconnected.close()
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
    const pid = Number(await readFile(pidFile, 'utf8').catch(() => ''))
    if (Number.isSafeInteger(pid) && pid > 1) {
      try {
        process.kill(pid, 'SIGTERM')
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== 'ESRCH') throw error
      }
    }
    await rm(directory, { recursive: true, force: true })
  }
}

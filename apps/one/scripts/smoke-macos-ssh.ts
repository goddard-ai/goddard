import { rejects } from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { existsSync } from 'node:fs'
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { createServer } from 'node:net'
import { userInfo } from 'node:os'
import { dirname, join } from 'node:path'
import type { AgentSession, Project, WakuClient } from '@waku/client'
import { moveTaskToWorktree } from '../src/move-task-worktree'
import { remoteReconnectProbe } from './smoke-remote-reconnect'
import { RemoteAuthCancelled } from '../src/remote-daemons'
import { askpassRelay, createAskpassReader } from '../src/ssh-askpass'
import { createBatchSshPlatform, type SshSystem } from '../src/ssh-batch-platform'
import { createSshRemoteFactory } from '../src/ssh-transport'
import { TerminalSession } from '../src/terminal-session'
import { createProjectBookmarks } from '../src/remote-project-bookmarks'
import { createDesktopWorkspaceCatalogs } from '../src/desktop-workspace-catalogs'
import { remoteSwitchRows } from '../src/remote-task-switch'
import { createDesktopNavigationHistory, projectsLocation, readDesktopTaskHistory, writeDesktopTaskHistory } from '../src/desktop-navigation-history'
import { stageSshAutomation } from './smoke-automations'
import { stageLinkedDraft } from './smoke-drafts'
import { checkReclaimSpace } from './smoke-reclaim-space'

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

// Both shells wait for the replacement connection. One exits before reclaim
// while the other retains a variable a fresh shell cannot reproduce.
async function startSshTerminal(client: WakuClient, owner: string, cwd: string, exitWhileAway = false) {
  const id = crypto.randomUUID()
  const encoder = new TextEncoder()
  let failure: string | undefined
  let screen = ''
  let replay = ''
  let exits = 0
  function attach(link: WakuClient, resume: boolean) {
    const decoder = new TextDecoder()
    return new TerminalSession(link, id, owner, cwd, {
      output(bytes, restored) {
        const text = decoder.decode(bytes, { stream: true })
        screen += text
        if (restored) replay += text
      },
      exit() {
        if (!resume || !exitWhileAway) failure = 'The SSH shell exited before recovery.'
        else if (!replay.includes('\nmissed-output\r\n')) failure = 'Exit arrived before final SSH output.'
        exits++
      },
      error(message) { failure = message },
    }, resume)
  }
  async function waitFor(ready: () => boolean, message: string) {
    const deadline = Date.now() + 10_000
    while (!failure && !ready() && Date.now() < deadline) await Bun.sleep(25)
    if (failure || !ready()) throw new Error(failure || message)
  }
  const shell = attach(client, false)
  await shell.open(80, 24)
  const epoch = shell.inputEpoch
  if (!epoch) throw new Error('No connected SSH terminal input epoch.')
  await shell.write(encoder.encode(
    "saved=original; printf '\\n%s%s\\n' 'ssh-' 'ready'; " +
    'tries=0; while [ ! -f release-shell ]; do tries=$((tries+1)); ' +
    '[ "$tries" -lt 600 ] || exit 1; sleep 0.05; done; ' +
    "printf '\\n%s%s\\n' 'missed-' 'output'; " +
    // A marker file alone races the daemon's asynchronous PTY reader. Push
    // the sentinel past the macOS PTY buffer and the 32 KiB reader block
    // before creating the marker, staying inside the 256 KiB retained tail.
    "printf '%131072s' ''; " +
    (exitWhileAway ? 'touch shell-final; exit\n' : 'touch shell-output\n'),
  ))
  await waitFor(() => screen.includes('\nssh-ready\r\n'), 'The SSH terminal did not start.')
  return async (next: WakuClient) => {
    if (shell.inputEpoch !== null) throw new Error('The previous SSH shell still accepts input.')
    shell.detach()
    screen = ''
    const marker = join(cwd, exitWhileAway ? 'shell-final' : 'shell-output')
    await waitFor(() => existsSync(marker), 'The SSH shell did not survive disconnect.')
    const resumed = attach(next, true)
    try {
      await resumed.open(96, 32)
      if (exitWhileAway) {
        await waitFor(() => exits === 1, 'The SSH shell lost its exit during reconnect.')
      } else {
        await resumed.write(encoder.encode('saved=stale\n'), epoch)
        await resumed.write(encoder.encode("printf '\\nkept-%s\\n' \"$saved\"; stty size\n"))
        await waitFor(() => screen.includes('\n32 96\r\n'), 'The resumed SSH terminal did not resize.')
        if (!screen.includes('\nkept-original\r\n'))
          throw new Error('The resumed SSH shell lost its variable or accepted stale input.')
      }
      const count = screen.split('\nmissed-output\r\n').length - 1
      if (count !== 1) throw new Error('Missed output replay count: ' + count)
      if (!replay.includes('\nmissed-output\r\n'))
        throw new Error('The SSH shell delivered replay as live output.')
    } finally {
      await resumed.close()
    }
    await rejects(next.request({ type: 'resizeTerminal', cols: 80, rows: 24 }, id, id), /is not running/)
  }
}

export async function checkSshRemote(
  bundle: string,
  task: AgentSession,
  project: Project,
  release: 'missing' | 'valid' | 'bad-checksum',
  checkWorktree?: (
    client: WakuClient, directory: string, reconnect: (mode?: 'restart') => Promise<WakuClient>,
    openSibling: () => Promise<{ client: WakuClient; close(): Promise<void> }>,
  ) => Promise<void>,
) {
  // Use a short path for OpenSSH control sockets.
  const directory = await mkdtemp('/tmp/goddard-one-ssh-')
  // The fixture server spans multiple connections plus Git, rewind and PTY
  // checks. An individual connection deadline must not kill the next one.
  const fixtureDeadline = AbortSignal.timeout(180_000)
  const connectionDeadline = () => AbortSignal.any([fixtureDeadline, AbortSignal.timeout(45_000)])
  const env = { PATH: '/usr/bin:/bin', HOME: directory }
  let server: ReturnType<typeof Bun.spawn> | undefined
  const remote = join(directory, '.goddard')
  const pidFile = join(remote, 'daemon.pid')
  async function stopFixtureDaemon(pid: number) {
    if (!Number.isSafeInteger(pid) || pid <= 1) throw new Error('Invalid SSH fixture daemon PID.')
    const command = Bun.spawnSync(['/bin/ps', '-p', String(pid), '-o', 'command='])
    if (command.exitCode === 1 && !command.stdout.length) return
    if (!command.stdout.toString().trimStart().startsWith(join(remote, 'bin', 'goddard-daemon') + ' '))
      throw new Error('Could not identify the disposable SSH daemon.')
    const deadline = AbortSignal.timeout(10_000)
    try {
      process.kill(pid, 'SIGTERM')
      for (;;) {
        deadline.throwIfAborted()
        await Bun.sleep(50)
        process.kill(pid, 0)
      }
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'ESRCH') throw error
    }
  }
  const requestedArtifacts: string[] = []
  // The valid-release scenario also exercises a real encrypted-key prompt.
  const passphrase = release === 'valid' ? crypto.randomUUID() : ''
  let promptCount = 0
  let archive: Blob | undefined
  let checksum = ''
  let artifact = ''
  let uploadAttempts = 0
  const releases = Bun.serve({
    hostname: '127.0.0.1',
    port: 0,
    fetch(request) {
      const path = new URL(request.url).pathname
      requestedArtifacts.push(path)
      if (archive && path === artifact) return new Response(archive)
      if (archive && path === `${artifact}.sha256`) return new Response(checksum)
      return new Response('Fixture artifact unavailable', { status: 404 })
    },
  })
  try {
    const resource: unknown = JSON.parse(await readFile(
      join(bundle, 'Contents/Resources/ssh/bootstrap.json'), 'utf8',
    ))
    const version = (resource as { version?: unknown })?.version
    if (typeof version !== 'string' || !/^[0-9A-Za-z.+-]+$/.test(version))
      throw new Error('The bundle does not have a valid SSH bootstrap version.')
    const bin = join(remote, 'bin')
    const daemon = join(bundle, 'Contents/MacOS/goddard-daemon')
    const target = process.arch === 'arm64' ? 'aarch64-apple-darwin' : 'x86_64-apple-darwin'
    artifact = `/goddard-daemon-${version}-${target}.tar.gz`
    const expectedRequests = [artifact]
    if (release !== 'missing') {
      const archivePath = join(directory, 'release.tar.gz')
      const packed = Bun.spawnSync(
        ['/usr/bin/tar', '-czf', archivePath, '-C', dirname(daemon), 'goddard-daemon'],
        { env },
      )
      if (packed.exitCode !== 0) throw new Error('Could not create the release fixture archive.')
      archive = Bun.file(archivePath)
      checksum = release === 'valid'
        ? createHash('sha256').update(new Uint8Array(await archive.arrayBuffer())).digest('hex')
        : '0'.repeat(64)
      expectedRequests.push(`${artifact}.sha256`)
    }
    const runner = join(directory, 'remote-command')
    // Only the disposable fixture key can access this command runner.
    await writeFile(runner, `#!/bin/sh
exec /usr/bin/env -i PATH=/usr/bin:/bin HOME=${directory} GODDARD_DATA_DIR=${remote} GODDARD_DEV_DATA_DIR=${remote} GODDARD_RELEASES_URL=http://127.0.0.1:${releases.port} /bin/sh -c "$SSH_ORIGINAL_COMMAND"
`, { mode: 0o700 })
    const port = await allocatePort(connectionDeadline())
    const hostKey = join(directory, 'host')
    const clientKey = join(directory, 'client')
    for (const key of [hostKey, clientKey]) {
      const result = Bun.spawnSync(
        [
          '/usr/bin/ssh-keygen', '-q', '-t', 'ed25519',
          '-N', key === clientKey ? passphrase : '', '-f', key,
        ],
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
    const hostEntry = `[127.0.0.1]:${port}`
    const hostPublicKey = await readFile(`${hostKey}.pub`, 'utf8')
    await writeFile(known, release === 'missing' ? '' : `${hostEntry} ${hostPublicKey}`)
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
      `ForceCommand ${runner}`,
    ].join('\n') + '\n')
    server = Bun.spawn(['/usr/sbin/sshd', '-D', '-e', '-f', config], {
      env, signal: fixtureDeadline, stdout: 'ignore', stderr: 'pipe',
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

    const controls: string[] = []
    const fixtureOptions = [
      '-F', '/dev/null', '-p', String(port), '-i', clientKey,
      '-o', 'IdentitiesOnly=yes', '-o', 'IdentityAgent=none',
      // Leave host-key policy to the actual connection path. No user or
      // system trust database participates in this loopback fixture.
      '-o', 'HashKnownHosts=no', '-o', `UserKnownHostsFile=${known}`,
      '-o', 'GlobalKnownHostsFile=/dev/null',
    ]
    const forwardPorts = new Set<number>()
    const system: SshSystem = {
      async createControlDirectory() {
        const control = join(directory, 'master-' + controls.length)
        controls.push(control)
        await mkdir(control)
        return control
      },
      removeControlDirectory: (path) => rm(path, { recursive: true }),
      controlExists: existsSync,
      async allocatePort(signal) {
        const forwardPort = await allocatePort(signal)
        forwardPorts.add(forwardPort)
        return forwardPort
      },
      daemonPath() {
        uploadAttempts++
        return daemon
      },
      async run(executable, args, input, signal, auth) {
        const argv = executable === '/usr/bin/ssh' ? [...fixtureOptions, ...args] : args
        const stdin = input ? ('text' in input ? new Blob([input.text]) : Bun.file(input.file)) : 'ignore'
        const command = auth
          ? ['/bin/bash', '-c', askpassRelay, 'goddard-ssh', auth.directory, executable, ...argv]
          : [executable, ...argv]
        const commandSignal = AbortSignal.any([signal, AbortSignal.timeout(15_000)])
        const child = Bun.spawn(command, {
          env,
          signal: commandSignal,
          stdin: auth ? 'pipe' : stdin,
          stdout: 'pipe',
          stderr: 'ignore',
        })
        if (auth && child.stdin && typeof child.stdin !== 'number') {
          const reply = child.stdin
          const decoder = new TextDecoder()
          const readPrompt = createAskpassReader(auth.ask, commandSignal, (line) => {
            reply.write(line)
            reply.flush()
          })
          try {
            for await (const chunk of child.stdout)
              await readPrompt(decoder.decode(chunk, { stream: true }))
            return { status: await child.exited, stdout: '' }
          } finally {
            reply.end()
            child.kill()
            await child.exited
          }
        }
        const [status, stdout] = await Promise.all([child.exited, new Response(child.stdout).text()])
        return { status, stdout }
      },
    }
    let cancelPrompt = Boolean(passphrase)
    const platform = createBatchSshPlatform(system, async (prompt) => {
      if (!passphrase || !prompt.includes('passphrase'))
        throw new Error('OpenSSH issued an unexpected authentication prompt.')
      promptCount++
      return cancelPrompt ? null : passphrase
    })
    const open = createSshRemoteFactory(platform, async () => resource)
    const host = {
      id: 'ssh-fixture',
      name: 'SSH smoke fixture',
      transport: { kind: 'ssh' as const, destination: `${userInfo().username}@127.0.0.1` },
    }
    if (release === 'missing') {
      const start = (interactive: boolean) =>
        platform.start(host.transport.destination, interactive, connectionDeadline())
      async function expectRefusal(interactive: boolean, original: string) {
        await rejects(async () => {
          const unexpected = await start(interactive)
          await unexpected.close()
        }, /Could not establish the SSH connection/)
        if (await readFile(known, 'utf8') !== original || controls.some((path) => existsSync(path)))
          throw new Error('Refused SSH connection modified trust or left a control directory.')
      }
      await expectRefusal(false, '')
      const first = await start(true)
      await first.close()
      const trusted = await readFile(known, 'utf8')
      const expected = hostPublicKey.trim().split(/\s+/).slice(0, 2).join(' ')
      if (trusted.trim() !== `${hostEntry} ${expected}`)
        throw new Error('Explicit first contact did not pin the fixture host key.')
      const mismatch = `${hostEntry} ${publicKey}`
      await writeFile(known, mismatch)
      await expectRefusal(false, mismatch)
      await expectRefusal(true, mismatch)
      await writeFile(known, trusted)
      // The normal noninteractive bootstrap below must now reuse the pin.
      console.log('OpenSSH verified first-contact trust and rejected changed host keys in both modes.')
    }
    function checkReleaseRequests() {
      if (
        requestedArtifacts.length !== expectedRequests.length ||
        expectedRequests.some((path, index) => requestedArtifacts[index] !== path)
      ) throw new Error('Bootstrap did not request the expected release files.')
      if (uploadAttempts !== (release === 'missing' ? 1 : 0))
        throw new Error('Bootstrap took the wrong upload fallback path.')
    }
    if (release === 'bad-checksum') {
      await rejects(() => open(host, false, connectionDeadline()), /Could not connect to the remote host over SSH/)
      checkReleaseRequests()
      if (existsSync(bin) || existsSync(pidFile) || controls.some((path) => existsSync(path)) || forwardPorts.size)
        throw new Error('A rejected release archive left an installation, daemon, or SSH connection.')
      return
    }
    const interactive = Boolean(passphrase)
    if (interactive) {
      await rejects(() => open(host, true, connectionDeadline()), RemoteAuthCancelled)
      if (promptCount !== 1 || requestedArtifacts.length || controls.some((path) => existsSync(path)))
        throw new Error('Cancelling SSH authentication left provisioning or a control connection.')
      cancelPrompt = false
    }
    const link = await open(host, interactive, connectionDeadline())
    let pid: string
    let movedPath: string | undefined
    let verifyDraft: Awaited<ReturnType<typeof stageLinkedDraft>>
    const fixtureProject = release === 'valid' ? { ...project, path: join(directory, 'repository') } : project
    try {
      checkReleaseRequests()
      if (
        await readFile(join(bin, '.version'), 'utf8') !== version ||
        !(await readFile(join(bin, 'goddard-daemon'))).equals(await readFile(daemon))
      ) throw new Error('Bootstrap did not install the expected daemon and version.')
      const catalog = await link.load()
      if (catalog.projects.length || catalog.sessions.length)
        throw new Error('The SSH fixture daemon did not start with an empty catalog.')
      if (release === 'valid') {
        const cloned = Bun.spawnSync(
          ['/usr/bin/git', 'clone', '--no-hardlinks', project.path, fixtureProject.path],
          { env },
        )
        if (cloned.exitCode !== 0) throw new Error('Could not clone the SSH worktree move fixture.')
        await writeFile(join(fixtureProject.path, 'unstaged.txt'), 'dirty SSH checkout\n')
        await writeFile(join(fixtureProject.path, 'untracked.txt'), 'untracked SSH file\n')
      }
      const saved = await link.client.request({
        type: 'saveTaskState',
        projects: [fixtureProject],
        sessions: [task],
        liveSessionIds: [task.id],
        sessionTails: [],
      })
      if (saved.type !== 'taskStateSaved') throw new Error('Could not save a task over SSH.')
      if (release === 'valid') {
        const source = saved.sessions.find((row) => row.id === task.id)
        if (!source) throw new Error('The SSH daemon did not return the task to move.')
        await moveTaskToWorktree(link.client, source, fixtureProject.path, () => link.client.connected)
        const moved = await link.client.request({ type: 'hydrateSession', sessionId: task.id })
        if (moved.type !== 'session' || moved.session?.workspace?.kind !== 'worktree' ||
            moved.session.workspace_moved_from !== fixtureProject.path)
          throw new Error('The SSH daemon did not preserve the moved workspace metadata.')
        movedPath = moved.session.workspace.path
        if (await readFile(join(movedPath, 'unstaged.txt'), 'utf8') !== 'dirty SSH checkout\n' ||
            await readFile(join(movedPath, 'untracked.txt'), 'utf8') !== 'untracked SSH file\n' ||
            await readFile(join(fixtureProject.path, 'untracked.txt'), 'utf8') !== 'untracked SSH file\n')
          throw new Error('The SSH worktree move did not preserve the checkout contents.')
      }
      verifyDraft = await stageLinkedDraft(host, link, task)
      pid = await readFile(pidFile, 'utf8')
    } finally {
      await link.close()
    }
    let reconnected = await open(host, interactive, connectionDeadline())
    let extraConnections = 0
    try {
      await verifyDraft(reconnected.client)
      const result = await reconnected.client.request({ type: 'hydrateSession', sessionId: task.id })
      if (
        result.type !== 'session' || result.session?.id !== task.id ||
        result.session.title !== task.title
      ) throw new Error('One could not hydrate the saved task after reconnecting over SSH.')
      if (movedPath && (result.session.workspace?.kind !== 'worktree' ||
          result.session.workspace.path !== movedPath))
        throw new Error('The moved SSH worktree did not survive reconnect.')
      if (movedPath) {
        await checkReclaimSpace(reconnected.client, project.id, movedPath, remote)
        await checkWorktree?.(reconnected.client, directory, async mode => {
          await reconnected.close()
          if (mode === 'restart') {
            if (await readFile(pidFile, 'utf8') !== pid)
              throw new Error('The SSH fixture daemon changed before restart.')
            await stopFixtureDaemon(Number(pid))
          }
          reconnected = await open(host, interactive, connectionDeadline())
          extraConnections++
          if (mode === 'restart') {
            const replacement = await readFile(pidFile, 'utf8')
            if (Number(replacement) === Number(pid)) throw new Error('The SSH daemon did not restart.')
            pid = replacement
          }
          return reconnected.client
        }, async () => {
          const sibling = await open(host, interactive, connectionDeadline())
          extraConnections++
          return { client: sibling.client, async close() { await sibling.close() } }
        })
      }
      if (await readFile(pidFile, 'utf8') !== pid)
        throw new Error('The packaged bootstrap did not reuse the live daemon.')
    } finally {
      await reconnected.close()
    }
    if (release === 'missing') {
      // Retire the actual OpenSSH master outside the registry. The closed
      // socket must trigger a silent retry without a manual connect call.
      const { registry, holdRefresh, verify } = remoteReconnectProbe(open)
      const catalogs = createDesktopWorkspaceCatalogs(registry, () => null)
      const initial = controls.length
      try {
        registry.setHosts([host])
        registry.start()
        await registry.connect(host.id)
        const original = registry.clientFor(host.id)
        const control = controls[initial]
        if (!original?.connected || !control)
          throw new Error('The SSH registry did not load the isolated host.')
        const identity = registry.identityFor(host.id)
        const scope = identity && await registry.terminalScopeFor(host.id, identity)
        if (!identity || !scope) throw new Error('Missing SSH terminal identity.')
        const bookmarks = createProjectBookmarks()
        const source = { ...project, key: JSON.stringify([host.id, project.id]), remote: { hostId: host.id, identity } }
        await bookmarks.prepare(source, registry)
        const visits = createDesktopNavigationHistory()
        const switchIndex = () => remoteSwitchRows(
          catalogs.remoteSidebarTasks(), catalogs, new Map([[identity, scope]]),
        ).history
        visits.bindRemoteTasks(switchIndex())
        visits.visit({ kind: 'remote', id: task.id, hostId: host.id, identity })
        visits.visit(projectsLocation(source))
        let record = ''
        const storage = { getItem: () => record, setItem: (_: string, data: string) => { record = data } }
        writeDesktopTaskHistory(storage, 'ssh', visits.snapshot(() => false, projectsLocation(source), bookmarks.lookup))
        const saved = visits.snapshot(() => false, projectsLocation(source), bookmarks.lookup).active
        if (!saved || saved.kind !== 'projects' || !('bookmark' in saved) || 'path' in saved)
          throw new Error('Remote project navigation did not produce a scoped bookmark.')
        const resumeAutomation = await stageSshAutomation(original, 'remote:' + host.id, identity, directory)
        const resume = await startSshTerminal(original, task.id, directory)
        const resumeExited = await startSshTerminal(original, task.id, directory, true)
        await holdRefresh(host.id)
        const stopped = await system.run('/usr/bin/ssh', [
          '-S', join(control, 'control'), '-O', 'exit', host.transport.destination,
        ], null, connectionDeadline())
        if (stopped.status !== 0) throw new Error('Could not stop the fixture SSH master.')
        const deadline = connectionDeadline()
        while (!deadline.aborted) {
          const next = registry.clientFor(host.id)
          if (next && next !== original && next.connected) break
          await Bun.sleep(50)
        }
        const next = registry.clientFor(host.id)
        const catalog = registry.state.hosts[host.id]?.catalog
        if (!next?.connected || next === original || original.connected ||
            controls.length !== initial + 2 || existsSync(control) ||
            !catalog || !('type' in catalog) || !catalog.sessions.some(row => row.id === task.id) ||
            await readFile(pidFile, 'utf8') !== pid)
          throw new Error('SSH master loss did not recover the task on a single replacement link.')
        if (registry.identityFor(host.id) !== identity ||
            await registry.terminalScopeFor(host.id, identity) !== scope)
          throw new Error('The replacement SSH connection lost its terminal identity.')
        const checkout = catalog.projects.find(row => row.id === project.id)
        if (!checkout) throw new Error('The remote checkout disappeared after reconnect.')
        const current = { ...source, ...checkout }
        const fresh = createProjectBookmarks()
        await fresh.prepare(current, registry)
        if (fresh.match(saved, [current], registry) !== current)
          throw new Error('Could not resolve the saved project after SSH reconnect.')
        const restored = createDesktopNavigationHistory()
        restored.restore(readDesktopTaskHistory(storage, 'ssh'), projectsLocation(current))
        restored.bindRemoteTasks(switchIndex())
        const back = restored.begin(-1, () => true)
        const target = back?.kind === 'remote' && catalogs.remoteHistoryTarget(back)
        if (!target || target.sessionId !== task.id || target.hostId !== host.id || target.identity !== identity)
          throw new Error('The saved Back visit did not resolve to the reconnected SSH task.')
        await writeFile(join(directory, 'release-shell'), '')
        await resume(next)
        await resumeExited(next)
        await resumeAutomation(next, registry.identityFor(host.id)!)
        const writer = await open(host, false, connectionDeadline())
        try {
          await verify(host.id, writer.client, project, task)
        } finally {
          await writer.close()
        }
      } finally {
        catalogs.dispose()
        await registry.stop()
      }
      console.log('One recovered the remote task history, Projects bookmark and live terminal after losing its OpenSSH master.')
    }
    checkReleaseRequests()
    if (promptCount !== (interactive ? 3 + extraConnections : 0))
      throw new Error('OpenSSH issued the wrong number of key passphrase prompts.')
    if (controls.some((path) => existsSync(path))) throw new Error('One left behind the SSH control directory.')
    for (const port of forwardPorts) {
      await rejects(() => Bun.connect({
        hostname: '127.0.0.1',
        port,
        socket: { open(socket) { socket.end() }, data() {} },
      }), { code: 'ECONNREFUSED' })
    }
  } finally {
    await releases.stop(true)
    if (server) {
      server.kill()
      await server.exited
    }
    const pid = Number(await readFile(pidFile, 'utf8').catch(() => ''))
    if (pid) await stopFixtureDaemon(pid)
    await rm(directory, { recursive: true, force: true })
  }
}

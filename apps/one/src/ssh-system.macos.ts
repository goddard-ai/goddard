import { DispatchQueue } from 'one/macos/Dispatch'
import {
  Bundle,
  FileHandle,
  FileManager,
  NSUUID,
  Pipe,
  Process,
  ProcessInfo,
} from 'one/macos/Foundation'
import { NWListener, NWParameters } from 'one/macos/Network'
import type { SshSystem } from './ssh-batch-platform'
import { RemoteTransportCleanupError } from './remote-daemons'

/** Native process and ephemeral-port operations used by the batch SSH transport. */
export function createMacSshSystem(): SshSystem {
  const files = FileManager.default
  return {
    async createControlDirectory() {
      const path = `/tmp/gd-one-ssh-${NSUUID.init().uuidString.toLowerCase()}`
      files.createDirectoryAtPathWithIntermediateDirectoriesAttributes(
        path,
        false,
        new Map([['posixPermissions', 0o700]]),
      )
      return path
    },
    async removeControlDirectory(path) {
      if (!/^\/tmp\/gd-one-ssh-[0-9a-f-]+$/.test(path))
        throw new Error('Invalid SSH control directory.')
      files.removeItemAtPath(path)
    },
    controlExists: (path) => files.fileExistsAtPath(path),
    daemonPath() {
      const executable = Bundle.main.executablePath
      if (!executable || !executable.includes('/'))
        throw new Error('The bundled daemon is unavailable.')
      const path = `${executable.slice(0, executable.lastIndexOf('/'))}/goddard-daemon`
      if (!files.isExecutableFile(path)) throw new Error('The bundled daemon is unavailable.')
      return path
    },
    async allocatePort(signal) {
      if (signal.aborted) throw new Error('SSH port allocation was cancelled.')
      const parameters = NWParameters.tcp
      parameters.requiredInterfaceType = 'loopback'
      const listener = NWListener.initUsingOn(parameters, 'any')
      listener.newConnectionHandler = (connection) => connection.cancel()
      try {
        listener.start(DispatchQueue.main)
        const deadline = Date.now() + 3000
        while (!signal.aborted && Date.now() < deadline) {
          const port = listener.port
          if (typeof port === 'number' && Number.isInteger(port) && port > 0 && port <= 65535)
            return port
          await new Promise<void>((resolve) => setTimeout(resolve, 20))
        }
        throw new Error('Could not allocate an SSH port.')
      } finally {
        listener.cancel()
      }
    },
    async run(executable, args, input, signal) {
      if (signal.aborted) throw new Error('SSH command was cancelled.')
      const process = Process.init()
      const output = Pipe.init()
      const reader = output.fileHandleForReading
      const decoder = new TextDecoder()
      const stdin = input && 'text' in input ? Pipe.init() : null
      const file = input && 'file' in input ? FileHandle.initForReadingAtPath(input.file) : null
      if (input && 'file' in input && !file) throw new Error('The bundled daemon is unavailable.')
      const bytes = input && 'text' in input ? new TextEncoder().encode(input.text) : null
      if (bytes && bytes.byteLength > 8192) throw new Error('The SSH command is too large.')
      let stdout = ''
      let size = 0
      let exit: number | undefined
      let eof = false
      let failure: Error | undefined
      let timeout: ReturnType<typeof setTimeout> | undefined
      let hardTimeout: ReturnType<typeof setTimeout> | undefined
      let settled = false
      const env: Record<string, string> = {
        ...ProcessInfo.processInfo.environment,
        SSH_ASKPASS_REQUIRE: 'never',
      }
      delete env.SSH_ASKPASS
      delete env.DISPLAY
      delete env.GODDARD_DAEMON_TOKEN
      process.launchPath = executable
      process.arguments = args
      process.environment = env
      process.standardInput = stdin ?? file ?? FileHandle.nullDevice
      process.standardOutput = output
      process.standardError = FileHandle.nullDevice
      return await new Promise((resolve, reject) => {
        const cleanup = () => {
          signal.removeEventListener('abort', cancel)
          if (timeout !== undefined) clearTimeout(timeout)
          if (hardTimeout !== undefined) clearTimeout(hardTimeout)
          reader.readabilityHandler = null
          try {
            reader.close()
          } catch {}
          try {
            stdin?.fileHandleForWriting.close()
          } catch {}
          try {
            file?.close()
          } catch {}
        }
        const finish = () => {
          if (settled || exit === undefined || !eof) return
          settled = true
          cleanup()
          if (failure) reject(failure)
          else resolve({ status: exit, stdout: stdout + decoder.decode() })
        }
        const cancel = () => {
          if (settled || failure) return
          failure = new Error('The SSH command was cancelled or timed out.')
          try {
            if (process.isRunning) process.terminate()
          } catch {}
          hardTimeout = setTimeout(() => {
            if (settled) return
            settled = true
            cleanup()
            reject(new RemoteTransportCleanupError('The SSH command did not stop.'))
          }, 2000)
        }
        reader.readabilityHandler = (handle) => {
          try {
            const data = handle.availableData
            if (!data.byteLength) {
              eof = true
              finish()
              return
            }
            size += data.byteLength
            if (size > 65536) {
              cancel()
              return
            }
            stdout += decoder.decode(data, { stream: true })
          } catch {
            eof = true
            cancel()
            finish()
          }
        }
        process.terminationHandler = (child) => {
          exit = child.terminationStatus
          finish()
        }
        signal.addEventListener('abort', cancel, { once: true })
        timeout = setTimeout(cancel, 120000)
        try {
          process.run()
          output.fileHandleForWriting.close()
          if (stdin && bytes) {
            stdin.fileHandleForReading.close()
            stdin.fileHandleForWriting.write(bytes.buffer as ArrayBuffer)
            stdin.fileHandleForWriting.close()
          }
          file?.close()
          if (signal.aborted) cancel()
        } catch {
          if (process.isRunning) cancel()
          else {
            settled = true
            cleanup()
            reject(new Error('Could not start the SSH command.'))
          }
        }
      })
    },
  }
}

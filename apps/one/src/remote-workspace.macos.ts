import type { WakuClient } from '@waku/client'
import { readMacRemoteHosts } from './remote-hosts.macos'
import { createRemoteWorkspaceMount, type RemoteWorkspace } from './remote-workspace'
import { createMacRemoteFactory } from './ssh-remote.macos'

const mount = createRemoteWorkspaceMount()

export function mountMacRemoteWorkspace(
  local: () => WakuClient | null,
  publish: (workspace: RemoteWorkspace | null) => void,
  failed: () => void,
) {
  return mount(readMacRemoteHosts, createMacRemoteFactory(), local, publish, failed)
}

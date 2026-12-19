import type { AgentSession, WakuClient } from '@waku/client'
import type { RemoteHost } from './remote-host-records'
import { readMacRemoteHosts } from './remote-hosts.macos'
import { createRemoteWorkspaceMount, type RemoteWorkspace } from './remote-workspace-mount'
import { createMacRemoteFactory } from './ssh-remote.macos'

const mount = createRemoteWorkspaceMount()

export function mountMacRemoteWorkspace(
  local: () => WakuClient | null,
  publish: (workspace: RemoteWorkspace | null) => void,
  failed: () => void,
  unconfirmed: (host: RemoteHost, task: AgentSession, dismiss?: () => void) => void,
) {
  return mount(readMacRemoteHosts, createMacRemoteFactory(), local, publish, failed, unconfirmed)
}

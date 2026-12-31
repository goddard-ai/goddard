import {
  PROTOCOL_VERSION,
  type ClientMessage,
  type Command,
  type DaemonSettings,
  type AutomationsState,
  type FriendsState,
  type PairingState,
  type ReplayCursor,
  type ResponsePayload,
  type SequencedEvent,
  type ServerMessage,
  type WireTranslation,
} from "./generated";
import type { Translator } from "./transcript-presentation";
import { UnfilteredAttention } from "./unfiltered-attention";

const NIL_UUID = "00000000-0000-0000-0000-000000000000";
const OPEN = 1;
const MAX_BUFFERED_EVENTS_PER_RUNTIME = 4096;

export type EventListener = (event: SequencedEvent) => void;
export type WakuConnectionState = "disconnected" | "connecting" | "connected";
export type ConnectionStateListener = (state: WakuConnectionState) => void;

/** A `bossSpeechRequested` broadcast — the boss asking connected clients
 * to voice an utterance through their speech pipeline. Live-only: a client
 * that missed the moment does not replay it. */
export interface BossSpeechRequest {
  requestId: string;
  parts: string[];
}

/** A `bossBrowseRequested` broadcast — the boss asking clients to open a
 * URL in its managed chat panel. */
export interface BossBrowseRequest {
  requestId: string;
  /** The boss session whose panel should reveal the page. */
  sessionId: string;
  url: string;
  title: string | null;
}

export interface WebSocketLike {
  readonly readyState: number;
  send(data: string): void;
  close(code?: number, reason?: string): void;
  addEventListener(type: "open", listener: () => void): void;
  addEventListener(type: "message", listener: (event: MessageEvent) => void): void;
  addEventListener(type: "error", listener: () => void): void;
  addEventListener(type: "close", listener: (event: CloseEvent) => void): void;
}

export interface WakuClientOptions {
  /** A daemon address (`127.0.0.1:34123`) or complete ws(s) URL. */
  address: string;
  token: string;
  clientId?: string;
  requestTimeoutMs?: number;
  /** How long a handshake may take before the attempt fails as `timeout`. */
  connectTimeoutMs?: number;
  /** Set false for RPC-only connections to discard runtime events and replay cursors. Defaults to true. */
  receiveRuntimeEvents?: boolean;
  /** Disable replay buffering for runtimes that have no local subscriber. */
  bufferUnsubscribedRuntimeEvents?: boolean;
  /** Retain bounded pending controls when a daemon lacks task-view snapshots. */
  retainUnfilteredAttention?: boolean;
  webSocketFactory?: (url: string) => WebSocketLike;
  randomUUID?: () => string;
  now?: () => number;
}

export interface RequestOptions {
  /** Overrides the client-wide request timeout. Null waits until reply or disconnect. */
  timeoutMs?: number | null;
}

export class WakuRpcError extends Error {
  /** The i18n semantic the daemon shipped beside `message`, when it knew it. */
  readonly i18n?: WireTranslation;

  constructor(message: string, i18n?: WireTranslation) {
    super(message);
    this.name = "WakuRpcError";
    this.i18n = i18n;
  }

  /** The message rendered in the caller's locale when a translator and a
   * semantic are both present; the daemon's fallback text otherwise. */
  localizedMessage(t?: Translator): string {
    return this.i18n && t ? t(this.i18n.key, this.i18n.args) : this.message;
  }
}

/** Why a connection attempt failed or an established connection ended. */
export type WakuConnectionFailure =
  /** The daemon refused the token. */
  | "rejected"
  /** The daemon speaks another protocol version. */
  | "protocol"
  /** Whatever answered did not speak the Goddard protocol. */
  | "handshake"
  /** The socket failed or closed before the handshake completed. */
  | "unreachable"
  /** The handshake did not settle within `connectTimeoutMs`. */
  | "timeout"
  /** An established connection closed. */
  | "closed"
  /** `disconnect()` ended the attempt. */
  | "aborted";

export class WakuConnectionError extends Error {
  readonly kind: WakuConnectionFailure;

  constructor(kind: WakuConnectionFailure, message: string) {
    super(message);
    this.name = "WakuConnectionError";
    this.kind = kind;
  }

  /** True when a later attempt could succeed without anyone changing anything. */
  get retryable(): boolean {
    return this.kind === "unreachable" || this.kind === "timeout" || this.kind === "closed";
  }
}

interface PendingRequest {
  resolve: (payload: ResponsePayload) => void;
  reject: (error: Error) => void;
  timeout: ReturnType<typeof setTimeout> | null;
}

interface LastSequence {
  epoch: string;
  sequence: number;
}

/** Browser-safe client for Goddard's versioned JSON-over-WebSocket protocol. */
export class WakuClient {
  readonly clientId: string;

  private readonly address: string;
  private readonly token: string;
  private readonly requestTimeoutMs: number;
  private readonly connectTimeoutMs: number;
  private readonly receiveRuntimeEvents: boolean;
  private readonly bufferUnsubscribedRuntimeEvents: boolean;
  private readonly retainUnfilteredAttention: boolean;
  private readonly socketFactory: (url: string) => WebSocketLike;
  private readonly randomUUID: () => string;
  private readonly now: () => number;
  private socket?: WebSocketLike;
  private state: WakuConnectionState = "disconnected";
  private pending = new Map<string, PendingRequest>();
  private subscriptions = new Map<string, Set<EventListener>>();
  private runtimeControlListeners = new Set<EventListener>();
  private pendingEvents = new Map<string, SequencedEvent[]>();
  private unfilteredAttention = new UnfilteredAttention();
  private replayUnfilteredFromStart = false;
  private taskStateListeners = new Set<(revision: number) => void>();
  private settingsListeners = new Set<(settings: DaemonSettings) => void>();
  private friendFeed?: { sessionId: string; event: EventListener; closed(revoked: boolean): void };
  private automationListeners = new Set<(state: AutomationsState) => void>();
  private friendsListeners = new Set<(state: FriendsState) => void>();
  private pairingListeners = new Set<(state: PairingState) => void>();
  private bossSpeechListeners = new Set<(request: BossSpeechRequest) => void>();
  private wireframePreviewListeners = new Set<(session: string, path: string) => void>();
  private wireframeCommentListeners = new Set<(session: string, document: string) => void>();
  private bossBrowseListeners = new Set<(request: BossBrowseRequest) => void>();
  private connectionStateListeners = new Set<ConnectionStateListener>();
  private sequences = new Map<string, LastSequence>();
  private connectionGeneration = 0;
  private rejectConnect?: (error: Error) => void;
  private receivedAt = 0;
  private disconnectReason: string | null = null;
  private daemonVersion: string | null = null;
  private supportsLandingQueue = false;
  private supportsLandingReceipts = false;
  private supportsTranscriptWindows = false;
  private supportsCheckedAutoTitle = false;
  private supportsCheckedRewind = false;
  private supportsCheckedResponseFork = false;
  private supportsResponseForkReceipts = false;
  private supportsTaskViews = false;
  private supportsAgentCli = false;
  private landingListeners = new Set<(queueId: string, revision: number) => void>();
  private daemonCommit: string | null = null;

  constructor(options: WakuClientOptions) {
    this.address = options.address;
    this.token = options.token;
    this.requestTimeoutMs = options.requestTimeoutMs ?? 120_000;
    this.connectTimeoutMs = options.connectTimeoutMs ?? 15_000;
    this.receiveRuntimeEvents = options.receiveRuntimeEvents ?? true;
    this.bufferUnsubscribedRuntimeEvents = options.bufferUnsubscribedRuntimeEvents ?? true;
    this.retainUnfilteredAttention = options.retainUnfilteredAttention ?? false;
    this.socketFactory =
      options.webSocketFactory ??
      ((url) => {
        if (typeof WebSocket === "undefined") {
          throw new Error("WebSocket is unavailable; provide webSocketFactory");
        }
        return new WebSocket(url);
      });
    this.randomUUID =
      options.randomUUID ??
      (() => {
        if (typeof crypto === "undefined" || !crypto.randomUUID) {
          throw new Error("crypto.randomUUID is unavailable; provide randomUUID");
        }
        return crypto.randomUUID();
      });
    this.now = options.now ?? Date.now;
    this.clientId = options.clientId ?? this.randomUUID();
  }

  /** HTTP routes share the socket host. Never forward connection credentials. */
  get httpOrigin(): string {
    const url = new URL(daemonUrl(this.address));
    return (url.protocol === "wss:" ? "https://" : "http://") + url.host;
  }

  get connected(): boolean {
    return this.state === "connected";
  }

  createOperationId(): string { return this.randomUUID(); }

  get landingQueueAvailable(): boolean { return this.supportsLandingQueue; }
  get landingReceiptsAvailable(): boolean { return this.supportsLandingReceipts; }

  get transcriptWindowsAvailable(): boolean { return this.supportsTranscriptWindows; }
  get checkedAutoTitleAvailable(): boolean { return this.supportsCheckedAutoTitle; }
  get checkedRewindAvailable(): boolean { return this.supportsCheckedRewind; }
  get checkedResponseForkAvailable(): boolean { return this.supportsCheckedResponseFork; }
  get responseForkReceiptsAvailable(): boolean { return this.supportsResponseForkReceipts; }

  get taskViewsAvailable(): boolean { return this.supportsTaskViews; }
  get agentCliAvailable(): boolean { return this.supportsAgentCli; }

  get runtimeEventsEnabled(): boolean { return this.receiveRuntimeEvents; }

  subscribeLandingQueue(listener: (queueId: string, revision: number) => void): () => void {
    this.landingListeners.add(listener);
    return () => { this.landingListeners.delete(listener); };
  }

  get connectionState(): WakuConnectionState {
    return this.state;
  }

  /** When the daemon last sent anything on the current or most recent connection; 0 before the first. */
  get lastMessageAt(): number {
    return this.receivedAt;
  }

  /** The close reason of the last established connection that ended remotely, when the peer gave one. */
  get lastDisconnectReason(): string | null {
    return this.disconnectReason;
  }

  /** Version string the daemon reported in its hello; null until the first handshake. */
  get version(): string | null {
    return this.daemonVersion;
  }

  /** Build commit the daemon reported in its hello, when the build had a checkout to stamp. */
  get commit(): string | null {
    return this.daemonCommit;
  }

  /** Connects, or reconnects while replaying events after the last seen sequence. */
  connect(): Promise<void> {
    if (this.state === "connected") return Promise.resolve();
    if (this.state === "connecting") {
      return Promise.reject(new Error("Goddard client is already connecting"));
    }

    this.setConnectionState("connecting");
    this.supportsTranscriptWindows = false;
    this.supportsCheckedAutoTitle = false;
    this.supportsCheckedRewind = false;
    this.supportsCheckedResponseFork = false;
    this.supportsResponseForkReceipts = false;
    this.supportsTaskViews = false;
    this.supportsAgentCli = false;
    const generation = ++this.connectionGeneration;
    let socket: WebSocketLike;
    try {
      socket = this.socketFactory(daemonUrl(this.address));
    } catch (error) {
      this.setConnectionState("disconnected");
      return Promise.reject(asError(error));
    }
    this.socket = socket;

    return new Promise((resolve, reject) => {
      let handshakeSettled = false;
      let established = false;
      let socketErrored = false;
      let connectTimer: ReturnType<typeof setTimeout> | undefined;
      const failHandshake = (error: Error) => {
        if (handshakeSettled) return;
        handshakeSettled = true;
        clearTimeout(connectTimer);
        if (this.rejectConnect === failHandshake) this.rejectConnect = undefined;
        this.setConnectionState("disconnected");
        reject(error);
      };
      this.rejectConnect = failHandshake;
      connectTimer = setTimeout(() => {
        if (handshakeSettled) return;
        // Abandon the socket: whatever it reports later must not touch this
        // client, which may already be on its next attempt.
        ++this.connectionGeneration;
        if (this.socket === socket) this.socket = undefined;
        failHandshake(
          new WakuConnectionError("timeout", "timed out connecting to Goddard daemon"),
        );
        socket.close(1000, "connect timeout");
      }, this.connectTimeoutMs);

      socket.addEventListener("open", () => {
        if (generation !== this.connectionGeneration) return;
        const hello: ClientMessage = {
          type: "hello",
          protocolVersion: PROTOCOL_VERSION,
          token: this.token,
          clientId: this.clientId,
          resumeFrom: this.replayUnfilteredFromStart ? [] : this.replayCursors(),
        };
        socket.send(JSON.stringify(hello));
      });
      socket.addEventListener("message", (event) => {
        if (generation !== this.connectionGeneration) return;
        this.receivedAt = this.now();
        let message: ServerMessage;
        let wireLength: number;
        try {
          const wire = String(event.data);
          wireLength = wire.length;
          message = JSON.parse(wire) as ServerMessage;
        } catch {
          failHandshake(
            new WakuConnectionError("handshake", "Goddard daemon sent invalid JSON"),
          );
          return;
        }

        if (!handshakeSettled) {
          if (message.type === "hello") {
            if (message.protocolVersion !== PROTOCOL_VERSION) {
              failHandshake(
                new WakuConnectionError(
                  "protocol",
                  `daemon protocol ${message.protocolVersion} does not match client protocol ${PROTOCOL_VERSION}`,
                ),
              );
              socket.close(1002, "protocol version mismatch");
              return;
            }
            this.daemonVersion = message.daemonVersion;
            this.supportsLandingQueue = message.landingQueueAvailable ?? false;
            this.supportsLandingReceipts = message.landingReceiptsAvailable ?? false;
            this.supportsTranscriptWindows = message.transcriptWindowsAvailable ?? false;
            this.supportsCheckedAutoTitle = message.checkedAutoTitleAvailable ?? false;
            this.supportsCheckedRewind = message.checkedRewindAvailable ?? false;
            this.supportsCheckedResponseFork = message.checkedResponseForkAvailable ?? false;
            this.supportsResponseForkReceipts = message.responseForkReceiptsAvailable ?? false;
            this.supportsTaskViews = message.taskViewsAvailable ?? false;
            this.supportsAgentCli = message.agentCliAvailable ?? false;
            this.replayUnfilteredFromStart = false;
            this.daemonCommit = message.daemonCommit;
            handshakeSettled = true;
            established = true;
            clearTimeout(connectTimer);
            if (this.rejectConnect === failHandshake) this.rejectConnect = undefined;
            this.setConnectionState("connected");
            resolve();
            return;
          }
          if (message.type === "rejected") {
            failHandshake(rejectionError(message.message));
            socket.close(1008, "authentication rejected");
            return;
          }
          failHandshake(
            new WakuConnectionError(
              "handshake",
              "Goddard daemon sent an invalid handshake response",
            ),
          );
          socket.close(1002, "invalid handshake");
          return;
        }
        this.handleMessage(message, wireLength);
      });
      socket.addEventListener("error", () => {
        // React Native puts the useful native network error on the close
        // event's reason, immediately after this otherwise-empty error event.
        socketErrored = true;
      });
      socket.addEventListener("close", (event) => {
        if (generation !== this.connectionGeneration) return;
        const reason = event.reason?.trim();
        if (established) this.disconnectReason = reason || null;
        failHandshake(
          new WakuConnectionError(
            "unreachable",
            reason ||
              (socketErrored
                ? "Goddard daemon connection failed"
                : "Goddard daemon disconnected during handshake"),
          ),
        );
        this.markDisconnected(
          new WakuConnectionError("closed", "Goddard daemon disconnected"),
        );
      });
    });
  }

  request(
    command: Command,
    sessionId = NIL_UUID,
    runtimeId = NIL_UUID,
    options: RequestOptions = {},
  ): Promise<ResponsePayload> {
    let socket: WebSocketLike;
    try {
      socket = this.requireSocket();
    } catch (error) {
      return Promise.reject(asError(error));
    }
    const requestId = this.randomUUID();
    const message: ClientMessage = {
      type: "request",
      requestId,
      sessionId,
      runtimeId,
      command,
    };

    return new Promise((resolve, reject) => {
      const timeout = options.timeoutMs === null ? null : setTimeout(() => {
        this.pending.delete(requestId);
        reject(new Error("timed out waiting for Goddard daemon"));
      }, options.timeoutMs ?? this.requestTimeoutMs);
      this.pending.set(requestId, { resolve, reject, timeout });
      try {
        socket.send(JSON.stringify(message));
      } catch (error) {
        if (timeout !== null) clearTimeout(timeout);
        this.pending.delete(requestId);
        reject(asError(error));
      }
    });
  }

  async notify(
    command: Command,
    sessionId = NIL_UUID,
    runtimeId = NIL_UUID,
  ): Promise<void> {
    const message: ClientMessage = {
      type: "request",
      // The nil request id is the protocol's fire-and-forget marker. Runtime
      // ordering is preserved, but high-frequency controls such as terminal
      // input do not create response traffic or response-cache entries.
      requestId: NIL_UUID,
      sessionId,
      runtimeId,
      command,
    };
    this.requireSocket().send(JSON.stringify(message));
  }

  subscribe(sessionId: string, runtimeId: string, listener: EventListener): () => void {
    const key = subscriptionKey(sessionId, runtimeId);
    let listeners = this.subscriptions.get(key);
    if (!listeners) {
      listeners = new Set();
      this.subscriptions.set(key, listeners);
    }
    listeners.add(listener);
    if (
      this.retainUnfilteredAttention && !this.supportsTaskViews &&
      !this.bufferUnsubscribedRuntimeEvents
    ) {
      for (const event of this.unfilteredAttention.forRuntime(key)) listener(event);
    }
    const buffered = this.pendingEvents.get(key);
    if (buffered) {
      this.pendingEvents.delete(key);
      for (const event of buffered) listener(event);
    }
    return () => {
      listeners?.delete(listener);
      if (listeners?.size === 0) {
        this.subscriptions.delete(key);
        if (!this.bufferUnsubscribedRuntimeEvents) {
          this.pendingEvents.delete(key);
          this.sequences.delete(key);
        }
      }
    };
  }

  /** Observe lightweight control events even when no transcript is subscribed. */
  subscribeRuntimeControls(listener: EventListener): () => void {
    this.runtimeControlListeners.add(listener);
    return () => { this.runtimeControlListeners.delete(listener); };
  }

  subscribeTaskState(listener: (revision: number) => void): () => void {
    this.taskStateListeners.add(listener);
    return () => this.taskStateListeners.delete(listener);
  }

  /** Every `settingsChanged` the daemon broadcasts — a client edit or an
   * agent settings write — lands here as the authoritative document. */
  subscribeSettings(listener: (settings: DaemonSettings) => void): () => void {
    this.settingsListeners.add(listener);
    return () => this.settingsListeners.delete(listener);
  }

  /** Borrowed sessions keep the peer's runtime IDs. Local task-view filters
   * cannot register those IDs, so give this feed its own detail connection. */
  friendSessionFeed(sessionId: string, event: EventListener, closed: (revoked: boolean) => void) {
    const feed = new WakuClient({
      address: this.address,
      token: this.token,
      webSocketFactory: this.socketFactory,
      randomUUID: this.randomUUID,
      connectTimeoutMs: this.connectTimeoutMs,
      requestTimeoutMs: this.requestTimeoutMs,
      bufferUnsubscribedRuntimeEvents: false,
    });
    feed.friendFeed = { sessionId, event, closed };
    return feed;
  }

  subscribeAutomations(listener: (state: AutomationsState) => void): () => void {
    this.automationListeners.add(listener);
    return () => this.automationListeners.delete(listener);
  }

  subscribeFriends(listener: (state: FriendsState) => void): () => void {
    this.friendsListeners.add(listener);
    return () => this.friendsListeners.delete(listener);
  }

  /** Every `pairingChanged` the daemon broadcasts — pair requests arriving
   * or resolving, paired clients being revoked — lands here as the
   * authoritative document. */
  subscribePairing(listener: (state: PairingState) => void): () => void {
    this.pairingListeners.add(listener);
    return () => this.pairingListeners.delete(listener);
  }

  /** Every `bossSpeechRequested` the daemon broadcasts — the boss asking
   * connected clients to voice an utterance. Clients without a voice
   * feature ignore it. */
  subscribeBossSpeech(listener: (request: BossSpeechRequest) => void): () => void {
    this.bossSpeechListeners.add(listener);
    return () => this.bossSpeechListeners.delete(listener);
  }

  /** Every `bossBrowseRequested` the daemon broadcasts — the boss asking
   * clients to open a URL in the named boss session's panel. */
  subscribeBossBrowse(listener: (request: BossBrowseRequest) => void): () => void {
    this.bossBrowseListeners.add(listener);
    return () => this.bossBrowseListeners.delete(listener);
  }

  subscribeWireframePreviews(listener: (session: string, path: string) => void): () => void {
    this.wireframePreviewListeners.add(listener);
    return () => this.wireframePreviewListeners.delete(listener);
  }

  subscribeWireframeComments(listener: (session: string, document: string) => void): () => void {
    this.wireframeCommentListeners.add(listener);
    return () => this.wireframeCommentListeners.delete(listener);
  }

  /** Observes connection changes, including remote socket closure. */
  subscribeConnectionState(listener: ConnectionStateListener): () => void {
    this.connectionStateListeners.add(listener);
    listener(this.state);
    return () => this.connectionStateListeners.delete(listener);
  }

  replayCursors(): ReplayCursor[] {
    return [...this.sequences].map(([key, cursor]) => {
      const [sessionId, runtimeId] = key.split(":", 2) as [string, string];
      return { sessionId, runtimeId, ...cursor };
    });
  }

  /** Closes only this client connection; it never stops a remotely managed daemon. */
  disconnect(): void {
    this.rejectConnect?.(new WakuConnectionError("aborted", "Goddard client disconnected"));
    ++this.connectionGeneration;
    const socket = this.socket;
    this.socket = undefined;
    this.markDisconnected(new WakuConnectionError("aborted", "Goddard client disconnected"));
    socket?.close(1000, "client disconnected");
  }

  /** Explicitly requests daemon shutdown, then closes this connection. */
  shutdownDaemon(): void {
    const socket = this.requireSocket();
    socket.send(JSON.stringify({ type: "shutdown" } satisfies ClientMessage));
    this.disconnect();
  }

  private requireSocket(): WebSocketLike {
    if (this.state !== "connected" || !this.socket || this.socket.readyState !== OPEN) {
      throw new Error("Goddard daemon is disconnected");
    }
    return this.socket;
  }

  private handleMessage(message: ServerMessage, wireLength: number): void {
    if (message.type === "response") {
      const pending = this.pending.get(message.requestId);
      if (!pending) return;
      this.pending.delete(message.requestId);
      if (pending.timeout !== null) clearTimeout(pending.timeout);
      if (message.outcome.status === "ok") pending.resolve(message.outcome.payload);
      else
        pending.reject(
          new WakuRpcError(
            message.outcome.error.message,
            message.outcome.error.i18n ?? undefined,
          ),
        );
      return;
    }
    if (message.type === "friendSessionClosed") {
      if (message.sessionId === this.friendFeed?.sessionId) this.friendFeed.closed(message.revoked);
      return;
    }
    if (message.type === "event") {
      if (this.friendFeed) {
        if (message.sessionId === this.friendFeed.sessionId) this.friendFeed.event(message);
        return;
      }
      if (!this.receiveRuntimeEvents) return;
      const key = subscriptionKey(message.sessionId, message.runtimeId);
      if (
        this.retainUnfilteredAttention && !this.supportsTaskViews &&
        !this.bufferUnsubscribedRuntimeEvents
      )
        this.unfilteredAttention.observe(key, message, wireLength);
      if (["permission", "userInputRequested", "requestSettled", "processExited"].includes(message.event.kind)) {
        for (const listener of this.runtimeControlListeners) listener(message);
      }
      const listeners = this.subscriptions.get(key);
      if (!listeners?.size && !this.bufferUnsubscribedRuntimeEvents) return;
      const previous = this.sequences.get(key);
      if (
        previous?.epoch === message.epoch &&
        message.sequence <= previous.sequence
      ) {
        return;
      }
      this.sequences.set(key, {
        epoch: message.epoch,
        sequence: message.sequence,
      });
      if (listeners?.size) {
        for (const listener of listeners) listener(message);
      } else {
        const buffered = this.pendingEvents.get(key) ?? [];
        buffered.push(message);
        if (buffered.length > MAX_BUFFERED_EVENTS_PER_RUNTIME) {
          buffered.splice(0, buffered.length - MAX_BUFFERED_EVENTS_PER_RUNTIME);
        }
        this.pendingEvents.set(key, buffered);
      }
      return;
    }
    if (message.type === "landingQueueChanged") {
      for (const listener of this.landingListeners) listener(message.queueId, message.revision);
      return;
    }
    if (message.type === "taskStateChanged") {
      for (const listener of this.taskStateListeners) listener(message.revision);
      return;
    }
    if (message.type === "settingsChanged") {
      for (const listener of this.settingsListeners) listener(message.settings);
      return;
    }
    if (message.type === "automationsChanged") {
      for (const listener of this.automationListeners) listener(message.state);
      return;
    }
    if (message.type === "friendsChanged") {
      for (const listener of this.friendsListeners) listener(message.state);
      return;
    }
    if (message.type === "pairingChanged") {
      for (const listener of this.pairingListeners) listener(message.state);
      return;
    }
    if (message.type === "bossSpeechRequested") {
      const request: BossSpeechRequest = {
        requestId: message.requestId,
        parts: message.parts,
      };
      for (const listener of this.bossSpeechListeners) listener(request);
      return;
    }
    if (message.type === "wireframePreviewRequested") {
      for (const listener of this.wireframePreviewListeners) listener(message.sessionId, message.path);
      return;
    }
    if (message.type === "wireframeCommentsChanged") {
      for (const listener of this.wireframeCommentListeners) listener(message.sessionId, message.document);
      return;
    }
    if (message.type === "bossBrowseRequested") {
      const request: BossBrowseRequest = {
        requestId: message.requestId,
        sessionId: message.sessionId,
        url: message.url,
        title: message.title,
      };
      for (const listener of this.bossBrowseListeners) listener(request);
      return;
    }
    if (message.type === "shuttingDown") {
      this.socket?.close(1000, "daemon shutting down");
    }
  }

  /** Drops the socket and settles its requests before telling listeners, so a
   * listener that reconnects on the spot works against a consistent client. */
  private markDisconnected(error: Error): void {
    this.socket = undefined;
    if (this.retainUnfilteredAttention && !this.supportsTaskViews) {
      this.unfilteredAttention.clear();
      // Rebuild pending controls from the bounded server journal. Keep the
      // local sequence filter so existing subscribers do not replay deltas.
      this.replayUnfilteredFromStart = true;
    }
    const pending = [...this.pending.values()];
    this.pending.clear();
    for (const request of pending) {
      if (request.timeout !== null) clearTimeout(request.timeout);
      request.reject(error);
    }
    this.setConnectionState("disconnected");
  }

  private setConnectionState(state: WakuConnectionState): void {
    if (this.state === state) return;
    this.state = state;
    for (const listener of this.connectionStateListeners) listener(state);
  }
}

/** The terminal answer to a pair request — the daemon owner's decision. */
export type PairOutcome =
  | { status: "granted"; token: string; daemonName: string }
  | { status: "declined"; message: string };

export interface PairOptions {
  /** Bounds the whole exchange; the daemon also expires unanswered
   * requests on its own clock. Defaults to just past that expiry. */
  timeoutMs?: number;
  webSocketFactory?: (url: string) => WebSocketLike;
}

/** Ask the daemon at `address` for a client token on this device's
 * behalf. The socket stays open while the owner decides; `pairPending`
 * means a human is looking at it. Rejects only on transport failure —
 * a refusal resolves as `declined`, not an error. */
export function requestPair(
  address: string,
  deviceName: string,
  options: PairOptions = {},
): Promise<PairOutcome> {
  const timeoutMs = options.timeoutMs ?? 100_000;
  const socketFactory =
    options.webSocketFactory ??
    ((url) => {
      if (typeof WebSocket === "undefined") {
        throw new Error("WebSocket is unavailable; provide webSocketFactory");
      }
      return new WebSocket(url);
    });
  return new Promise((resolve, reject) => {
    let settled = false;
    let socket: WebSocketLike;
    const finish = (fn: () => void) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      fn();
    };
    const timer = setTimeout(() => {
      finish(() => {
        socket.close(1000, "pair timeout");
        reject(new Error("pair request timed out waiting for approval"));
      });
    }, timeoutMs);
    try {
      socket = socketFactory(daemonUrl(address));
    } catch (error) {
      finish(() => reject(asError(error)));
      return;
    }
    socket.addEventListener("open", () => {
      const request: ClientMessage = {
        type: "pairRequest",
        protocolVersion: PROTOCOL_VERSION,
        deviceName,
      };
      socket.send(JSON.stringify(request));
    });
    socket.addEventListener("message", (event) => {
      let message: ServerMessage;
      try {
        message = JSON.parse(String(event.data)) as ServerMessage;
      } catch {
        finish(() => reject(new Error("Goddard daemon sent invalid JSON")));
        return;
      }
      if (message.type === "pairPending") return;
      if (message.type === "pairGranted") {
        finish(() =>
          resolve({ status: "granted", token: message.token, daemonName: message.daemonName }),
        );
        socket.close(1000, "paired");
        return;
      }
      if (message.type === "pairDeclined") {
        finish(() => resolve({ status: "declined", message: message.message }));
        socket.close(1000, "declined");
        return;
      }
      finish(() => reject(new Error("Goddard daemon sent an invalid pairing response")));
    });
    socket.addEventListener("close", () => {
      finish(() => reject(new Error("Goddard daemon disconnected during pairing")));
    });
  });
}

export function daemonUrl(address: string): string {
  const normalized = /^(?:ws|wss):\/\//.test(address) ? address : `ws://${address}`;
  const url = new URL(normalized);
  url.pathname = "/v1";
  url.search = "";
  url.hash = "";
  return url.toString();
}

function subscriptionKey(sessionId: string, runtimeId: string): string {
  return `${sessionId}:${runtimeId}`;
}

/** The daemon rejects an unsupported protocol before it can say hello, so a
 * version mismatch arrives as a rejection rather than a mismatched hello. */
function rejectionError(message: string): WakuConnectionError {
  const kind = /^protocol \d+ is unsupported/.test(message) ? "protocol" : "rejected";
  return new WakuConnectionError(kind, `daemon rejected connection: ${message}`);
}

function asError(error: unknown): Error {
  return error instanceof Error ? error : new Error(String(error));
}

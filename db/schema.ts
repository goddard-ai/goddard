/**
 * Goddard local state schema.
 *
 * Drizzle is a build-time tool here: `bun run db:generate` diffs this file and
 * writes plain SQL into `db/migrations`, which the Rust app applies at startup
 * (see `apply_migrations` in `src/persistence.rs`). drizzle-orm never ships in
 * the binary — Rust owns every query.
 *
 * Session history is kept out of the `sessions` row: the row holds only what
 * the session list renders, so listing is a scan over narrow rows. The
 * transcript lives in `session_details`, `session_detail_chunks` and
 * `messages`, fetched only when a session is opened.
 */

import { sql } from "drizzle-orm";
import { blob, index, integer, primaryKey, sqliteTable, text, uniqueIndex } from "drizzle-orm/sqlite-core";

/** Independent of transcript saves: design regeneration never replaces discussion. */
export const wireframeDiscussions = sqliteTable("wireframe_discussions", {
  /** Task UUID and validated document ID, joined with a colon. */
  id: text("id").primaryKey(),
  taskId: text("task_id").notNull(),
  documentId: text("document_id").notNull(),
  path: text("path").notNull(),
  revision: text("revision").notNull(),
  data: text("data").notNull(),
});

export const projects = sqliteTable("projects", {
  id: text("id").primaryKey(),
  name: text("name").notNull(),
  path: text("path").notNull(),
  /** Finder-bookmark data that re-resolves the folder after a rename. */
  bookmark: blob("bookmark"),
  /** Order shown in the sidebar. */
  position: integer("position").notNull(),
  /** When the project was added, unix seconds. */
  createdAt: integer("created_at").notNull(),
  /** Picked ad hoc for a task rather than registered; swept with its last session. */
  temporary: integer("temporary", { mode: "boolean" }).notNull().default(false),
  /** User-marked priority: leads attention navigation and sidebar grouping. */
  starred: integer("starred", { mode: "boolean" }).notNull().default(false),
  /** Per-project opt-in: employee `merge submit` landings stay rejected while off. */
  submissionsEnabled: integer("submissions_enabled", { mode: "boolean" }).notNull().default(false),
  /** Per-project QA branch override; NULL inherits the daemon-global qa_branch setting. */
  qaBranch: text("qa_branch"),
  /** Legacy peer marker for pre-pooling friend projects. */
  friendPeerId: text("friend_peer_id"),
  /** A non-ordinary project role — "friends" marks the pooled friend-deliveries project. */
  kind: text("kind"),
});

export const sessions = sqliteTable(
  "sessions",
  {
    id: text("id").primaryKey(),
    projectId: text("project_id").notNull(),
    /** Explicit user title; "New task" means the automatic fallback is active. */
    title: text("title").notNull(),
    /** Provider-generated title, with the first prompt as a local fallback. */
    autoTitle: text("auto_title"),
    provider: text("provider").notNull(),
    model: text("model"),
    /** Selected effort, carried with provider/model through catalog refreshes. */
    reasoningEffort: text("reasoning_effort"),
    status: text("status").notNull(),
    /** Session creation time, unix seconds. */
    createdAt: integer("created_at").notNull(),
    /** Any mutation, unix seconds — including title edits and truncation. */
    updatedAt: integer("updated_at").notNull(),
    /** Completion of the most recent assistant turn, unix seconds. */
    lastReplyAt: integer("last_reply_at"),
    /** When the session was archived, unix seconds; NULL while active. */
    archivedAt: integer("archived_at"),
    /** When the session was pinned to the sidebar top, unix seconds. */
    pinnedAt: integer("pinned_at"),
    /** When the session was swept into the Dormant group, unix seconds. */
    dormantAt: integer("dormant_at"),
    /** Auto-dormancy is suppressed until this time, unix seconds. */
    dormantExemptUntil: integer("dormant_exempt_until"),
    /** When the session's workspace landed on its base, unix seconds. */
    landedAt: integer("landed_at"),
    workActivity: text("work_activity"),
    taskCompletion: text("task_completion"),
    seenTaskCompletion: text("seen_task_completion"),
    /**
     * JSON-serialized SessionWorkspace, duplicated from `session_details.data`
     * so list rows can show worktree state without hydrating the session.
     * NULL while the session works in the project's ordinary checkout.
     */
    workspace: text("workspace"),
    /**
     * The parent task this session is a side chat of; NULL for ordinary
     * tasks. Side chats stay out of task lists and die with their parent.
     */
    sideChatOf: text("side_chat_of"),
    spawnGroupRoot: text("spawn_group_root"),
    agentCreated: integer("agent_created", { mode: "boolean" }).notNull().default(false),
    /**
     * The friend whose chat or transfer created this session — endpoint id
     * and display name, duplicated from `session_details.data` so sidebar
     * rows label the sender without hydrating. NULL for ordinary tasks.
     */
    friendPeerId: text("friend_peer_id"),
    friendPeerName: text("friend_peer_name"),
    /** Per-task grant for the owning agent to change this task's title. */
    agentRenameAllowed: integer("agent_rename_allowed", { mode: "boolean" }).notNull().default(false),
    /**
     * A boss chat or summoned employee task, duplicated from
     * `session_details.data` so list filtering can hide it without
     * hydrating. Unlike roster membership it survives employee retirement.
     */
    bossManaged: integer("boss_managed", { mode: "boolean" }).notNull().default(false),
    /**
     * JSON-serialized SessionPlanning, duplicated from `session_details.data`
     * so sidebar rows can badge and order planning sessions — idea, plan
     * file, freeze state — without hydrating. NULL for ordinary tasks.
     */
    planning: text("planning"),
    /**
     * JSON-serialized RuntimeEventCursor, duplicated from `session_details.data`
     * so a runtime attach can resume its replay dedup without hydrating the
     * session. NULL before the session first streams events.
     */
    runtimeEventCursor: text("runtime_event_cursor"),
    /**
     * JSON-serialized ConfigActivation, duplicated from `session_details.data`
     * so catalog projections and merges carry the confirmed activation mark
     * without hydrating the session. NULL for sessions no runtime has
     * confirmed.
     */
    configActivation: text("config_activation"),
    taskConfiguration: text("task_configuration"),
    metadataRevision: integer("metadata_revision").notNull().default(0),
    historyGeneration: integer("history_generation").notNull().default(0),
  },
  (table) => [
    index("sessions_by_project").on(table.projectId, table.updatedAt),
    index("sessions_by_updated_at").on(table.updatedAt),
    index("sessions_by_last_reply_at").on(table.lastReplyAt),
  ],
);

/**
 * Conversation messages, one row each.
 *
 * Split out of `sessions.data` so appending to a long conversation writes one
 * small row instead of rewriting the whole history, and so a message can be
 * read or counted without deserializing a transcript.
 */
export const messages = sqliteTable(
  "messages",
  {
    id: text("id").notNull(),
    sessionId: text("session_id").notNull(),
    turnId: text("turn_id"),
    /** Ordinal within the session; conversation order, not wall-clock. */
    position: integer("position").notNull(),
    role: text("role").notNull(),
    content: text("content").notNull(),
    /** User-visible text before provider-facing attachment mentions. */
    displayContent: text("display_content"),
    /** JSON-serialized TranscriptNotice — a structured system row's payload. */
    notice: text("notice"),
    /** JSON-serialized MessageAttachment array. */
    attachments: text("attachments").notNull().default("[]"),
    /** JSON-serialized MessageAtom array — inline atom presentation parallel
     *  to display_content's atom spans. */
    atoms: text("atoms").notNull().default("[]"),
    createdAt: integer("created_at").notNull(),
    streaming: integer("streaming", { mode: "boolean" }).notNull(),
    /** Goddard task that submitted the message through an agent credential. */
    sentByTask: text("sent_by_task"),
    /** Retired context marker column; retained for existing databases. */
    contextMark: text("context_mark"),
    /** JSON-serialized ReportTrigger — the employee report this hidden prompt
     *  delivered, so the transcript can mark which report woke the turn. */
    reportTrigger: text("report_trigger"),
    referenceContext: text("reference_context"),
    providerItemId: text("provider_item_id"),
    /** Provider-facing text no client renders — the internal "continue" nudge. */
    hidden: integer("hidden", { mode: "boolean" }).notNull().default(false),
  },
  (table) => [
    // A Boss prompt and its forwarded copy share an ID across sessions.
    primaryKey({ columns: [table.sessionId, table.id] }),
    index("messages_by_session").on(table.sessionId, table.position),
    index("messages_by_visible_prompt")
      .on(table.sessionId, table.position)
      .where(sql`role = 'user' AND hidden = 0`),
  ],
);

/**
 * The rest of `AgentSession` as JSON, including transcript structure, turns
 * and provider cursor. Large tool text can live in transcript_payloads.
 *
 * Split from `sessions` because it is large and rarely read: keeping it in the
 * row would mean listing sessions pages through every transcript, and every
 * title edit rewrites a transcript-sized row.
 */
export const sessionDetails = sqliteTable("session_details", {
  sessionId: text("session_id").primaryKey(),
  data: text("data").notNull(),
  /** Count of tool text fields in transcript_payloads instead of data. */
  toolTextFields: integer("tool_text_fields").notNull().default(0),
  /** Zero means the array is inline in data, including legacy records. */
  blockBytes: integer("block_bytes").notNull().default(0),
  turnBytes: integer("turn_bytes").notNull().default(0),
});

/** Large JSON arrays split at UTF-8 boundaries, ordered independently per field. */
export const sessionDetailChunks = sqliteTable("session_detail_chunks", {
  sessionId: text("session_id").notNull(),
  field: text("field").notNull(),
  position: integer("position").notNull(),
  data: text("data").notNull(),
}, (table) => [primaryKey({ columns: [table.sessionId, table.field, table.position] })]);

/**
 * Flattened transcript index: one row per message or activity in reading
 * order. `seq` is the absolute flattened position — blocks anchored
 * `afterMessage` messages render before the message at that index, so a
 * window read never needs to merge two tables itself.
 *
 * `compact` holds the wire row with bulk fields removed (a stripped
 * `ActivityItem`); message rows carry NULL and join `messages` for their
 * fields. Written inside the same transaction as `session_details`, so the
 * index cannot disagree with the authoritative record.
 */
export const transcriptEntries = sqliteTable(
  "transcript_entries",
  {
    sessionId: text("session_id").notNull(),
    /** Absolute flattened position; append-only for ordinary growth. */
    seq: integer("seq").notNull(),
    /** Message id or activity id — cursor validation's identity half. */
    entryId: text("entry_id").notNull(),
    /** 'message' | 'activity'. */
    kind: text("kind").notNull(),
    turnId: text("turn_id"),
    /**
     * Absolute message anchor — for a message its position, for an activity
     * its owning block's `after_message`. Never window-local.
     */
    afterMessage: integer("after_message").notNull(),
    blockIndex: integer("block_index"),
    activityIndex: integer("activity_index"),
    /** Head revision of the write that last changed this row. */
    revision: integer("revision").notNull(),
    /** Write-skip fingerprint over the row's stored content. */
    fingerprint: integer("fingerprint").notNull(),
    /** Stripped ActivityItem JSON; NULL for messages (joined on demand). */
    compact: text("compact"),
    compactBytes: integer("compact_bytes").notNull().default(0),
  },
  (table) => [
    primaryKey({ columns: [table.sessionId, table.seq] }),
    index("transcript_entries_by_id").on(table.sessionId, table.entryId),
    index("transcript_entries_by_turn").on(table.sessionId, table.turnId, table.seq),
  ],
);

/**
 * Bulk transcript text kept out of `compact`: activity output, arguments,
 * detail, reasoning, file changes, and image URLs. Range reads slice with
 * `substr(content, …)`; find scans search these rows plus `messages`.
 * A pruned payload has no row — its descriptor then reports unavailable.
 */
export const transcriptPayloads = sqliteTable(
  "transcript_payloads",
  {
    sessionId: text("session_id").notNull(),
    entryId: text("entry_id").notNull(),
    /** 'output' | 'arguments' | 'detail' | 'reasoning' | 'file_changes' | 'image_urls'. */
    field: text("field").notNull(),
    /** Head revision of the write that last changed this field. */
    revision: integer("revision").notNull(),
    fingerprint: integer("fingerprint").notNull(),
    bytes: integer("bytes").notNull(),
    /** The stored value was already clipped at a source-side cap. */
    truncated: integer("truncated", { mode: "boolean" }).notNull().default(false),
    content: blob("content").notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.sessionId, table.entryId, table.field] }),
    index("transcript_payloads_by_session").on(table.sessionId),
  ],
);

/** `AgentTurn` rows, addressed for window turn metadata and turn-scoped paging. */
export const transcriptTurns = sqliteTable(
  "transcript_turns",
  {
    sessionId: text("session_id").notNull(),
    turnId: text("turn_id").notNull(),
    turnCount: integer("turn_count").notNull(),
    /** Ordinal inside `session.turns` — latest turn is the max position. */
    position: integer("position").notNull(),
    data: text("data").notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.sessionId, table.turnId] }),
    index("transcript_turns_by_count").on(table.sessionId, table.turnCount),
    index("transcript_turns_by_position").on(table.sessionId, table.position, table.turnId),
  ],
);

/**
 * Per-session transcript head: presence means the normalized index covers
 * this session (absence queues it for conversion), plus the small control
 * state a window needs without parsing `session_details.data`.
 */
export const transcriptHeads = sqliteTable("transcript_heads", {
  sessionId: text("session_id").primaryKey(),
  /** Monotonic per session; bumped whenever any index row changes. */
  revision: integer("revision").notNull(),
  entryCount: integer("entry_count").notNull(),
  messageCount: integer("message_count").notNull(),
  /** JSON-serialized QueuedMessage array. */
  queuedMessages: text("queued_messages").notNull().default("[]"),
  /** Saved session detail without transcript rows or queued messages. */
  sessionHeader: text("session_header"),
  detailsPruned: integer("details_pruned", { mode: "boolean" }).notNull().default(false),
});

/**
 * The daemon's durable attachment to a stable-runtime host session. One row
 * per task that ever ran through the surviving provider host: it records the
 * runtime session/generation the task is attached to and the host sequence
 * the daemon has durably applied — the cursor the runtime must never see
 * replayed or lost.
 */
export const stableRuntimeLinks = sqliteTable("stable_runtime_links", {
  /** The daemon task id this link belongs to. */
  sessionId: text("session_id").primaryKey(),
  /** The runtime namespace the owning host serves. */
  namespace: text("namespace").notNull(),
  /** The host-side provider session id (the daemon's runtime attempt id). */
  runtimeSessionId: text("runtime_session_id").notNull(),
  /** The host instance that admitted the session — a replacement is a new instance. */
  runtimeInstance: text("runtime_instance").notNull(),
  /** The host generation inside that session. */
  generation: integer("generation").notNull(),
  /** Last host event sequence durably applied to daemon state. */
  appliedSeq: integer("applied_seq").notNull().default(0),
  /** admitting | live | interrupted | ended, or applying while a daemon replay checkpoint is pending. */
  status: text("status").notNull(),
  updatedAt: integer("updated_at").notNull(),
});

/**
 * Effect receipts for stable-runtime agent ingress. The request identity is
 * the durable key: a forwarded request whose answer the daemon already
 * recorded is answered from the receipt, never executed twice — and an
 * outcome that could not be confirmed stays `uncertain`, never resent.
 */
export const stableRuntimeReceipts = sqliteTable("stable_runtime_receipts", {
  /** The runtime's request identity — also the dedup key for effects. */
  requestId: text("request_id").primaryKey(),
  /** The daemon task the request's grant was scoped to. */
  sessionId: text("session_id").notNull(),
  generation: integer("generation").notNull(),
  /** cli | mcp | callback — which agent surface forwarded it. */
  class: text("class").notNull(),
  /** JSON outcome recorded for the request before delivery was confirmed. */
  outcome: text("outcome").notNull(),
  recordedAt: integer("recorded_at").notNull(),
});

/** One committed Boss coordinator projection; collection members live in boss_records. */
export const bossCoordinator = sqliteTable("boss_coordinator", {
  id: integer("id").primaryKey(),
  schemaVersion: integer("schema_version").notNull(),
  revision: integer("revision").notNull(),
  data: text("data").notNull(),
});

/** One Boss entity or history entry. Parent identities survive removal of session history. */
export const bossRecords = sqliteTable("boss_records", {
  collection: text("collection").notNull(),
  parentId: text("parent_id").notNull(),
  id: text("id").notNull(),
  position: integer("position").notNull(),
  lifecycle: text("lifecycle"),
  data: text("data").notNull(),
}, (table) => [
  primaryKey({ columns: [table.collection, table.parentId, table.id] }),
  index("boss_records_lifecycle").on(table.collection, table.lifecycle),
]);

/** Immutable content addressed request, definition and approval payloads. */
export const bossPayloads = sqliteTable("boss_payloads", {
  digest: text("digest").primaryKey(),
  data: text("data").notNull(),
});

/** Landed employee submissions survive task removal and daemon restarts. */
export const submittedCommits = sqliteTable("submitted_commits", {
  projectId: text("project_id").notNull(),
  sha: text("sha").notNull(),
  submittedAt: integer("submitted_at").notNull(),
  data: text("data").notNull(),
}, (table) => [
  primaryKey({ columns: [table.projectId, table.sha] }),
  index("submitted_commits_by_time").on(table.submittedAt),
]);

/** Ordered Boss Chat facts. A Clear starts a new generation within the same Boss. */
export const bossChatEvents = sqliteTable("boss_chat_events", {
  seq: integer("seq").primaryKey({ autoIncrement: true }),
  bossId: text("boss_id").notNull(),
  generation: integer("generation").notNull(),
  kind: text("kind").notNull(),
  subjectId: text("subject_id").notNull(),
  data: text("data").notNull(),
}, (table) => [
  uniqueIndex("boss_chat_producer").on(table.bossId, table.kind, table.subjectId),
  index("boss_chat_stream").on(table.bossId, table.generation, table.seq),
]);

/** Current reading order, including repeated context. Rebuilt from placement facts. */
export const bossChatAppearances = sqliteTable("boss_chat_appearances", {
  bossId: text("boss_id").notNull(),
  id: text("id").notNull(),
  position: integer("position").notNull(),
  data: text("data").notNull(),
}, (table) => [
  primaryKey({ columns: [table.bossId, table.id] }),
  index("boss_chat_order").on(table.bossId, table.position),
]);

export const submissionReceipts = sqliteTable("submission_receipts", {
  sessionId: text("session_id").notNull().references(() => sessions.id, { onDelete: "cascade" }),
  submissionId: text("submission_id").notNull(),
}, (table) => [primaryKey({ columns: [table.sessionId, table.submissionId] })]);

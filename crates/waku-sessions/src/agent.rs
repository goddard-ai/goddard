//! Scoped agent credentials and the daemon-side prompt queue behind them.
//!
//! When `agent_tools_enabled` is on, the daemon mints one bearer token per
//! provider runtime and hands it to the session's harness through the launch
//! environment (`GODDARD_AGENT_TOKEN`). The token never
//! leaves daemon memory: it authenticates a WebSocket client exactly like the
//! master token but authorizes only `agentCreateSession` and `agentPrompt`,
//! and it dies with the runtime that carried it.
//!
//! Queue-mode prompts wait here rather than in the session's client-side
//! follow-up queue: delivery order is decided by the daemon, and the daemon
//! is also what marks each accepted prompt with the sending task's id so
//! agent-originated turns stay attributable in the transcript.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use crossbeam_channel::Sender;
use parking_lot::Mutex;
use subtle::ConstantTimeEq as _;
use uuid::Uuid;

use waku_protocol::Command;

use crate::model::{AgentAskOutcome, DriverEvent};

/// A prompt an agent submitted, with the sending task it must be attributed
/// to. The same record tracks steer injections awaiting the provider's
/// `steerAccepted` echo so the mirrored message keeps its provenance.
#[derive(Clone)]
pub struct AgentPrompt {
    /// The sender's own words — what the transcript and the mirrored queued
    /// chip show.
    pub prompt: String,
    /// The provider-facing text when a wrapper — the sender provenance
    /// envelope on a task-to-task message — replaced `prompt` on the wire.
    /// The provider's echo resolves the pending steer against this; `None`
    /// means `prompt` went out verbatim.
    pub transport: Option<String>,
    /// The task whose agent sent it. `None` is possible only for requests
    /// made with the master token, which carries no session scope.
    pub sender: Option<Uuid>,
    /// The [`crate::model::QueuedMessage`] mirroring this prompt in the
    /// session document, when one was written. The daemon owns that entry:
    /// it appears as a queued chip while parked and is removed when the
    /// prompt is confirmed delivered. `None` for prompts that never parked —
    /// steer-mode requests and queue prompts delivered immediately.
    pub queued_id: Option<Uuid>,
    /// Stable id for a user steer. An acknowledgment settles the matching
    /// transcript preview and consumes any durable queue entry with that id.
    pub submission_id: Option<Uuid>,
    /// Set when the steer is a daemon-injected context block rather than
    /// user or agent text: its `steerAccepted` echo stays out of the
    /// transcript and, for [`ContextSteer::Memory`], marks the session's
    /// memory injection delivered. A rejection leaves the session eligible
    /// so the next prompt retries.
    pub context: Option<ContextSteer>,
    /// A client asked for a hidden steer — its accepted or rejected echo is
    /// republished with `hidden: true` so attached clients keep it out of
    /// the transcript, but it settles nothing on the daemon side beyond the
    /// echo itself.
    pub hidden: bool,
    /// The employee report this prompt carries — the supervisor's
    /// turn-trigger record. It rides the queue mirror and the pending-steer
    /// record so the marker survives parking and delivery retries.
    pub report_trigger: Option<crate::model::ReportTrigger>,
}

impl AgentPrompt {
    /// Human plan approval takes precedence over ordinary queued work.
    pub fn is_plan_finalization(&self) -> bool {
        self.report_trigger
            .as_ref()
            .is_some_and(|trigger| trigger.kind == crate::model::ReportTriggerKind::PlanFinalized)
    }
}

/// What accepting a hidden context steer settles for the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextSteer {
    /// Context blocks only — the echo confirms delivery.
    Blocks,
    /// The steer carried the project-memory block — accepting it marks the
    /// session's memory injection delivered.
    Memory,
}

/// Live turn bookkeeping the runtime event forwarder maintains per session.
#[derive(Clone, Copy, Default)]
struct AgentTurn {
    /// The provider reported `turnStarted` without a later `turnFinished`.
    open: bool,
    /// The provider is actively working inside the open turn. A parked turn
    /// stays open but idle: it accepts a message immediately.
    working: bool,
    resource_scope: Option<Uuid>,
}

/// One runtime's agent-surface announcement: the scopes its launch env
/// granted and whether the session has already been told about them.
struct AgentSurface {
    scope: AgentSurfaceScope,
    announced: bool,
}

/// A parked `agentAsk` — the question text is kept so an expiry can
/// report what went unanswered after session teardown drains the waiter
/// as cancelled.
struct ParkedAsk {
    question: String,
    chat_blocker: Option<Uuid>,
    settled: Sender<AgentAskOutcome>,
}

/// Shared agent surface state. One instance lives on the backend; the runtime
/// event forwarder holds a second reference so it can track turns, drain
/// queues, and attach provenance to echoed steers without round-tripping
/// through the request path.
#[derive(Default)]
pub struct AgentState {
    /// Scoped bearer token → the session owning the runtime it was minted
    /// for. Several tokens can name the same session when a task restarts.
    tokens: Mutex<HashMap<String, Uuid>>,
    resource_ids: Mutex<HashMap<Uuid, (crate::resource_broker::Broker, Vec<Uuid>)>>,
    /// The `goddard-agent` scopes each live runtime launched with, for
    /// sessions the provider did not tell about the CLI itself.
    surfaces: Mutex<HashMap<Uuid, AgentSurface>>,
    /// Queue-mode prompts waiting for the target session to become idle.
    queues: Mutex<HashMap<Uuid, VecDeque<AgentPrompt>>>,
    /// Steer injections in flight, oldest first.
    pending_steers: Mutex<HashMap<Uuid, VecDeque<AgentPrompt>>>,
    /// Sessions whose in-flight context steer carries the side-chat parent
    /// index — an accept marks it delivered, a rejection clears the flag so
    /// the next prompt retries.
    index_steers: Mutex<HashSet<Uuid>>,
    /// Sessions whose parent index a delivered steer or prepend already
    /// shipped — the index is a once-per-runtime snapshot, cleared when the
    /// runtime's credentials are revoked.
    parent_indexes: Mutex<HashSet<Uuid>>,
    /// Sessions whose in-flight context steer carries the project-memory
    /// block — an accept marks it delivered, a rejection retries.
    memory_steers: Mutex<HashSet<Uuid>>,
    /// Sessions whose project-memory block already shipped — once per
    /// runtime, cleared when its credentials are revoked.
    memory_delivered: Mutex<HashSet<Uuid>>,
    turns: Mutex<HashMap<Uuid, AgentTurn>>,
    /// Sessions whose in-flight turn the daemon is ending on purpose — a
    /// supervisor stop or a mid-flight reconfigure — so the settle that
    /// reports it records an intentional interruption rather than a
    /// failure, and never settles the employee's admission on it. The
    /// flag is consumed by the next settle event; it never survives the
    /// turn it armed.
    daemon_interrupts: Mutex<HashSet<Uuid>>,
    /// Sessions the user stopped — the Boss chat or one of its planning
    /// sessions — whose parked agent deliveries must not drain into an
    /// immediate resume. Unlike `daemon_interrupts` this hold persists:
    /// entries stay queued (and keep their mirrored chips) until the
    /// user's next prompt or steer releases it, so neither the stop's
    /// settle nor the reconcile pass can reactivate a session the user
    /// chose to halt.
    user_stops: Mutex<HashSet<Uuid>>,
    /// Daemon-owned `agentAsk` requests parked on a session, by request id.
    /// The provider never sees these — the response commands the client
    /// sends resolve here instead of reaching the driver.
    pending_asks: Mutex<HashMap<Uuid, HashMap<String, ParkedAsk>>>,
    /// Daemon-owned permission requests (`agentRenameSelf`,
    /// `agentProposeArchive`) parked on a session, by request id. The parked
    /// sender takes the chosen permission option id — or `None` when the
    /// request died unanswered. Unlike asks these are NOT resolved by a
    /// finished turn: the request card must stay answerable after the turn
    /// that raised it folds.
    pending_permissions: Mutex<HashMap<Uuid, HashMap<String, Sender<Option<String>>>>>,
}

impl AgentState {
    /// Mint a credential scoped to one provider session. The value is two
    /// UUIDs of entropy; it is stored, never derived, and never written down.
    pub fn mint(&self, session_id: Uuid) -> String {
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        self.tokens.lock().insert(token.clone(), session_id);
        token
    }

    /// Resolve a presented credential to its owning session. The comparison
    /// is constant-time over every minted token so probes cannot narrow the
    /// space by timing.
    pub fn resolve(&self, token: &str) -> Option<Uuid> {
        let candidate = token.as_bytes();
        self.tokens.lock().iter().find_map(|(known, session)| {
            bool::from(known.as_bytes().ct_eq(candidate)).then_some(*session)
        })
    }

    pub fn resource_turn(&self, session_id: Uuid) -> anyhow::Result<Option<Uuid>> {
        let turn = self.turns.lock().get(&session_id).copied();
        if turn.is_some_and(|turn| turn.open && turn.resource_scope.is_none()) {
            anyhow::bail!("the agent turn is stopping");
        }
        Ok(turn.and_then(|turn| turn.resource_scope))
    }

    pub fn note_resource(
        &self,
        session_id: Uuid,
        turn: Option<Uuid>,
        id: Uuid,
        broker: crate::resource_broker::Broker,
    ) -> bool {
        let tokens = self.tokens.lock();
        let turns = self.turns.lock();
        if !tokens.values().any(|owner| *owner == session_id)
            || turns.get(&session_id).and_then(|turn| turn.resource_scope) != turn
        {
            broker.cancel_owned_async(session_id, vec![id]);
            return false;
        }
        let mut resources = self.resource_ids.lock();
        let (_, ids) = resources
            .entry(session_id)
            .or_insert_with(|| (broker, Vec::new()));
        if !ids.contains(&id) {
            ids.push(id);
        }
        true
    }

    fn cancel_resources(&self, session_id: Uuid, close_turn: bool) {
        // Pair draining the IDs with retiring their scope. An acquire that
        // finishes its broker transaction later must cancel its own ID.
        let mut turns = self.turns.lock();
        if close_turn {
            turns.remove(&session_id);
        } else if let Some(turn) = turns.get_mut(&session_id) {
            turn.resource_scope = None;
        }
        if let Some((broker, ids)) = self.resource_ids.lock().remove(&session_id) {
            broker.cancel_owned_async(session_id, ids);
        }
    }

    /// Drop every credential minted for the session's runtimes. Called when a
    /// runtime is closed, replaced, or reported exited — the token is valid
    /// only while the provider process that carries it lives. The surface
    /// announcement goes with it: a restarted runtime announces again to its
    /// fresh provider process.
    pub fn revoke_session(&self, session_id: Uuid) {
        self.tokens.lock().retain(|_, owner| *owner != session_id);
        self.cancel_resources(session_id, false);
        self.surfaces.lock().remove(&session_id);
        // A revoked runtime loses everything its steers carried — the
        // restarted process gets the parent index again.
        self.index_steers.lock().remove(&session_id);
        self.parent_indexes.lock().remove(&session_id);
        self.memory_steers.lock().remove(&session_id);
        self.memory_delivered.lock().remove(&session_id);
        self.drain_asks(session_id);
        self.drain_permissions(session_id);
    }

    /// Whether the session's side-chat parent index is still undelivered.
    pub fn parent_index_owed(&self, session_id: Uuid) -> bool {
        !self.parent_indexes.lock().contains(&session_id)
    }

    /// The composed context steer carries the session's parent index — an
    /// accept settles it through [`Self::mark_parent_index_delivered`].
    pub fn note_index_steer(&self, session_id: Uuid) {
        self.index_steers.lock().insert(session_id);
    }

    /// An accepted context steer settles a pending index carry; a prepend
    /// path marks delivery directly since its prompt already shipped.
    pub fn mark_parent_index_delivered(&self, session_id: Uuid) {
        if self.index_steers.lock().remove(&session_id) {
            self.parent_indexes.lock().insert(session_id);
        }
    }

    /// The non-steer path's mark — the index rode the prompt itself.
    pub fn mark_parent_index_prepended(&self, session_id: Uuid) {
        self.parent_indexes.lock().insert(session_id);
    }

    /// Whether the session's project-memory block is still undelivered.
    pub fn memory_owed(&self, session_id: Uuid) -> bool {
        !self.memory_delivered.lock().contains(&session_id)
    }

    /// The composed context steer carries the session's memory block — an
    /// accept settles it through [`Self::mark_memory_delivered`].
    pub fn note_memory_steer(&self, session_id: Uuid) {
        self.memory_steers.lock().insert(session_id);
    }

    /// An accepted context steer settles a pending memory carry; a prepend
    /// path marks delivery directly since its prompt already shipped.
    pub fn mark_memory_delivered(&self, session_id: Uuid) {
        if self.memory_steers.lock().remove(&session_id) {
            self.memory_delivered.lock().insert(session_id);
        }
    }

    /// The non-steer path's mark — the memory block rode the prompt itself.
    pub fn mark_memory_prepended(&self, session_id: Uuid) {
        self.memory_delivered.lock().insert(session_id);
    }

    /// Re-owe the memory block — a grant change makes the delivered copy's
    /// access line stale, so the next prompt carries the revision.
    pub fn mark_memory_undelivered(&self, session_id: Uuid) {
        self.memory_delivered.lock().remove(&session_id);
    }

    /// Whether this session's launch carried the project-memory surface —
    /// its credential answers `memory` operations, so its first-prompt
    /// context is owed the block.
    pub fn memory_surface(&self, session_id: Uuid) -> bool {
        self.surfaces
            .lock()
            .get(&session_id)
            .is_some_and(|surface| surface.scope.memory)
    }

    /// Record the scopes a launch carried so first-prompt context can
    /// describe the tools the session actually has, for providers without a
    /// native announcement channel.
    pub fn note_surface(&self, session_id: Uuid, scope: AgentSurfaceScope) {
        self.surfaces.lock().insert(
            session_id,
            AgentSurface {
                scope,
                announced: false,
            },
        );
    }

    /// Whether this session's launch carried the `goddard-agent` env —
    /// pointer-style context only names the read surface when it exists.
    pub fn has_surface(&self, session_id: Uuid) -> bool {
        self.surfaces.lock().contains_key(&session_id)
    }

    /// The `goddard-agent` instruction a session is still owed — `None` when
    /// its runtime carries no surface or already heard about it. The steer
    /// path marks delivery on the provider's accept echo; a prompt-prepend
    /// caller marks it on send (`mark_surface_announced`).
    pub fn surface_block(&self, session_id: Uuid) -> Option<String> {
        let surfaces = self.surfaces.lock();
        let surface = surfaces.get(&session_id)?;
        if surface.announced {
            return None;
        }
        Some(surface_instruction("goddard-agent", &surface.scope))
    }

    /// The session was told about its agent surface — an injected context
    /// steer was accepted, or a prepended prompt shipped.
    pub fn mark_surface_announced(&self, session_id: Uuid) {
        if let Some(surface) = self.surfaces.lock().get_mut(&session_id) {
            surface.announced = true;
        }
    }

    /// Forget everything about a session that is gone for good.
    pub fn clear_session(&self, session_id: Uuid) {
        self.revoke_session(session_id);
        self.queues.lock().remove(&session_id);
        self.pending_steers.lock().remove(&session_id);
        self.turns.lock().remove(&session_id);
        self.daemon_interrupts.lock().remove(&session_id);
        self.user_stops.lock().remove(&session_id);
    }

    /// Forget every credential and queue. Called on daemon shutdown.
    pub fn clear(&self) {
        self.tokens.lock().clear();
        for (task, (broker, ids)) in std::mem::take(&mut *self.resource_ids.lock()) {
            broker.cancel_owned_async(task, ids);
        }
        self.surfaces.lock().clear();
        self.queues.lock().clear();
        self.pending_steers.lock().clear();
        self.index_steers.lock().clear();
        self.parent_indexes.lock().clear();
        self.memory_steers.lock().clear();
        self.memory_delivered.lock().clear();
        self.turns.lock().clear();
        self.daemon_interrupts.lock().clear();
        self.user_stops.lock().clear();
        for (_, asks) in std::mem::take(&mut *self.pending_asks.lock()) {
            for (_, ask) in asks {
                let _ = ask.settled.send(AgentAskOutcome::Cancelled);
            }
        }
        for (_, permissions) in std::mem::take(&mut *self.pending_permissions.lock()) {
            for (_, sender) in permissions {
                let _ = sender.send(None);
            }
        }
    }

    /// Update the session's turn bookkeeping from a runtime event. Returns
    /// the pending steer a rejection resolved, so the caller can tell a
    /// dropped context injection apart from a refused agent message.
    pub fn note_driver_event(&self, session_id: Uuid, event: &DriverEvent) -> Option<AgentPrompt> {
        match event {
            DriverEvent::TurnStarted => {
                let mut turns = self.turns.lock();
                let turn = turns.entry(session_id).or_default();
                if !turn.open {
                    turn.resource_scope = Some(Uuid::new_v4());
                }
                turn.open = true;
                turn.working = true;
            }
            DriverEvent::TurnParked => {
                if let Some(turn) = self.turns.lock().get_mut(&session_id) {
                    turn.working = false;
                }
            }
            DriverEvent::TurnFinished { .. } => {
                self.cancel_resources(session_id, true);
                // A finished turn leaves any parked ask unanswerable — the
                // client has already dropped the card and the tool call that
                // was waiting on it is gone too.
                self.drain_asks(session_id);
            }
            DriverEvent::TurnCancelled => {
                self.cancel_resources(session_id, false);
            }
            DriverEvent::ProcessExited => {
                self.cancel_resources(session_id, true);
                // Steers can no longer be acknowledged; drop them so a
                // restarted runtime does not attribute an unrelated echo.
                self.pending_steers.lock().remove(&session_id);
                self.index_steers.lock().remove(&session_id);
                self.memory_steers.lock().remove(&session_id);
                self.drain_asks(session_id);
                // The CLI call waiting on a permission answer died with the
                // process — the card is gone with it.
                self.drain_permissions(session_id);
            }
            DriverEvent::SteerRejected { message, .. } => {
                // A refused steer settles without delivering: the parent
                // index and memory flags drop so the next prompt retries
                // the carry.
                self.index_steers.lock().remove(&session_id);
                self.memory_steers.lock().remove(&session_id);
                // A queue-drained prompt whose steer was refused goes back to
                // the head of the queue — its mirrored chip never left the
                // session, so the wait stays visible and ordered. A direct
                // steer-mode request has no queue entry and stays dropped.
                return match self.take_pending_steer(session_id, message) {
                    Some(entry) if entry.context.is_none() && entry.queued_id.is_some() => {
                        self.requeue_front(session_id, entry.clone());
                        Some(entry)
                    }
                    entry => entry,
                };
            }
            _ => {}
        }
        None
    }

    /// Whether the session has an open turn — running or parked. Steer-mode
    /// prompts require this.
    pub fn has_open_turn(&self, session_id: Uuid) -> bool {
        self.turns
            .lock()
            .get(&session_id)
            .is_some_and(|turn| turn.open)
    }

    /// Mark the session's in-flight turn as one the daemon is ending on
    /// purpose — call before `driver.cancel()` or runtime teardown. The
    /// forwarder consumes the flag on the next settle event so the turn
    /// records an intentional interruption instead of a failure and the
    /// employee's admission does not settle on its own stop.
    pub fn expect_daemon_interrupt(&self, session_id: Uuid) {
        self.daemon_interrupts.lock().insert(session_id);
    }

    /// Consume a pending intentional-interrupt mark — true when the settle
    /// being processed was ordered by the daemon itself.
    pub fn take_daemon_interrupt(&self, session_id: Uuid) -> bool {
        self.daemon_interrupts.lock().remove(&session_id)
    }

    /// Mark the session's turn as stopped by the user — call before
    /// `driver.cancel()`. The hold keeps queued
    /// agent deliveries parked until [`Self::clear_user_stop`], so the
    /// stop's settle cannot drain them into an immediate resume.
    pub fn note_user_stop(&self, session_id: Uuid) {
        self.user_stops.lock().insert(session_id);
        self.cancel_resources(session_id, false);
    }

    /// Release the user-stop hold — a user prompt or steer is the
    /// resume the queued deliveries were waiting for.
    pub fn clear_user_stop(&self, session_id: Uuid) {
        self.user_stops.lock().remove(&session_id);
    }

    /// Whether agent deliveries to this session are held behind a user
    /// stop. Held entries behave like any other wait: they park, keep
    /// their mirrored chips, and deliver once the hold releases.
    pub fn user_stopped(&self, session_id: Uuid) -> bool {
        self.user_stops.lock().contains(&session_id)
    }

    /// Whether the provider is actively working a turn. Queue-mode prompts
    /// wait while this is true; a parked session (open but not working)
    /// accepts the next message right away.
    pub fn is_working(&self, session_id: Uuid) -> bool {
        self.turns
            .lock()
            .get(&session_id)
            .is_some_and(|turn| turn.open && turn.working)
    }

    /// Whether the session has an open turn that is not working — the state
    /// a queue-mode prompt may steer into without cutting a running turn
    /// short.
    pub fn has_parked_turn(&self, session_id: Uuid) -> bool {
        self.turns
            .lock()
            .get(&session_id)
            .is_some_and(|turn| turn.open && !turn.working)
    }

    /// Whether prompts are parked for this session awaiting delivery.
    pub fn has_queued(&self, session_id: Uuid) -> bool {
        self.queues
            .lock()
            .get(&session_id)
            .is_some_and(|queue| !queue.is_empty())
    }

    pub fn enqueue(&self, session_id: Uuid, prompt: AgentPrompt) {
        self.queues
            .lock()
            .entry(session_id)
            .or_default()
            .push_back(prompt);
    }

    /// Deliver finalized plans first, preserving submission order within each priority.
    pub fn pop_queued(&self, session_id: Uuid) -> Option<AgentPrompt> {
        let mut queues = self.queues.lock();
        let queue = queues.get_mut(&session_id)?;
        let priority = queue.iter().position(AgentPrompt::is_plan_finalization);
        let prompt = match priority {
            Some(index) => queue.remove(index),
            None => queue.pop_front(),
        };
        if queue.is_empty() {
            queues.remove(&session_id);
        }
        prompt
    }

    /// Put a popped prompt back at the head of the queue. A turn that
    /// started working mid-drain holds the remaining prompts until it
    /// finishes; submission order is preserved.
    pub fn requeue_front(&self, session_id: Uuid, prompt: AgentPrompt) {
        self.queues
            .lock()
            .entry(session_id)
            .or_default()
            .push_front(prompt);
    }

    /// Drop the queued prompt mirrored as `queued_id`, if it is still
    /// parked. Returns whether anything was removed — a `false` means the
    /// prompt already delivered (or this daemon restart lost the in-memory
    /// queue and only the session document's mirror remains).
    pub fn remove_queued(&self, session_id: Uuid, queued_id: Uuid) -> bool {
        let mut queues = self.queues.lock();
        let Some(queue) = queues.get_mut(&session_id) else {
            return false;
        };
        let before = queue.len();
        queue.retain(|prompt| prompt.queued_id != Some(queued_id));
        let removed = queue.len() != before;
        if queue.is_empty() {
            queues.remove(&session_id);
        }
        removed
    }

    /// Re-home a parked queue onto a replacement session — a Boss rotation
    /// swaps the coordinating id while the parked work still belongs to the
    /// chat the pointer names. Carried entries keep submission order ahead
    /// of anything already parked for the destination.
    pub fn migrate_queue(&self, from: Uuid, to: Uuid) {
        if from == to {
            return;
        }
        let mut queues = self.queues.lock();
        let Some(mut carried) = queues.remove(&from) else {
            return;
        };
        carried.append(queues.entry(to).or_default());
        queues.insert(to, carried);
    }

    /// Re-home a user-stop hold the same way [`Self::migrate_queue`] re-homes
    /// parked prompts — the halt the user ordered applies to the chat the
    /// pointer names, not the retiring session id. Without the carry a
    /// rotation would release the hold and drain parked deliveries into a
    /// resume the user never asked for.
    pub fn migrate_user_stop(&self, from: Uuid, to: Uuid) {
        if from == to {
            return;
        }
        let mut stops = self.user_stops.lock();
        if stops.remove(&from) {
            stops.insert(to);
        }
    }

    /// Rebuild the in-memory queue from prompts the session document still
    /// mirrors as parked — a restart dropped the memory copy but not the
    /// persisted chips. The document lists parked prompts in submission
    /// order, so mirrored entries take the document's position; entries the
    /// document does not know keep the memory copy's tail.
    pub fn seed_queue(&self, session_id: Uuid, prompts: Vec<AgentPrompt>) {
        let mut queues = self.queues.lock();
        let mut rest = std::mem::take(queues.entry(session_id).or_default());
        let mut merged = VecDeque::with_capacity(rest.len() + prompts.len());
        for prompt in prompts {
            match prompt
                .queued_id
                .and_then(|id| rest.iter().position(|queued| queued.queued_id == Some(id)))
            {
                Some(index) => merged.push_back(rest.remove(index).unwrap()),
                None => merged.push_back(prompt),
            }
        }
        merged.append(&mut rest);
        if merged.is_empty() {
            queues.remove(&session_id);
        } else {
            queues.insert(session_id, merged);
        }
    }

    /// A mirrored prompt already sent as a steer is awaiting its echo,
    /// so queue reconciliation must not send it a second time.
    pub fn queued_steer_pending(&self, session_id: Uuid, queued_id: Uuid) -> bool {
        self.pending_steers
            .lock()
            .get(&session_id)
            .is_some_and(|pending| {
                pending
                    .iter()
                    .any(|steer| steer.queued_id == Some(queued_id))
            })
    }

    /// Whether a daemon context steer is still awaiting the provider's echo
    /// for this session — a second prompt must not compose another context
    /// injection while one is in flight.
    pub fn context_steer_pending(&self, session_id: Uuid) -> bool {
        self.pending_steers
            .lock()
            .get(&session_id)
            .is_some_and(|pending| pending.iter().any(|steer| steer.context.is_some()))
    }

    /// Inspect steers awaiting acceptance without consuming their provenance.
    pub fn has_pending_steer_matching(
        &self,
        session_id: Uuid,
        matches: impl Fn(&AgentPrompt) -> bool,
    ) -> bool {
        self.pending_steers
            .lock()
            .get(&session_id)
            .is_some_and(|pending| pending.iter().any(matches))
    }

    /// Remember a steer injection so the provider's `steerAccepted` echo can
    /// be attributed to its sender. A mirrored queue entry may be in flight
    /// only once — a drain that re-seeded its parked chip folds onto the
    /// in-flight steer rather than issuing a duplicate. Returns whether the
    /// steer was recorded; `false` means an identical queue or submission id
    /// already awaits its echo, so the caller drops the extra entry instead
    /// of steering the provider twice.
    pub fn record_pending_steer(&self, session_id: Uuid, prompt: AgentPrompt) -> bool {
        let mut steers = self.pending_steers.lock();
        let pending = steers.entry(session_id).or_default();
        if let Some(submission_id) = prompt.submission_id
            && pending
                .iter()
                .any(|steer| steer.submission_id == Some(submission_id))
        {
            return false;
        }
        if let Some(queued_id) = prompt.queued_id
            && pending
                .iter()
                .any(|steer| steer.queued_id == Some(queued_id))
        {
            return false;
        }
        pending.push_back(prompt);
        true
    }

    /// Resolve the steer the provider just accepted or rejected. Providers
    /// normally echo the transport text; a normalized echo still releases
    /// the oldest pending steer, matching how clients treat it.
    pub fn take_pending_steer(&self, session_id: Uuid, message: &str) -> Option<AgentPrompt> {
        let mut steers = self.pending_steers.lock();
        let pending = steers.get_mut(&session_id)?;
        let index = pending
            .iter()
            .position(|steer| steer.transport.as_deref().unwrap_or(&steer.prompt) == message)
            .unwrap_or(0);
        let prompt = pending.remove(index);
        if pending.is_empty() {
            steers.remove(&session_id);
        }
        prompt
    }

    /// Park a daemon-owned `agentAsk` on the session. The caller blocks on
    /// the receiver until a user-input response resolves it or a drain
    /// resolves it cancelled. Returns `false` without parking when another
    /// ask is already waiting — the card renders one request at a time, so
    /// a second would swallow the first.
    pub fn try_park_ask(
        &self,
        session_id: Uuid,
        request_id: String,
        question: String,
        chat_blocker: Option<Uuid>,
        settled: Sender<AgentAskOutcome>,
    ) -> bool {
        let mut asks = self.pending_asks.lock();
        let pending = asks.entry(session_id).or_default();
        if !pending.is_empty() {
            return false;
        }
        pending.insert(request_id, ParkedAsk { question, chat_blocker, settled });
        true
    }

    /// A reply to an explicitly linked blocker can answer its parked ask
    /// without becoming a second provider turn. Commit the reply receipt
    /// while the ask is still reserved so a card answer cannot race it.
    pub fn resolve_chat_blocker_ask(
        &self,
        session_id: Uuid,
        event_id: Uuid,
        content: &str,
        commit: impl FnOnce() -> anyhow::Result<bool>,
    ) -> anyhow::Result<Option<String>> {
        let mut asks = self.pending_asks.lock();
        let Some(pending) = asks.get_mut(&session_id) else { return Ok(None); };
        let Some(request_id) = pending.iter().find_map(|(id, ask)| {
            (ask.chat_blocker == Some(event_id)).then(|| id.clone())
        }) else { return Ok(None); };
        if !commit()? {
            return Ok(None);
        }
        let ask = pending.remove(&request_id).expect("ask was reserved");
        if pending.is_empty() {
            asks.remove(&session_id);
        }
        ask.settled.try_send(AgentAskOutcome::Clarified { content: content.to_owned() })
            .map_err(|_| anyhow::anyhow!("the worker's question is no longer waiting"))?;
        Ok(Some(request_id))
    }

    /// The `agentAsk` text still unanswered for the session — captured at
    /// expiry so the settle report can name the question teardown is
    /// about to drain as cancelled.
    pub fn pending_ask_question(&self, session_id: Uuid) -> Option<String> {
        self.pending_asks
            .lock()
            .get(&session_id)
            .and_then(|asks| asks.values().next().map(|ask| ask.question.clone()))
    }

    /// Drop a parked ask without resolving it — the request that parked it
    /// is gone, so there is no one left to answer.
    pub fn remove_ask(&self, session_id: Uuid, request_id: &str) {
        let mut asks = self.pending_asks.lock();
        if let Some(pending) = asks.get_mut(&session_id) {
            pending.remove(request_id);
            if pending.is_empty() {
                asks.remove(&session_id);
            }
        }
    }

    /// Settle every parked ask on the session as cancelled — the turn or
    /// runtime underneath them went away, so no answer can still reach the
    /// callers.
    pub fn drain_asks(&self, session_id: Uuid) {
        if let Some(asks) = self.pending_asks.lock().remove(&session_id) {
            for (_, ask) in asks {
                let _ = ask.settled.send(AgentAskOutcome::Cancelled);
            }
        }
    }

    /// Resolve a parked `agentAsk` from a client user-input response
    /// command. Returns `true` when the request id names a daemon-owned ask —
    /// the command is consumed and must not reach the provider driver, which
    /// has nothing parked under that id.
    pub fn resolve_user_input(&self, session_id: Uuid, command: &Command) -> bool {
        let (request_id, outcome) = match command {
            Command::RespondUserInput {
                request_id,
                answers,
            } => (
                request_id,
                AgentAskOutcome::Answers {
                    answers: answers.clone(),
                },
            ),
            Command::ClarifyUserInput {
                request_id,
                content,
            } => (
                request_id,
                AgentAskOutcome::Clarified {
                    content: content.clone(),
                },
            ),
            Command::CancelUserInput { request_id } => (request_id, AgentAskOutcome::Cancelled),
            _ => return false,
        };
        let parked = self
            .pending_asks
            .lock()
            .get_mut(&session_id)
            .and_then(|asks| asks.remove(request_id));
        let Some(parked) = parked else {
            return false;
        };
        let _ = parked.settled.send(outcome);
        true
    }

    /// Park a daemon-owned permission request on the session. The caller
    /// blocks on the receiver until a `Respond` command resolves it or a
    /// drain resolves it `None`. Returns `false` without parking when
    /// another request is already waiting — the pinned card holds one
    /// request at a time, so a second would hide the first and park forever.
    pub fn try_park_permission(
        &self,
        session_id: Uuid,
        request_id: String,
        settled: Sender<Option<String>>,
    ) -> bool {
        let mut permissions = self.pending_permissions.lock();
        let pending = permissions.entry(session_id).or_default();
        if !pending.is_empty() {
            return false;
        }
        pending.insert(request_id, settled);
        true
    }

    /// Drop a parked permission without resolving it — the request that
    /// parked it is gone, so there is no one left to answer.
    pub fn remove_permission(&self, session_id: Uuid, request_id: &str) {
        let mut permissions = self.pending_permissions.lock();
        if let Some(pending) = permissions.get_mut(&session_id) {
            pending.remove(request_id);
            if pending.is_empty() {
                permissions.remove(&session_id);
            }
        }
    }

    /// Settle every parked permission on the session unanswered — the
    /// runtime or credential underneath them went away, so no answer can
    /// still reach the callers. A finished turn is deliberately NOT a drain
    /// point: the request card must stay answerable after the turn folds.
    pub fn drain_permissions(&self, session_id: Uuid) {
        if let Some(permissions) = self.pending_permissions.lock().remove(&session_id) {
            for (_, sender) in permissions {
                let _ = sender.send(None);
            }
        }
    }

    /// Resolve a parked permission request from a client `Respond` command.
    /// Returns the settled request id when it names a daemon-owned request —
    /// the command is consumed and must not reach the provider driver, which
    /// has nothing parked under that id.
    pub fn resolve_permission(&self, session_id: Uuid, command: &Command) -> Option<String> {
        let Command::Respond {
            request_id,
            option_id,
        } = command
        else {
            return None;
        };
        let sender = self
            .pending_permissions
            .lock()
            .get_mut(&session_id)
            .and_then(|permissions| permissions.remove(request_id));
        let Some(sender) = sender else {
            // Same duplicate-delivery contract as `resolve_user_input`: a
            // daemon-owned id that is not parked was already settled, and
            // the provider has nothing waiting under it.
            return waku_protocol::is_daemon_request(request_id).then(|| request_id.clone());
        };
        let _ = sender.send(Some(option_id.clone()));
        Some(request_id.clone())
    }

    /// Test hook: the parked permission's request id while one waits.
    #[cfg(any(test, feature = "test-support"))]
    pub fn parked_permission_request(&self, session_id: Uuid) -> Option<String> {
        self.pending_permissions
            .lock()
            .get(&session_id)?
            .keys()
            .next()
            .cloned()
    }
}

pub use waku_exec::{AgentLaunchEnv, AgentSurfaceScope};

pub use waku_exec::agent_cli_path;

/// Write the session-scoped `goddard-agent` launcher shared-service providers
/// use. The shim bakes this session's credential into itself and execs the
/// real CLI, so a host process that serves many sessions never carries one
/// session's token in its own environment. Returns the shim's path — the
/// provider surfaces it to the agent through a session instruction.
pub fn write_session_shim(env: &AgentLaunchEnv) -> anyhow::Result<PathBuf> {
    crate::fs_ext::create_private_dir_all(&env.shim_directory)
        .with_context(|| format!("could not create {}", env.shim_directory.display()))?;
    #[cfg(unix)]
    let shim = {
        let path = env.shim_directory.join("goddard-agent");
        let parent = env
            .parent_task_id
            .map(|id| format!(" {}='{id}'", waku_protocol::AGENT_PARENT_TASK_ENV))
            .unwrap_or_default();
        let reservation = env
            .resource_reservation
            .map(|id| format!(" {}='{id}'", waku_protocol::AGENT_RESOURCE_RESERVATION_ENV))
            .unwrap_or_default();
        let script = format!(
            "#!/bin/sh\nexec env {}='{}' {}='{}' {}='{}'{}{} '{}' \"$@\"\n",
            waku_protocol::DAEMON_ADDRESS_ENV,
            shell_quote_escape(&env.daemon_address),
            waku_protocol::AGENT_TOKEN_ENV,
            shell_quote_escape(&env.token),
            waku_protocol::AGENT_TASK_ENV,
            env.task_id,
            parent,
            reservation,
            shell_quote_escape(&env.cli_path.display().to_string()),
        );
        write_private_executable(&path, script.as_bytes())?;
        path
    };
    #[cfg(windows)]
    let shim = {
        let path = env.shim_directory.join("goddard-agent.cmd");
        let parent = env
            .parent_task_id
            .map(|id| format!("set \"{}={id}\"\r\n", waku_protocol::AGENT_PARENT_TASK_ENV))
            .unwrap_or_default();
        let reservation = env
            .resource_reservation
            .map(|id| {
                format!(
                    "set \"{}={id}\"\r\n",
                    waku_protocol::AGENT_RESOURCE_RESERVATION_ENV
                )
            })
            .unwrap_or_default();
        let script = format!(
            "@echo off\r\nset \"{}={}\"\r\nset \"{}={}\"\r\nset \"{}={}\"\r\n{}{}\"{}\" %*\r\n",
            waku_protocol::DAEMON_ADDRESS_ENV,
            env.daemon_address,
            waku_protocol::AGENT_TOKEN_ENV,
            env.token,
            waku_protocol::AGENT_TASK_ENV,
            env.task_id,
            parent,
            reservation,
            env.cli_path.display(),
        );
        write_private_executable(&path, script.as_bytes())?;
        path
    };
    Ok(shim)
}

/// The agent-surface instruction a session learns through whichever channel
/// its provider offers — an attached instruction entry, a launch flag, a
/// config-registered file, or the first-prompt context block. `command` is
/// how the session invokes the CLI: `goddard-agent` when `PATH` carries it,
/// the shim's path for shared-service providers.
pub fn surface_instruction(command: &str, scope: &AgentSurfaceScope) -> String {
    let mut instruction = format!(
        "<goddard-agent>\nGoddard gives this session a `{command}` CLI; \
         `{command} --help` documents every subcommand's flags and inputs."
    );
    instruction.push_str(&format!(
        "\n- `computer js` / `computer reset` — when Computer Use is enabled for this task, execute JavaScript or reset its persistent kernel using `{command} computer js --text 'jsRepl.write(1 + 1)'` (or `--file script.js`; `--file -` reads stdin). Read the bundled Computer Use skill before the first call; open returned image paths with your image-reading tool."
    ));
    instruction.push_str(&format!(
        "\n- `wireframe PATH` — validate a workspace-relative .wireframe.html or .wireframe.json file and open its right-panel preview. Save task wireframes under `temp/wireframes/` by default. Only commit them if the user explicitly asks to version them. Requires Settings → Experiments → Wireframes. See `{command} wireframe --help` for formats and planning companions."
    ));
    if !scope.boss {
        instruction.push_str(&format!(
            "\n- `terminal open` — in ordinary tasks, use `{command} terminal open` when the user asks for an interactive shell in the task's desktop right panel. The shell starts in the task's workspace."
        ));
    }
    if scope.task_tools {
        instruction.push_str(&format!(
            "\n- `create` — when the user asks you to create, start, or \
             spawn another task or session, including running work in a \
             separate task (e.g. `{command} create --project /abs/project --text 'Summarize the diff'`)\n\
             - `prompt` — when the user asks you to send a message to \
             another task\n\
             - `read` — to read a task's transcript\n\
             - `search` — to search {} task transcripts\n\
             - `history search` — to find retained work (tasks, employees, \
             earlier Boss chats) by topic, person, date, or source kind; \
             archived records included",
            if scope.boss {
                "every project's"
            } else {
                "this project's"
            }
        ));
    } else {
        // Every scoped credential reads its own task's transcript — the
        // provider-switch handoff and side chats rely on it — so the read
        // bullet appears even when the cross-task surface is off.
        instruction.push_str(&format!(
            "\n- `read` — to read this task's transcript \
             (`{command} read`, or `{command} read --turn N` for one turn)"
        ));
    }
    instruction.push_str(&format!(
        "\n- `map` — request Jev-ranked source context for a precise code question \
         (e.g. `{command} map --text 'What controls session expiry?' --intent understand')"
    ));
    instruction.push_str(
        "\nUse `map` when you need to locate unfamiliar code; include \
         known paths or symbols as anchors, and pass `known_paths` so \
         results can favor new context. Results are bounded leads; read \
         the source before editing and narrow with `path` when truncated.",
    );
    if scope.memory {
        instruction.push_str(&format!(
            "\n- `memory` — the project's shared memory bucket, recorded \
             notes that outlive this session: `{command} memory overview` \
             shows the compacted overview, `scan`/`zoom`/`record`/`confirm`/`summary`/`buckets` \
             read and write it. {}",
            waku_protocol::boss::MEMORY_RECORDING_GUIDANCE
        ));
    }
    if scope.settings_writes {
        instruction.push_str(
            "\n- `command` — manage the user's custom commands; may be used \
             proactively whenever adding one would help",
        );
    }
    instruction.push_str(&format!(
        "\n- `rename` — before considering a rename, read this task's transcript with \
             `{command} read` to see its current title. After the user grants \
             rename permission in its transcript, rename this task only if it has \
             substantially changed or pivoted since the current title was set. Keep \
             the title recognizable by its unique subject; describe the task's \
             purpose, not recent steps or progress. Every rename requires human \
             approval; without a single-use pre-approval from the user's bare \
             `/rename` command, `rename` waits for the user to approve the proposed \
             title. A previous approval never authorizes another rename."
    ));
    if scope.task_tools {
        instruction.push_str(&format!(
            "\n\n`create`, `prompt`, and `read` act on the user's other \
             tasks under this task's name — use them only when the user \
             asks, never for exploration, convenience, or \
             self-orchestration. `search` is read-only and confined to \
             {} — use it to find which {} tasks are \
             worth `read`ing.",
            if scope.boss {
                "no project: it spans every project this daemon knows"
            } else {
                "this task's project"
            },
            if scope.boss { "matching" } else { "sibling" }
        ));
        instruction.push_str(
            " `ask` renders a structured question in the user's client and \
             blocks until they answer, clarify, or dismiss it — use it when \
             a human decision must come back before you can proceed, not \
             for questions a reply can carry.",
        );
        instruction.push_str(&format!(
            " `archive` proposes archiving {} by task id \
             — the user reviews the named tasks and your reason on a request \
             card, and nothing is archived without their approval.",
            if scope.boss {
                "tasks in any project this daemon knows"
            } else {
                "tasks in this project"
            }
        ));
    }
    if let Some(parent) = scope.parent_task_id {
        instruction.push_str(&format!(
            " This session is a side chat of task {parent}; `read` its \
             transcript when you need its context."
        ));
    }
    instruction.push_str(&format!(
        " Link a task in your reply as `[title]({}<task_id>)` and Goddard \
         renders it as a link that opens it.",
        waku_protocol::TASK_LINK_PREFIX
    ));
    instruction.push_str(&format!(
        "\n- `resource` — reserve host resources before simulator/emulator, expensive native build, or shared desktop input work. \
         Use `{command} resource run --json '{{\"resources\":{{\"native_builds\":1}},\"purpose\":\"native build\"}}' -- COMMAND ARGS`. \
         Reservations stay held until the turn ends. Later commands in the same turn can reuse a subset of the reserved resources automatically. \
         Acquire the full set of resources you need together. To switch to a different set, get your reservation ID from `resource status` and run `resource release ID` first. \
         iOS uses `exclusive:[\"ios:<UDID>\"]` plus `resident_devices:1`; Android uses `android:<AVD>`; a physical device uses `device:<id>` with no `resident_devices`; a brokered Linux VM uses `linux:<name>`. \
         Add `desktop_input:1` for shared focus/input, not for isolated app processes. \
         Shut down owned virtual devices before ending a reservation; idle devices still consume capacity. \
         `resource status` shows owners and queues; waits need no model retries. Raw shell launches can bypass this cooperative broker."
    ));
    instruction.push_str(&format!(
        "\n- `scratch` — a per-task folder that survives machine restarts, for reproducible work only (downloads, fixtures, caches): \
         `{command} scratch [NAME]` prints its path, `{command} scratch list` shows existing folders. \
         It is deleted when this task is archived or removed, and Reclaim Disk Space may drop an idle task's pool — keep anything worth keeping in the repository."
    ));
    instruction.push_str("\n</goddard-agent>");
    instruction
}

/// The prompt shared-service sessions get in place of a launch environment:
/// the same contract the CLI's own help states, with the session-scoped
/// launcher's path as the command because `PATH` cannot carry it.
pub fn shared_service_instruction(shim: &Path, env: &AgentLaunchEnv) -> String {
    surface_instruction(&shim.display().to_string(), &env.scope())
}

#[cfg(unix)]
fn shell_quote_escape(value: &str) -> String {
    value.replace('\'', "'\\''")
}

fn write_private_executable(path: &Path, contents: &[u8]) -> anyhow::Result<()> {
    use std::io::Write as _;
    let temporary = path.with_extension("tmp");
    {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .with_context(|| format!("could not create {}", temporary.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(std::fs::Permissions::from_mode(0o700))?;
        }
        file.write_all(contents)?;
    }
    std::fs::rename(&temporary, path)
        .with_context(|| format!("could not install {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(text: &str, sender: Option<Uuid>) -> AgentPrompt {
        AgentPrompt {
            prompt: text.to_owned(),
            transport: None,
            sender,
            queued_id: Some(Uuid::new_v4()),
            submission_id: None,
            context: None,
            hidden: false,
            report_trigger: None,
        }
    }

    #[test]
    fn a_minted_token_resolves_to_its_owning_session_until_revoked() {
        let state = AgentState::default();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let first_token = state.mint(first);
        let second_token = state.mint(second);

        assert_eq!(state.resolve(&first_token), Some(first));
        assert_eq!(state.resolve(&second_token), Some(second));
        assert_eq!(state.resolve("not-a-token"), None);

        state.revoke_session(first);
        assert_eq!(state.resolve(&first_token), None);
        assert_eq!(state.resolve(&second_token), Some(second));
    }

    #[test]
    fn queued_prompts_pop_in_submission_order() {
        let state = AgentState::default();
        let session = Uuid::new_v4();
        state.enqueue(session, prompt("one", None));
        state.enqueue(session, prompt("two", None));

        assert_eq!(state.pop_queued(session).unwrap().prompt, "one");
        // A requeued prompt returns to the head ahead of later submissions.
        let popped = prompt("one", None);
        state.requeue_front(session, popped);
        state.enqueue(session, prompt("three", None));

        let order: Vec<String> = [
            state.pop_queued(session),
            state.pop_queued(session),
            state.pop_queued(session),
        ]
        .into_iter()
        .flatten()
        .map(|entry| entry.prompt)
        .collect();
        assert_eq!(order, ["one", "two", "three"]);
        assert!(state.pop_queued(session).is_none());
    }

    #[test]
    fn remove_queued_drops_only_the_named_entry() {
        let state = AgentState::default();
        let session = Uuid::new_v4();
        let first = prompt("one", None);
        let first_id = first.queued_id.unwrap();
        state.enqueue(session, first);
        state.enqueue(session, prompt("two", None));

        assert!(state.remove_queued(session, first_id));
        // A second removal finds nothing, and the sibling stays parked.
        assert!(!state.remove_queued(session, first_id));
        assert_eq!(state.pop_queued(session).unwrap().prompt, "two");
        assert!(state.pop_queued(session).is_none());
        // Removing from a session with no queue is a miss, not an error.
        assert!(!state.remove_queued(session, Uuid::new_v4()));
    }

    #[test]
    fn seed_queue_restores_mirrored_entries_without_duplicates() {
        let state = AgentState::default();
        let session = Uuid::new_v4();
        let restored = prompt("one", None);
        let restored_id = restored.queued_id.unwrap();

        // A restart emptied the memory copy; the document's mirrors refill it.
        state.seed_queue(session, vec![restored, prompt("two", None)]);

        // Seeding is additive only for ids the queue does not already hold.
        // The document is the order of record: "two" lost its mirror, so it
        // falls behind the entries the document still places.
        state.seed_queue(
            session,
            vec![
                AgentPrompt {
                    prompt: "one rewritten".into(),
                    transport: None,
                    sender: None,
                    queued_id: Some(restored_id),
                    submission_id: None,
                    context: None,
                    hidden: false,
                    report_trigger: None,
                },
                prompt("three", None),
            ],
        );
        let order: Vec<String> = [
            state.pop_queued(session),
            state.pop_queued(session),
            state.pop_queued(session),
        ]
        .into_iter()
        .flatten()
        .map(|entry| entry.prompt)
        .collect();
        assert_eq!(order, ["one", "three", "two"]);
    }

    #[test]
    fn a_rejected_queued_steer_requeues_but_a_direct_one_drops() {
        let state = AgentState::default();
        let session = Uuid::new_v4();

        let queued = prompt("drained", None);
        let queued_id = queued.queued_id.unwrap();
        state.record_pending_steer(session, queued);
        state.record_pending_steer(
            session,
            AgentPrompt {
                prompt: "direct".into(),
                transport: None,
                sender: None,
                queued_id: None,
                submission_id: None,
                context: None,
                hidden: false,
                report_trigger: None,
            },
        );

        let _ = state.note_driver_event(
            session,
            &DriverEvent::SteerRejected {
                submission_id: None,
                message: "drained".into(),
                reason: "turn ended".into(),
                reason_i18n: None,
                hidden: false,
            },
        );
        // The mirrored chip's prompt returns to the head of the queue.
        assert_eq!(
            state.pop_queued(session).unwrap().queued_id,
            Some(queued_id)
        );

        let _ = state.note_driver_event(
            session,
            &DriverEvent::SteerRejected {
                submission_id: None,
                message: "direct".into(),
                reason: "turn ended".into(),
                reason_i18n: None,
                hidden: false,
            },
        );
        assert!(state.pop_queued(session).is_none());
    }

    #[test]
    fn a_rejected_context_steer_returns_to_the_caller_unrequeued() {
        let state = AgentState::default();
        let session = Uuid::new_v4();
        state.record_pending_steer(
            session,
            AgentPrompt {
                prompt: "context".into(),
                transport: None,
                sender: None,
                queued_id: None,
                submission_id: None,
                context: Some(ContextSteer::Memory),
                hidden: false,
                report_trigger: None,
            },
        );
        assert!(state.context_steer_pending(session));

        let rejected = state
            .note_driver_event(
                session,
                &DriverEvent::SteerRejected {
                    submission_id: None,
                    message: "context".into(),
                    reason: "turn ended".into(),
                    reason_i18n: None,
                    hidden: false,
                },
            )
            .expect("the rejected context steer resolves to its record");
        assert_eq!(rejected.context, Some(ContextSteer::Memory));
        // Not requeued, and the session is free to retry the injection.
        assert!(!state.context_steer_pending(session));
        assert!(state.pop_queued(session).is_none());
    }

    #[test]
    fn turn_events_decide_where_a_prompt_waits() {
        let state = AgentState::default();
        let session = Uuid::new_v4();

        assert!(!state.has_open_turn(session));
        assert!(!state.is_working(session));
        assert!(!state.has_parked_turn(session));

        let _ = state.note_driver_event(session, &DriverEvent::TurnStarted);
        assert!(state.has_open_turn(session));
        assert!(state.is_working(session));
        assert!(!state.has_parked_turn(session));

        let _ = state.note_driver_event(session, &DriverEvent::TurnParked);
        assert!(state.has_open_turn(session));
        assert!(!state.is_working(session));
        assert!(state.has_parked_turn(session));

        let _ = state.note_driver_event(
            session,
            &DriverEvent::TurnFinished {
                success: true,
                summary: None,
                summary_i18n: None,
            },
        );
        assert!(!state.has_open_turn(session));
        assert!(!state.is_working(session));
    }

    #[test]
    fn a_parked_ask_resolves_from_the_user_input_commands() {
        let state = AgentState::default();
        let session = Uuid::new_v4();

        let (answered, answered_rx) = crossbeam_channel::bounded(1);
        assert!(state.try_park_ask(
            session,
            "agent-ask-one".into(),
            "a question".into(),
            None,
            answered
        ));
        assert!(state.resolve_user_input(
            session,
            &Command::RespondUserInput {
                request_id: "agent-ask-one".into(),
                answers: vec![crate::model::UserInputAnswer {
                    question_id: "question-0".into(),
                    answers: vec!["Staging".into()],
                }],
            },
        ));
        assert_eq!(
            answered_rx.recv().unwrap(),
            AgentAskOutcome::Answers {
                answers: vec![crate::model::UserInputAnswer {
                    question_id: "question-0".into(),
                    answers: vec!["Staging".into()],
                }],
            },
        );

        let (clarified, clarified_rx) = crossbeam_channel::bounded(1);
        assert!(state.try_park_ask(
            session,
            "agent-ask-two".into(),
            "a question".into(),
            None,
            clarified
        ));
        assert!(state.resolve_user_input(
            session,
            &Command::ClarifyUserInput {
                request_id: "agent-ask-two".into(),
                content: "neither, use the preview env".into(),
            },
        ));
        assert_eq!(
            clarified_rx.recv().unwrap(),
            AgentAskOutcome::Clarified {
                content: "neither, use the preview env".into(),
            },
        );

        let (dismissed, dismissed_rx) = crossbeam_channel::bounded(1);
        assert!(state.try_park_ask(
            session,
            "agent-ask-three".into(),
            "a question".into(),
            None,
            dismissed
        ));
        assert!(state.resolve_user_input(
            session,
            &Command::CancelUserInput {
                request_id: "agent-ask-three".into(),
            },
        ));
        assert_eq!(dismissed_rx.recv().unwrap(), AgentAskOutcome::Cancelled,);
    }

    #[test]
    fn a_chat_reply_only_resolves_the_associated_blocker_ask() {
        let state = AgentState::default();
        let session = Uuid::new_v4();
        let blocker = Uuid::new_v4();
        let (settled, outcome) = crossbeam_channel::bounded(1);
        assert!(state.try_park_ask(
            session,
            "agent-ask-color".into(),
            "Blue or Green?".into(),
            Some(blocker),
            settled,
        ));
        assert_eq!(
            state.resolve_chat_blocker_ask(session, Uuid::new_v4(), "Blue", || {
                panic!("an unrelated blocker must never write a receipt")
            }).unwrap(),
            None,
        );
        assert_eq!(state.resolve_chat_blocker_ask(session, blocker, "Blue", || Ok(false)).unwrap(), None);
        assert!(outcome.try_recv().is_err());
        assert_eq!(
            state.resolve_chat_blocker_ask(session, blocker, "Blue", || Ok(true)).unwrap().as_deref(),
            Some("agent-ask-color"),
        );
        assert_eq!(outcome.recv().unwrap(), AgentAskOutcome::Clarified { content: "Blue".into() });
    }

    #[test]
    fn a_second_parked_ask_is_refused_until_the_first_resolves() {
        let state = AgentState::default();
        let session = Uuid::new_v4();
        let (first, _first_rx) = crossbeam_channel::bounded(1);
        let (second, _second_rx) = crossbeam_channel::bounded(1);
        assert!(state.try_park_ask(session, "agent-ask-one".into(), "a question".into(), None, first));
        assert!(!state.try_park_ask(session, "agent-ask-two".into(), "a question".into(), None, second));

        state.remove_ask(session, "agent-ask-one");
        let (third, _third_rx) = crossbeam_channel::bounded(1);
        assert!(state.try_park_ask(
            session,
            "agent-ask-three".into(),
            "a question".into(),
            None,
            third
        ));
    }

    #[test]
    fn provider_owned_request_ids_fall_through_to_the_driver() {
        let state = AgentState::default();
        let session = Uuid::new_v4();
        let (settled, _rx) = crossbeam_channel::bounded(1);
        assert!(state.try_park_ask(
            session,
            "agent-ask-mine".into(),
            "a question".into(),
            None,
            settled
        ));

        // A request id the daemon never parked — including one from another
        // session — is not consumed here.
        assert!(!state.resolve_user_input(
            session,
            &Command::CancelUserInput {
                request_id: "provider-request".into(),
            },
        ));
        assert!(!state.resolve_user_input(
            Uuid::new_v4(),
            &Command::CancelUserInput {
                request_id: "agent-ask-mine".into(),
            },
        ));
    }

    #[test]
    fn a_finished_turn_cancels_parked_asks() {
        let state = AgentState::default();
        let session = Uuid::new_v4();
        let (settled, settle_rx) = crossbeam_channel::bounded(1);
        assert!(state.try_park_ask(
            session,
            "agent-ask-one".into(),
            "a question".into(),
            None,
            settled
        ));

        state.note_driver_event(
            session,
            &DriverEvent::TurnFinished {
                success: true,
                summary: None,
                summary_i18n: None,
            },
        );
        assert_eq!(settle_rx.recv().unwrap(), AgentAskOutcome::Cancelled);
    }

    #[test]
    fn revoking_the_session_cancels_parked_asks() {
        let state = AgentState::default();
        let session = Uuid::new_v4();
        let (settled, settle_rx) = crossbeam_channel::bounded(1);
        assert!(state.try_park_ask(
            session,
            "agent-ask-one".into(),
            "a question".into(),
            None,
            settled
        ));

        state.revoke_session(session);
        assert_eq!(settle_rx.recv().unwrap(), AgentAskOutcome::Cancelled);
    }

    #[test]
    fn an_accepted_steer_releases_its_sender_provenance() {
        let state = AgentState::default();
        let session = Uuid::new_v4();
        let sender = Uuid::new_v4();
        state.record_pending_steer(session, prompt("first", Some(sender)));
        state.record_pending_steer(session, prompt("second", None));

        // An exact echo takes its own entry, not the oldest.
        let taken = state.take_pending_steer(session, "second").unwrap();
        assert_eq!(taken.prompt, "second");
        assert_eq!(taken.sender, None);

        // A normalized echo releases the oldest pending steer.
        let taken = state
            .take_pending_steer(session, "unrecognized echo")
            .unwrap();
        assert_eq!(taken.prompt, "first");
        assert_eq!(taken.sender, Some(sender));
        assert!(state.take_pending_steer(session, "anything").is_none());
    }

    #[test]
    fn an_enveloped_steer_resolves_on_the_transport_echo() {
        let state = AgentState::default();
        let session = Uuid::new_v4();
        let sender = Uuid::new_v4();
        let mut wrapped = prompt("the sender's own words", Some(sender));
        wrapped.transport = Some("envelope\n\nthe sender's own words".into());
        state.record_pending_steer(session, wrapped);

        // The provider echoes the transport text; the popped record still
        // carries the sender's own words for the transcript.
        let taken = state
            .take_pending_steer(session, "envelope\n\nthe sender's own words")
            .unwrap();
        assert_eq!(taken.prompt, "the sender's own words");
        assert_eq!(taken.sender, Some(sender));
    }

    #[test]
    fn process_exit_drops_pending_steers_and_turn_state() {
        let state = AgentState::default();
        let session = Uuid::new_v4();
        let _ = state.note_driver_event(session, &DriverEvent::TurnStarted);
        state.record_pending_steer(session, prompt("in flight", Some(Uuid::new_v4())));

        let _ = state.note_driver_event(session, &DriverEvent::ProcessExited);

        assert!(!state.has_open_turn(session));
        assert!(state.take_pending_steer(session, "in flight").is_none());
    }

    fn launch_env(directory: &Path) -> AgentLaunchEnv {
        AgentLaunchEnv {
            token: "scoped-token".to_owned(),
            task_id: Uuid::new_v4(),
            parent_task_id: None,
            daemon_address: "127.0.0.1:7777".to_owned(),
            cli_path: PathBuf::from("/waku/bin/goddard-agent"),
            shim_directory: directory.to_path_buf(),
            task_tools: true,
            settings_writes: true,
            boss: false,
            memory: true,
            resource_reservation: None,
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_session_shim_execs_the_cli_with_the_scoped_credential() {
        let directory = std::env::temp_dir().join(format!("goddard-agent-test-{}", Uuid::new_v4()));
        let env = launch_env(&directory);

        let shim = write_session_shim(&env).expect("the shim should be written");

        let script = std::fs::read_to_string(&shim).expect("the shim is readable");
        assert!(script.starts_with("#!/bin/sh"));
        assert!(script.contains("exec env"));
        assert!(script.contains("GODDARD_AGENT_TOKEN='scoped-token'"));
        assert!(script.contains(&format!("GODDARD_TASK_ID='{}'", env.task_id)));
        assert!(script.contains("GODDARD_DAEMON_ADDRESS='127.0.0.1:7777'"));
        assert!(script.contains("'/waku/bin/goddard-agent' \"$@\""));

        use std::os::unix::fs::PermissionsExt as _;
        let mode = shim.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "the shim is private and executable");

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[cfg(unix)]
    #[test]
    fn a_side_chat_shim_carries_its_parent_task_id() {
        let directory = std::env::temp_dir().join(format!("goddard-agent-test-{}", Uuid::new_v4()));
        let parent = Uuid::new_v4();
        let env = AgentLaunchEnv {
            parent_task_id: Some(parent),
            ..launch_env(&directory)
        };

        let shim = write_session_shim(&env).expect("the shim should be written");
        let script = std::fs::read_to_string(&shim).expect("the shim is readable");
        assert!(script.contains(&format!("GODDARD_PARENT_TASK_ID='{parent}'")));

        // A plain session's shim carries no parent reference at all.
        let shim =
            write_session_shim(&launch_env(&directory)).expect("the plain shim should be written");
        let script = std::fs::read_to_string(&shim).expect("the plain shim is readable");
        assert!(!script.contains("GODDARD_PARENT_TASK_ID"));

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn the_shared_service_instruction_names_the_shim_and_the_contract() {
        let directory = std::env::temp_dir().join(format!("goddard-agent-test-{}", Uuid::new_v4()));
        let env = launch_env(&directory);
        let instruction = shared_service_instruction(Path::new("/x/goddard-agent"), &env);
        assert!(instruction.starts_with("<goddard-agent>\n"));
        assert!(instruction.ends_with("\n</goddard-agent>"));
        assert!(instruction.contains("/x/goddard-agent"));
        assert!(instruction.contains("only when the user asks"));
        assert!(instruction.contains("create, start, or spawn"));
        assert!(instruction.contains("`command`"));

        // The launch fixture carries the memory surface — the instruction
        // names `memory overview`; a launch without it drops the bullet.
        assert!(instruction.contains("memory overview"));
        let env = AgentLaunchEnv {
            memory: false,
            ..launch_env(&directory)
        };
        let instruction = shared_service_instruction(Path::new("/x/goddard-agent"), &env);
        assert!(!instruction.contains("memory overview"));

        // Each scope drops its own half of the contract when disabled.
        let env = AgentLaunchEnv {
            task_tools: false,
            ..launch_env(&directory)
        };
        let instruction = shared_service_instruction(Path::new("/x/goddard-agent"), &env);
        assert!(instruction.contains("`command`"));
        assert!(!instruction.contains("only when the user asks"));
        // The scoped read is still in the surface: every credential reads
        // its own task's transcript.
        assert!(instruction.contains("read this task's transcript"));
        assert!(instruction.contains("read --turn N"));

        // A side chat without the cross-task surface still names its parent.
        let parent = Uuid::new_v4();
        let env = AgentLaunchEnv {
            task_tools: false,
            settings_writes: false,
            parent_task_id: Some(parent),
            ..launch_env(&directory)
        };
        let instruction = shared_service_instruction(Path::new("/x/goddard-agent"), &env);
        assert!(instruction.contains(&format!("side chat of task {parent}")));
        assert!(instruction.contains("`map` — request Jev-ranked source context"));

        let env = AgentLaunchEnv {
            task_tools: true,
            settings_writes: false,
            ..launch_env(&directory)
        };
        let instruction = shared_service_instruction(Path::new("/x/goddard-agent"), &env);
        assert!(!instruction.contains("`command`"));
        assert!(instruction.contains("only when the user asks"));
    }

    #[test]
    fn the_surface_instruction_teaches_canonical_invocations() {
        let directory = std::env::temp_dir().join(format!("goddard-agent-test-{}", Uuid::new_v4()));
        let instruction =
            shared_service_instruction(Path::new("/x/goddard-agent"), &launch_env(&directory));
        // Whole-operation JSON payloads and the retired --stdin route are
        // never advertised: examples use command paths, positionals, and flags.
        for retired in [
            "create '{",
            "read '{",
            "map '{",
            "prompt '{",
            "computer js '{",
            "boss '{",
            "--stdin",
        ] {
            assert!(
                !instruction.contains(retired),
                "{retired} advertised: {instruction}"
            );
        }
        for canonical in [
            "computer js --text",
            "create --project",
            "map --text",
            "resource run --json",
        ] {
            assert!(
                instruction.contains(canonical),
                "missing {canonical}: {instruction}"
            );
        }
        // The scoped read bullet names the canonical --turn form.
        let scoped = AgentLaunchEnv {
            task_tools: false,
            ..launch_env(&directory)
        };
        let instruction = shared_service_instruction(Path::new("/x/goddard-agent"), &scoped);
        assert!(instruction.contains("read --turn N"), "{instruction}");
    }

    #[test]
    fn the_surface_block_is_owed_once_until_announced_or_revoked() {
        let state = AgentState::default();
        let session = Uuid::new_v4();
        let scope = AgentSurfaceScope {
            task_tools: true,
            settings_writes: false,
            parent_task_id: None,
            boss: false,
            memory: false,
        };
        assert!(state.surface_block(session).is_none());

        state.note_surface(session, scope);
        let block = state.surface_block(session).expect("the surface is owed");
        assert!(block.contains("`goddard-agent`"));
        assert!(block.contains("`map` — request Jev-ranked source context"));
        // Composing the block does not announce it — the steer path waits
        // for the provider's accept echo.
        assert!(state.surface_block(session).is_some());

        state.mark_surface_announced(session);
        assert!(state.surface_block(session).is_none());

        // A fresh runtime is owed the announcement again.
        state.note_surface(session, scope);
        assert!(state.surface_block(session).is_some());
        state.revoke_session(session);
        assert!(state.surface_block(session).is_none());
    }

    #[test]
    fn clear_session_forgets_credentials_queue_and_turns() {
        let state = AgentState::default();
        let session = Uuid::new_v4();
        let token = state.mint(session);
        state.enqueue(session, prompt("held", None));
        let _ = state.note_driver_event(session, &DriverEvent::TurnStarted);

        state.clear_session(session);

        assert_eq!(state.resolve(&token), None);
        assert!(state.pop_queued(session).is_none());
        assert!(!state.has_open_turn(session));
    }

    #[test]
    fn rotation_carry_rehomes_queue_and_user_stop_onto_the_successor() {
        let state = AgentState::default();
        let old = Uuid::new_v4();
        let next = Uuid::new_v4();
        state.enqueue(old, prompt("held", None));
        state.note_user_stop(old);

        state.migrate_queue(old, next);
        state.migrate_user_stop(old, next);

        assert!(state.has_queued(next));
        assert!(!state.has_queued(old));
        assert!(state.user_stopped(next));
        assert!(!state.user_stopped(old));
        state.clear_user_stop(next);
        assert_eq!(
            state.pop_queued(next).map(|entry| entry.prompt).as_deref(),
            Some("held")
        );
    }
}

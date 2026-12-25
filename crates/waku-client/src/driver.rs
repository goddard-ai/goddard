//! Provider-neutral handle implemented by the desktop RPC adapter.

use std::path::PathBuf;
use std::sync::Arc;

use crossbeam_channel::{Receiver, SendError, Sender, unbounded};
use uuid::Uuid;
use waku_protocol::computer_use::ComputerToolRequest;
use waku_protocol::model::{
    BackgroundWorkKey, DriverEvent, GoalOperation, MessageAttachment, ProviderResumeCursor,
    QueuedMessage, RuntimeEventCursor, RuntimeMode, UserInputAnswer,
};

#[derive(Clone)]
pub struct DriverEventSender {
    events: Sender<DriverEventBatch>,
    wake: smol::channel::Sender<()>,
}

/// One local delivery unit. A sequenced event and its replay cursor enter
/// the UI queue together, so a budgeted drain can yield at a safe boundary.
pub struct DriverEventBatch {
    pub event: DriverEvent,
    pub cursor: Option<RuntimeEventCursor>,
}

impl DriverEventSender {
    pub fn send(&self, event: DriverEvent) -> Result<(), SendError<DriverEvent>> {
        self.send_batch(DriverEventBatch {
            event,
            cursor: None,
        })
    }

    /// Deliver output and the cursor that acknowledges precisely that output.
    pub fn send_sequenced(
        &self,
        event: DriverEvent,
        cursor: RuntimeEventCursor,
    ) -> Result<(), SendError<DriverEvent>> {
        self.send_batch(DriverEventBatch {
            event,
            cursor: Some(cursor),
        })
    }

    fn send_batch(&self, batch: DriverEventBatch) -> Result<(), SendError<DriverEvent>> {
        self.events
            .send(batch)
            .map_err(|error| SendError(error.0.event))?;
        let _ = self.wake.try_send(());
        Ok(())
    }
}

pub fn event_channel(
    wake: smol::channel::Sender<()>,
) -> (DriverEventSender, Receiver<DriverEventBatch>) {
    let (events, receiver) = unbounded();
    (DriverEventSender { events, wake }, receiver)
}

#[derive(Clone)]
pub struct DriverHandle {
    inner: Arc<dyn DriverControl>,
}

impl DriverHandle {
    pub fn from_control(control: Arc<dyn DriverControl>) -> Self {
        Self { inner: control }
    }

    /// The daemon runtime this attachment controls, when it has one.
    /// Reading the identity performs no IPC.
    pub fn daemon_runtime_id(&self) -> Option<Uuid> {
        self.inner.daemon_runtime_id()
    }

    pub fn note_event_applied(&self, cursor: RuntimeEventCursor) -> bool {
        self.inner.note_event_applied(cursor)
    }

    pub fn recovery_stamp_is_current(
        &self,
        stamp: waku_protocol::model::RecoveryWindowStamp,
    ) -> bool {
        self.inner.recovery_stamp_is_current(stamp)
    }

    pub fn apply_recovery_window(
        &self,
        stamp: waku_protocol::model::RecoveryWindowStamp,
        view_generation: u64,
        apply: &mut dyn FnMut() -> bool,
    ) -> bool {
        self.inner
            .apply_recovery_window(stamp, view_generation, apply)
    }

    pub fn apply_recovery_provider_reset(
        &self,
        stamp: waku_protocol::model::RecoveryWindowStamp,
        view_generation: u64,
        apply: &mut dyn FnMut() -> bool,
    ) -> bool {
        self.inner
            .apply_recovery_provider_reset(stamp, view_generation, apply)
    }

    pub fn note_recovery_controls_applied(
        &self,
        stamp: waku_protocol::model::RecoveryWindowStamp,
        view_generation: u64,
    ) -> bool {
        self.inner
            .note_recovery_controls_applied(stamp, view_generation)
    }

    pub fn same_control(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// Send a prompt along with the ids this client gave the turn it opened
    /// and that turn's user message, so the daemon can publish the same
    /// identity to every other client attached to the runtime. `hidden`
    /// marks the internal "continue" nudge: provider-facing text no client
    /// renders. `attachments` are the composer's chips — `prompt` already
    /// carries their mention text; providers with a native attachment channel
    /// send them structurally too.
    pub fn prompt(
        &self,
        prompt: String,
        mode: RuntimeMode,
        turn_id: Option<Uuid>,
        message_id: Option<Uuid>,
        hidden: bool,
        attachments: Vec<MessageAttachment>,
    ) {
        self.inner
            .prompt(prompt, mode, turn_id, message_id, hidden, attachments);
    }

    /// Submit under an immutable selection and report explicit refusal.
    /// Enqueue immediately; await the returned request off the UI thread.
    pub fn prompt_with_configuration(
        &self,
        prompt: String,
        configuration: waku_protocol::PromptConfiguration,
        turn_id: Option<Uuid>,
        message_id: Option<Uuid>,
        hidden: bool,
        attachments: Vec<MessageAttachment>,
        presentation: Option<waku_protocol::PromptPresentation>,
    ) -> anyhow::Result<crate::PendingRequest> {
        self.inner.prompt_with_configuration(
            prompt,
            configuration,
            turn_id,
            message_id,
            hidden,
            attachments,
            presentation,
        )
    }

    pub fn supports_steer(&self) -> bool {
        self.inner.supports_steer()
    }

    /// Deliver a steering message into the running turn. `hidden` marks
    /// client-injected context: the daemon records it so the accepted or
    /// rejected echo republishes hidden and no client paints a transcript
    /// row for it.
    pub fn steer(&self, prompt: String, hidden: bool) {
        self.inner.steer(prompt, hidden);
    }

    /// Deliver a visible steer with its durable queue identity and presentation.
    pub fn steer_with_submission(&self, prompt: String, queued_message: QueuedMessage) {
        self.inner.steer_with_submission(prompt, queued_message);
    }

    pub fn cancel(&self) {
        self.inner.cancel();
    }

    pub fn cancel_computer_use(&self) {
        self.inner.cancel_computer_use();
    }

    pub fn refresh_background_work(&self) {
        self.inner.refresh_background_work();
    }

    pub fn stop_background_work(&self, key: BackgroundWorkKey, control_id: String) {
        self.inner.stop_background_work(key, control_id);
    }

    pub fn respond(&self, request_id: String, option_id: String) {
        self.inner.respond(request_id, option_id);
    }

    pub fn respond_user_input(&self, request_id: String, answers: Vec<UserInputAnswer>) {
        self.inner.respond_user_input(request_id, answers);
    }

    /// Whether the provider can settle a user-input request without
    /// structured answers — clarify and dismiss ride this bit.
    pub fn supports_user_input_actions(&self) -> bool {
        self.inner.supports_user_input_actions()
    }

    pub fn clarify_user_input(&self, request_id: String, content: String) {
        self.inner.clarify_user_input(request_id, content);
    }

    pub fn cancel_user_input(&self, request_id: String) {
        self.inner.cancel_user_input(request_id);
    }

    /// Read or mutate the provider-persisted thread goal. Outcomes arrive
    /// asynchronously as `DriverEvent::GoalUpdated` or `DriverEvent::Error`.
    pub fn goal(&self, operation: GoalOperation) {
        self.inner.goal(operation);
    }

    /// Ask the provider to compact the session's context. Admission,
    /// progress, and the outcome arrive asynchronously through driver
    /// events — a compaction activity card, a turn settle, or
    /// `DriverEvent::Error`.
    pub fn compact(&self) {
        self.inner.compact();
    }

    pub fn run_computer_tool(&self, request: ComputerToolRequest) {
        self.inner.run_computer_tool(request);
    }

    pub fn reject_computer_tool(&self, request: ComputerToolRequest, reason: String) {
        self.inner.reject_computer_tool(request, reason);
    }

    pub fn apply_options(&self, options: SessionOptions) -> bool {
        self.inner.apply_options(options)
    }

    pub fn rollback(&self, turns: usize) -> anyhow::Result<Option<ProviderResumeCursor>> {
        self.inner.rollback(turns)
    }

    pub fn fork(&self, turns_to_remove: usize) -> anyhow::Result<ProviderResumeCursor> {
        self.inner.fork(turns_to_remove)
    }

    pub fn set_detail_visible(&self, visible: bool) {
        self.inner.set_detail_visible(visible);
    }

    pub fn close(&self) {
        self.inner.close();
    }
}

pub trait DriverControl: Send + Sync {
    fn daemon_runtime_id(&self) -> Option<Uuid> {
        None
    }

    fn note_event_applied(&self, _cursor: RuntimeEventCursor) -> bool {
        true
    }

    fn recovery_stamp_is_current(&self, _stamp: waku_protocol::model::RecoveryWindowStamp) -> bool {
        false
    }

    /// The callback must be bounded, local, and must not call the driver.
    fn apply_recovery_window(
        &self,
        _stamp: waku_protocol::model::RecoveryWindowStamp,
        _view_generation: u64,
        _apply: &mut dyn FnMut() -> bool,
    ) -> bool {
        false
    }

    /// The callback must be bounded, local, and must not call the driver.
    fn apply_recovery_provider_reset(
        &self,
        _stamp: waku_protocol::model::RecoveryWindowStamp,
        _view_generation: u64,
        _apply: &mut dyn FnMut() -> bool,
    ) -> bool {
        false
    }

    fn note_recovery_controls_applied(
        &self,
        _stamp: waku_protocol::model::RecoveryWindowStamp,
        _view_generation: u64,
    ) -> bool {
        false
    }

    fn prompt(
        &self,
        prompt: String,
        mode: RuntimeMode,
        turn_id: Option<Uuid>,
        message_id: Option<Uuid>,
        hidden: bool,
        attachments: Vec<MessageAttachment>,
    );
    fn prompt_with_configuration(
        &self,
        _prompt: String,
        _configuration: waku_protocol::PromptConfiguration,
        _turn_id: Option<Uuid>,
        _message_id: Option<Uuid>,
        _hidden: bool,
        _attachments: Vec<MessageAttachment>,
        _presentation: Option<waku_protocol::PromptPresentation>,
    ) -> anyhow::Result<crate::PendingRequest> {
        anyhow::bail!("this transport cannot enforce the selected prompt settings")
    }
    fn supports_steer(&self) -> bool {
        false
    }
    fn steer(&self, _prompt: String, _hidden: bool) {}
    fn steer_with_submission(&self, prompt: String, _queued_message: QueuedMessage) {
        self.steer(prompt, false);
    }
    fn cancel(&self);
    fn cancel_computer_use(&self) {}
    fn refresh_background_work(&self) {}
    fn stop_background_work(&self, _key: BackgroundWorkKey, _control_id: String) {}
    fn respond(&self, request_id: String, option_id: String);
    fn respond_user_input(&self, _request_id: String, _answers: Vec<UserInputAnswer>) {}
    /// Whether the provider can settle a user-input request without
    /// structured answers — clarify and dismiss ride this bit, reported
    /// by the daemon in the attach/start response.
    fn supports_user_input_actions(&self) -> bool {
        false
    }
    fn clarify_user_input(&self, _request_id: String, _content: String) {}
    fn cancel_user_input(&self, _request_id: String) {}
    fn goal(&self, _operation: GoalOperation) {}
    fn compact(&self) {}
    fn run_computer_tool(&self, _request: ComputerToolRequest) {}
    fn reject_computer_tool(&self, _request: ComputerToolRequest, _reason: String) {}
    fn apply_options(&self, _options: SessionOptions) -> bool {
        false
    }
    fn rollback(&self, turns: usize) -> anyhow::Result<Option<ProviderResumeCursor>>;
    fn fork(&self, _turns_to_remove: usize) -> anyhow::Result<ProviderResumeCursor> {
        anyhow::bail!("conversation forking is not supported by this provider transport")
    }
    fn set_detail_visible(&self, _visible: bool) {}
    fn close(&self) {}
}

pub struct DriverStartOptions {
    pub binary: PathBuf,
    pub cwd: PathBuf,
    pub mode: RuntimeMode,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub service_tier: Option<String>,
    pub context_window: Option<String>,
    pub agent_preset: Option<String>,
    pub computer_use_enabled: bool,
    /// The session carries history its agent should be able to read back —
    /// suspended prior providers or a side-chat parent — so the daemon
    /// mints the scoped `goddard-agent` credential even when the cross-task
    /// agent tools are off.
    pub read_own_transcript: bool,
    pub provider_cursor: Option<ProviderResumeCursor>,
}

pub use waku_protocol::model::SessionOptions;

#[cfg(test)]
mod event_batch_tests {
    use super::*;

    #[test]
    fn startup_replay_output_and_cursor_are_delivered_as_one_unit() {
        let (wake, wake_events) = smol::channel::bounded(1);
        let (sender, events) = event_channel(wake);
        let cursor = RuntimeEventCursor {
            runtime_id: Uuid::new_v4(),
            epoch: Uuid::new_v4(),
            sequence: 12,
        };
        sender
            .send_sequenced(DriverEvent::TextDelta("output".into()), cursor)
            .unwrap();
        assert!(wake_events.try_recv().is_ok());
        let batch = events.try_recv().unwrap();
        assert!(matches!(batch.event, DriverEvent::TextDelta(text) if text == "output"));
        assert_eq!(batch.cursor, Some(cursor));
        assert!(events.is_empty());
        drop(events);
        assert!(
            sender
                .send(DriverEvent::TextDelta("closed".into()))
                .is_err()
        );
    }
}

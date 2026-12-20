import type { SequencedEvent } from "./generated";

type Slots = {
  epoch: string;
  sequence: number;
  permission?: SequencedEvent;
  question?: SequencedEvent;
  daemon?: SequencedEvent;
};
const MAX_RUNTIMES = 128;
const MAX_EVENT_CODE_UNITS = 32 * 1024;

/** Bounded, in-memory approximation of an older daemon's pending controls. */
export class UnfilteredAttention {
  private readonly entries = new Map<string, Slots>();

  clear() {
    this.entries.clear();
  }

  observe(key: string, event: SequencedEvent, wireLength?: number) {
    const kind = event.event.kind;
    if (
      ![
        "permission",
        "userInputRequested",
        "requestSettled",
        "turnFinished",
        "turnCancelled",
        "processExited",
      ].includes(kind)
    )
      return;
    let state = this.entries.get(key);
    if (!state || state.epoch !== event.epoch) state = { epoch: event.epoch, sequence: -1 };
    if (event.sequence <= state.sequence) return;
    state.sequence = event.sequence;
    const payload = event.event.payload;
    const id =
      payload &&
      typeof payload === "object" &&
      "requestId" in payload &&
      typeof payload.requestId === "string"
        ? payload.requestId
        : null;
    if (kind === "permission" && id) {
      const daemon = ["agent-rename-", "agent-archive-", "plan-finalize-"].some((prefix) =>
        id.startsWith(prefix),
      );
      const slot = daemon ? "daemon" : "permission";
      state[slot] =
        (wireLength ?? JSON.stringify(event).length) <= MAX_EVENT_CODE_UNITS ? event : undefined;
    } else if (kind === "userInputRequested" && id) {
      state.question =
        (wireLength ?? JSON.stringify(event).length) <= MAX_EVENT_CODE_UNITS ? event : undefined;
    } else if (kind === "requestSettled" && id) {
      for (const slot of ["permission", "question", "daemon"] as const) {
        const value = state[slot]?.event.payload;
        if (value && typeof value === "object" && "requestId" in value && value.requestId === id)
          state[slot] = undefined;
      }
    } else if (kind === "turnFinished" || kind === "turnCancelled") {
      state.permission = undefined;
      state.question = undefined;
    } else if (kind === "processExited") {
      state.permission = undefined;
      state.question = undefined;
      state.daemon = undefined;
    }
    this.entries.delete(key);
    this.entries.set(key, state);
    if (this.entries.size > MAX_RUNTIMES) this.entries.delete(this.entries.keys().next().value!);
  }

  forRuntime(key: string) {
    const state = this.entries.get(key);
    return state
      ? [state.permission, state.question, state.daemon]
          .filter((event): event is SequencedEvent => !!event)
          .sort((a, b) => a.sequence - b.sequence)
      : [];
  }
}

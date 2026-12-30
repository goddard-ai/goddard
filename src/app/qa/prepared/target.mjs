// This module is copied outside the source tree for one managed QA attempt.
// Target dev tooling explicitly imports the copy and supplies an isolated
// fixture handler and the revision stamped into its build.
export function connectGuidedQa(fixture, { buildRevision, prepare, observeAction }) {
  if (buildRevision !== fixture.binding.revision) return () => {};
  const socket = new WebSocket(fixture.endpoint);
  let receipt;
  let prepared;
  let closed = false;
  let running = false;
  let guide;
  let lease;
  let hiddenLease;
  let expiresAt = 0;
  let panel;
  let showPlacement;
  let unsubscribe;
  const send = (message) => {
    if (socket.readyState === WebSocket.OPEN) socket.send(JSON.stringify(message));
  };
  const isCurrent = () => (prepared?.isCurrent ?? prepared?.isReady)?.call(prepared) === true;
  const visible = () => document.visibilityState === "visible" && prepared?.isReady() === true;
  const remove = () => {
    panel?.remove();
    panel = undefined;
    showPlacement = undefined;
  };
  const paint = () => {
    if (!guide || lease === hiddenLease || performance.now() >= expiresAt ||
        document.visibilityState !== "visible" || !isCurrent()) {
      remove();
      return;
    }
    if (!document.body) {
      send({ type: "placement", lease, placement: "qaWindow" });
      return;
    }
    if (!panel) {
      panel = document.createElement("aside");
      panel.setAttribute("aria-label", "QA guidance");
      panel.style.cssText = "position:fixed;z-index:2147483647;max-width:min(320px,calc(100vw - 24px));background:#222;color:white;padding:10px 12px;border:1px solid #999;border-radius:8px;box-sizing:border-box;pointer-events:none;font:14px system-ui";
      const instruction = document.createElement("span");
      instruction.textContent = guide.instruction;
      const hide = document.createElement("button");
      hide.type = "button";
      hide.textContent = "Hide";
      hide.style.cssText = "pointer-events:auto;margin-left:8px";
      hide.addEventListener("click", () => {
        hiddenLease = lease;
        send({ type: "placement", lease, placement: "hidden" });
        remove();
      });
      panel.append(instruction, hide);
      document.body.append(panel);
    }
    const anchor = guide.anchor && document.querySelector(guide.anchor);
    const rect = anchor?.getBoundingClientRect();
    const box = panel.getBoundingClientRect();
    const anchored = !!rect && rect.width > 0 && rect.height > 0 && rect.top >= 0 &&
      rect.bottom <= window.innerHeight && rect.left < window.innerWidth && rect.right > 0 &&
      rect.bottom + box.height + 12 <= window.innerHeight &&
      getComputedStyle(anchor).visibility === "visible";
    const left = anchored ? Math.min(Math.max(12, rect.left), window.innerWidth - box.width - 12) : 12;
    panel.style.left = `${left}px`;
    panel.style.top = anchored ? `${rect.bottom + 8}px` : "";
    panel.style.bottom = anchored ? "" : "12px";
    let pointer = panel.querySelector("[data-qa-pointer]");
    if (anchored && !pointer) {
      pointer = document.createElement("span");
      pointer.dataset.qaPointer = "";
      pointer.setAttribute("aria-hidden", "true");
      pointer.style.cssText = "position:absolute;top:-8px;border-left:8px solid transparent;border-right:8px solid transparent;border-bottom:8px solid #222";
      panel.append(pointer);
    }
    if (anchored) pointer.style.left = `${Math.min(box.width - 17, Math.max(1, rect.left + rect.width / 2 - left - 8))}px`;
    else pointer?.remove();
    const placement = anchored ? "anchored" : "corner";
    if (showPlacement !== placement) {
      showPlacement = placement;
      send({ type: "placement", lease, placement });
    }
  };
  const pulse = () => {
    if (!receipt && prepared && visible()) {
      // Send once while awaiting the server's check-specific receipt.
      const { overlay } = prepared;
      send({ type: "ready", binding: fixture.binding, seeded: true, visible: true, overlay: overlay !== false });
      readySent = true;
    } else if (receipt && isCurrent()) {
      send({ type: "alive", receipt });
    }
  };
  let readySent = false;
  const heartbeat = setInterval(() => {
    if (!readySent || receipt) pulse();
    paint();
  }, 750);
  const close = () => {
    if (closed) return;
    closed = true;
    clearInterval(heartbeat);
    window.removeEventListener("pagehide", close);
    window.removeEventListener("resize", paint);
    window.removeEventListener("scroll", paint, true);
    document.removeEventListener("visibilitychange", paint);
    unsubscribe?.();
    remove();
    socket.close();
  };
  window.addEventListener("pagehide", close, { once: true });
  window.addEventListener("resize", paint);
  window.addEventListener("scroll", paint, true);
  document.addEventListener("visibilitychange", paint);
  socket.addEventListener("close", close, { once: true });
  socket.addEventListener("error", close, { once: true });
  socket.addEventListener("message", async ({ data }) => {
    let message;
    try {
      message = JSON.parse(data);
    } catch {
      close();
      return;
    }
    if (message.type === "run" && !running) {
      running = true;
      const identityMatches = Object.keys(fixture.binding).every((key) =>
        message.binding?.[key] === fixture.binding[key]);
      if (!identityMatches) return close();
      try {
        prepared = await prepare(fixture.atlas, fixture.binding);
        if (closed) return;
        if (typeof prepared?.isReady !== "function") return close();
        pulse();
      } catch {
        close();
      }
    } else if (message.type === "readyAccepted" && readySent && !receipt) {
      receipt = message.receipt;
      unsubscribe = observeAction?.((action) => {
        if (fixture.atlas && action !== fixture.atlas.expectedAction) return;
        send({ type: "actionObserved", receipt });
      });
    } else if (message.type === "guide" && receipt) {
      if (lease !== message.lease) remove();
      ({ guide, lease } = message);
      expiresAt = performance.now() + message.ttlMs;
      paint();
    } else if (message.type === "revoke") {
      guide = undefined;
      remove();
    }
  });
  return close;
}

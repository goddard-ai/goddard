// This controller lives outside the sandboxed authored document.
const frame = document.querySelector('iframe');
const stage = document.querySelector('.stage');
const pins = document.querySelector('.pins');
const list = document.querySelector('#threads');
const dialog = document.querySelector('dialog');
const messages = document.querySelector('#messages');
const reply = document.querySelector('textarea');
const status = document.querySelector('#status');
let threads = [];
let screen = config.screens[0];
let selected = null;
let newAnchor = null;
let commentMode = false;
let scale = 1;
let screenRoot = null;
let anchorElements = new Map();
let mockControls = [];
let scheduled = false;
let opener = null;
let pending = null;
let retryCounter = 0;
let editCounter = 0;
let edit = null;
let keyboardGranted = false;
let shortcuts = [];
let shortcutPrefix = [];
let shortcutDepth = 0;
let shortcutTimer;
const drafts = new Map();
const retries = new Map();
const saved = config.viewState;
let restoreThread = saved?.dialog?.thread;
let closedDraft = saved?.closedDraft || null;

if (closedDraft) {
  drafts.set(closedDraft.key, closedDraft.body);
  if (closedDraft.retryKey) retries.set(closedDraft.key, {
    key: closedDraft.retryKey, body: closedDraft.body, draft: closedDraft.key,
  });
}

function draftKey() { return selected || `new:${screen.id}:${newAnchor || ''}`; }

function publishViewState() {
  if (restoreThread) return;
  const attempt = retries.get(draftKey());
  send({ type: 'viewState', state: {
    screen: screen.id,
    commentsOpen: !list.hidden,
    commentMode,
    closedDraft: dialog.open ? null : closedDraft,
    dialog: dialog.open ? {
      thread: selected, anchor: newAnchor, draft: reply.value,
      retryKey: attempt?.body === reply.value ? attempt.key : undefined,
    } : null,
  } });
}

function setCommentMode(active) {
  commentMode = active;
  document.body.classList.toggle('comment-mode', active);
}

function send(action) {
  const body = JSON.stringify({ instance: config.instance, document: config.id, ...action });
  if (window.ipc) window.ipc.postMessage(body);
  else if (window.chrome?.webview) window.chrome.webview.postMessage(body);
}
function button(text, action) {
  const result = document.createElement('button');
  result.type = 'button'; result.textContent = text; result.onclick = action;
  return result;
}
function anchorElement(anchor) {
  return anchor ? anchorElements.get(anchor) : screenRoot;
}
function available(thread) {
  const target = config.screens.find(item => item.id === thread.screen);
  return !!target && (!thread.anchor || target.anchors.some(a => a.id === thread.anchor));
}
function saveDraft() {
  if (!dialog.open) return;
  const key = draftKey();
  const body = reply.value;
  drafts.set(key, body);
  const retry = retries.get(key);
  closedDraft = body ? { key, body, retryKey: retry?.body === body ? retry.key : undefined } : null;
}
function positionDialog(source) {
  if (!source?.isConnected) return;
  const rect = source.getBoundingClientRect();
  dialog.style.margin = '0';
  dialog.style.left = `${Math.max(12, Math.min(innerWidth - dialog.offsetWidth - 12, rect.left))}px`;
  dialog.style.top = `${Math.max(12, Math.min(innerHeight - dialog.offsetHeight - 12, rect.bottom + 6))}px`;
}
function showCommentDialog(source, restoring) {
  if (!dialog.open) {
    // showModal focuses a descendant even without an explicit focus() call.
    // The host must grant the keyboard before the dialog can focus its input.
    dialog.inert = true;
    dialog.showModal();
    dialog.inert = false;
  }
  positionDialog(source);
  if (!restoring) requestKeyboard();
}
function requestKeyboard() {
  if (edit !== null) return;
  edit = ++editCounter;
  send({ type: 'startEditing', edit });
}
function renderThread(thread) {
  document.querySelector('#thread-title').textContent = thread.label || 'Screen comment';
  messages.replaceChildren();
  if (!available(thread)) messages.append(Object.assign(document.createElement('p'), { textContent: 'Anchor removed', className: 'muted' }));
  for (const message of thread.messages) {
    const item = document.createElement('div'); item.className = 'message';
    const author = document.createElement('div'); author.className = 'author';
    author.textContent = message.authorId === 'user' ? 'You' : message.authorLabel;
    item.append(author, document.createTextNode(message.body)); messages.append(item);
  }
  const resolve = document.querySelector('#resolve');
  resolve.hidden = false; resolve.textContent = thread.resolved ? 'Reopen' : 'Resolve';
  document.querySelector('#stage').hidden = false;
}
function openThread(thread, source, restoring = false) {
  if (pending && !pending.failed) { status.textContent = 'Saving comment…'; return; }
  saveDraft(); selected = thread.id; newAnchor = null; opener = source;
  renderThread(thread);
  reply.value = drafts.get(selected) || '';
  showCommentDialog(source, restoring);
  publishViewState();
  send({ type: 'read', thread: thread.id, message: thread.messages.at(-1)?.id });
}
function openNew(anchor, source, restoring = false) {
  if (pending && !pending.failed) { status.textContent = 'Saving comment…'; return; }
  saveDraft(); selected = null; newAnchor = anchor; opener = source;
  const label = screen.anchors.find(a => a.id === anchor)?.label || screen.name;
  document.querySelector('#thread-title').textContent = label;
  messages.replaceChildren(); reply.value = drafts.get(`new:${screen.id}:${anchor || ''}`) || '';
  document.querySelector('#resolve').hidden = true;
  document.querySelector('#stage').hidden = true;
  showCommentDialog(source, restoring);
  publishViewState();
}
function close(notifyHost = true) {
  saveDraft(); dialog.close(); publishViewState();
  const previous = edit;
  edit = null;
  keyboardGranted = false;
  shortcuts = [];
  resetShortcut();
  if (notifyHost && previous !== null) send({ type: 'stopEditing', edit: previous });
}
function draw() {
  scheduled = false;
  if (!frame.contentDocument?.body) return;
  const viewport = document.querySelector('.viewport');
  scale = Math.min(1, Math.max(1, viewport.clientWidth - 32) / screen.width);
  frame.style.width = `${screen.width}px`; frame.style.height = `${screen.height}px`;
  frame.style.transform = `scale(${scale})`;
  stage.style.width = `${screen.width * scale}px`; stage.style.height = `${screen.height * scale}px`;
  pins.replaceChildren();
  const groups = new Map();
  for (const thread of threads.filter(t => !t.resolved && t.screen === screen.id)) {
    const element = anchorElement(thread.anchor);
    if (!element || !element.getClientRects().length) continue;
    const rect = element.getBoundingClientRect();
    if (rect.bottom <= 0 || rect.right <= 0 || rect.top >= screen.height || rect.left >= screen.width) continue;
    const x = Math.max(0, Math.min(screen.width * scale - 28, rect.right * scale - 14));
    const y = Math.max(0, Math.min(screen.height * scale - 28, rect.top * scale));
    const key = `${Math.round(x / 28)}:${Math.round(y / 28)}`;
    if (!groups.has(key)) groups.set(key, { x, y, threads: [] });
    groups.get(key).threads.push(thread);
  }
  for (const group of groups.values()) {
    const dot = button('', () => {
      if (group.threads.length === 1) openThread(group.threads[0], dot);
      else { list.hidden = false; publishViewState(); schedule(); }
    });
    dot.className = 'pin' + (group.threads.some(t => t.unread) ? ' unread' : '');
    dot.dataset.threadIds = group.threads.map(t => t.id).join(' ');
    dot.style.left = `${group.x}px`; dot.style.top = `${group.y}px`;
    dot.setAttribute('aria-label', group.threads.length === 1 ? `Comment: ${group.threads[0].label}${group.threads[0].unread ? ', unread' : ''}` : `${group.threads.length} comments here`);
    pins.append(dot);
  }
  if (dialog.open) {
    if (selected && opener?.classList.contains('pin')) {
      opener = Array.from(pins.children).find(pin => pin.dataset.threadIds.split(' ').includes(selected));
    }
    positionDialog(opener);
  }
}
function schedule() { if (!scheduled) { scheduled = true; requestAnimationFrame(draw); } }
function chooseScreen(id) {
  screen = config.screens.find(item => item.id === id) || config.screens[0];
  if (!frame.contentDocument?.body) return;
  for (const node of frame.contentDocument.querySelectorAll('[data-wireframe-screen]')) {
    node.style.setProperty('display', node.dataset.wireframeScreen === screen.id ? '' : 'none', 'important');
    if (node.dataset.wireframeScreen === screen.id) {
      node.style.width = `${screen.width}px`; node.style.height = `${screen.height}px`;
      screenRoot = node;
    }
  }
  // Authored scripts cannot mutate the DOM. Cache element references once
  // per screen selection; scroll/resize only reads the active anchors' bounds.
  anchorElements = new Map(Array.from(screenRoot.querySelectorAll('[data-wireframe-id]')).map(node => [node.dataset.wireframeId, node]));
  if (screenRoot.dataset.wireframeId) anchorElements.set(screenRoot.dataset.wireframeId, screenRoot);
  schedule();
}
function selectThread(thread, source) {
  if (pending && !pending.failed) return;
  if (dialog.open) close();
  chooseScreen(thread.screen);
  openThread(thread, source);
}
function renderList() {
  list.replaceChildren();
  for (const [index, thread] of threads.entries()) {
    const text = `${thread.unread ? 'Unread · ' : ''}${thread.resolved ? 'Resolved · ' : ''}${!available(thread) ? 'Anchor removed · ' : ''}${thread.label || 'Screen comment'}`;
    const item = button(text, () => {
      selectThread(thread, item);
    });
    item.dataset.threadIndex = index; list.append(item);
  }
  if (restoreThread) {
    const thread = threads.find(item => item.id === restoreThread);
    restoreThread = null;
    if (thread) {
      drafts.set(thread.id, saved.dialog.draft);
      if (saved.dialog.retryKey) retries.set(thread.id, { key: saved.dialog.retryKey, body: saved.dialog.draft, draft: thread.id });
      openThread(thread, list.hidden ? null : list.children[threads.indexOf(thread)], true);
    }
    publishViewState();
  }
  if (!threads.length) list.textContent = 'No comments yet.';
}
window.goddardWireframe = {
  selectScreen(id) {
    if (dialog.open) close();
    restoreThread = null;
    chooseScreen(id);
    publishViewState();
  },
  setCommentMode(active) { setCommentMode(active); publishViewState(); },
  startComment(anchor) {
    restoreThread = null;
    openNew(anchor, null);
  },
  selectThread(id) {
    const thread = threads.find(thread => thread.id === id);
    if (thread) selectThread(thread, null);
  },
  grantKeyboard(id, bindings) {
    if (edit !== id || !dialog.open) return;
    shortcuts = bindings;
    keyboardGranted = true;
    reply.focus();
  },
  revokeKeyboard(id) {
    if (edit === id) close(false);
  },
  setThreads(value, request) {
    threads = value; renderList(); schedule();
    if (request && pending?.key === request) {
      const savedDraft = pending.draft;
      drafts.delete(savedDraft); retries.delete(savedDraft); pending = null; status.textContent = 'Comment saved';
      if (closedDraft?.key === savedDraft) closedDraft = null;
      document.querySelector('#save').disabled = false; reply.readOnly = false;
      if (dialog.open && draftKey() === savedDraft) {
        reply.value = '';
        const current = threads.find(thread => thread.id === selected);
        if (current) renderThread(current); else close();
      }
      publishViewState();
    }
  },
  setError(message) { status.textContent = message; if (pending) pending.failed = true; document.querySelector('#save').disabled = false; reply.readOnly = false; },
  setTheme(variables) {
    for (const [key, value] of Object.entries(variables)) {
      document.documentElement.style.setProperty(key, value);
      frame.contentDocument?.documentElement.style.setProperty(key, value);
    }
  }
};
list.hidden = !saved?.commentsOpen;
setCommentMode(!!saved?.commentMode);
reply.oninput = publishViewState;
document.querySelector('#close').onclick = () => close();
dialog.addEventListener('cancel', event => { event.preventDefault(); close(); });
dialog.addEventListener('click', event => { if (event.target === dialog) { const r = dialog.getBoundingClientRect(); if (event.clientX < r.left || event.clientX > r.right || event.clientY < r.top || event.clientY > r.bottom) close(); } });
document.querySelector('#save').onclick = () => {
  const body = reply.value; if (!body.trim()) { reply.focus(); return; }
  const draft = draftKey();
  pending = retries.get(draft);
  if (!pending || pending.body !== body) pending = { key: `${config.instance}:${Date.now()}:${++retryCounter}`, body, draft };
  retries.set(draft, pending);
  pending.failed = false;
  document.querySelector('#save').disabled = true; reply.readOnly = true; status.textContent = 'Saving comment…';
  publishViewState();
  send({ type: selected ? 'reply' : 'add', thread: selected, screen: screen.id, anchor: newAnchor, body, key: pending.key });
};
document.querySelector('#resolve').onclick = () => {
  const thread = threads.find(t => t.id === selected);
  if (thread) send({ type: 'resolve', thread: selected, resolved: !thread.resolved });
  close();
};
document.querySelector('#stage').onclick = () => {
  if (reply.value.trim()) { status.textContent = 'Save your reply before adding this thread to a message.'; return; }
  send({ type: 'stage', thread: selected }); close();
};
function resetShortcut() {
  clearTimeout(shortcutTimer);
  shortcutPrefix = [];
  shortcutDepth = 0;
}
function matchShortcut(event) {
  const namedKeys = { ' ': 'space', arrowleft: 'left', arrowright: 'right', arrowup: 'up', arrowdown: 'down' };
  const key = event.key.toLowerCase();
  const matches = binding => {
    const stroke = binding[shortcutDepth];
    return stroke?.key === (namedKeys[key] || key)
      && stroke.control === event.ctrlKey && stroke.platform === event.metaKey
      && stroke.shift === event.shiftKey && stroke.alt === event.altKey
      && (!stroke.function || event.getModifierState('Fn'));
  };
  let remaining = (shortcutPrefix.length ? shortcutPrefix : shortcuts).filter(matches);
  if (!remaining.length) {
    resetShortcut();
    remaining = shortcuts.filter(matches);
  }
  return remaining;
}
// GPUI normally handles the shortcut. When the native webview receives the
// key instead, relay only the current Focus Composer binding to the host.
document.addEventListener('keydown', event => {
  if (!keyboardGranted || event.isComposing) return;
  if (['Alt', 'Control', 'Meta', 'Shift'].includes(event.key)) return;
  if (event.key === 'Escape' && !event.ctrlKey && !event.metaKey && !event.altKey && !event.shiftKey) {
    event.preventDefault(); close(); return;
  }
  const remaining = matchShortcut(event);
  if (!remaining.length) return;
  event.preventDefault();
  if (remaining.some(binding => binding.length === shortcutDepth + 1)) {
    send({ type: 'focusComposer', edit });
    resetShortcut();
  } else {
    clearTimeout(shortcutTimer);
    shortcutPrefix = remaining;
    shortcutDepth++;
    shortcutTimer = setTimeout(resetShortcut, 1000);
  }
}, true);
// Pointer interactions in the shell can open a thread, but their default
// focus changes are reserved for controls in an active annotation editor.
document.addEventListener('mousedown', event => {
  if (!keyboardGranted || !dialog.contains(event.target)) event.preventDefault();
}, true);
reply.addEventListener('click', requestKeyboard);
stage.addEventListener('click', event => {
  if (!commentMode || event.target !== stage) return;
  restoreThread = null;
  const rect = frame.getBoundingClientRect();
  // The authored document is pointer-inert. Include its mock controls in
  // this synchronous lookup so a comment can still target a form element.
  for (const control of mockControls) control.removeAttribute('inert');
  const target = frame.contentDocument?.elementFromPoint(
    (event.clientX - rect.left) / scale, (event.clientY - rect.top) / scale,
  )?.closest('[data-wireframe-id]');
  for (const control of mockControls) control.setAttribute('inert', '');
  setCommentMode(false);
  openNew(target?.dataset.wireframeId || null, null);
});
frame.addEventListener('load', () => {
  const doc = frame.contentDocument;
  if (!doc) return;
  const style = doc.createElement('style'); style.textContent = config.base;
  doc.head.prepend(style);
  window.goddardWireframe.setTheme(config.theme);
  mockControls = Array.from(doc.querySelectorAll('input, textarea, button, select, a[href], summary, [contenteditable], [tabindex]'))
    .filter(control => !control.closest('[inert]'));
  for (const control of mockControls) {
    // The design's controls are illustrations. Keep their appearance and
    // layout while removing their ability to claim the keyboard.
    control.setAttribute('inert', '');
  }
  new ResizeObserver(schedule).observe(doc.body);
  chooseScreen(saved?.screen || screen.id);
  if (saved?.screen === screen.id) {
    const composer = saved.dialog;
    if (composer && !composer.thread &&
        (!composer.anchor || screen.anchors.some(anchor => anchor.id === composer.anchor))) {
      const key = `new:${screen.id}:${composer.anchor || ''}`;
      drafts.set(key, composer.draft);
      if (composer.retryKey) retries.set(key, { key: composer.retryKey, body: composer.draft, draft: key });
      openNew(composer.anchor, null, true);
    }
  }
  publishViewState();
  send({ type: 'ready' });
});
new ResizeObserver(schedule).observe(document.querySelector('.viewport'));
window.goddardWireframe.setTheme(config.theme);
frame.srcdoc = config.html;

import { describe, expect, test } from 'bun:test';
import { LandingCanceledError, LandingStore } from './landing';
import type { WakuClient } from './client';
import type { LandingJob, LandingQueueSnapshot, WorkspaceOperation } from './generated';

function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }
class Daemon {
  connected = true;
  landingQueueAvailable = true;
  sequence = 0;
  starts = 0;
  reuseFirst = false;
  queueReply?: ReturnType<typeof deferred<void>>;
  queueError = false;
  startReply?: ReturnType<typeof deferred<void>>;
  snapshot: LandingQueueSnapshot = { epoch: 'epoch', queueId: 'queue', revision: 0, jobs: [] };
  changed?: (queue: string, revision: number) => void;
  connection?: (phase: string) => void;
  cancelReply?: ReturnType<typeof deferred<string>>;
  createOperationId() { return `job-${++this.sequence}`; }
  subscribeLandingQueue(callback: (queue: string, revision: number) => void) { this.changed = callback; return () => {}; }
  subscribeConnectionState(callback: (phase: string) => void) { this.connection = callback; return () => {}; }
  async request({ operation }: { operation: WorkspaceOperation }) {
    let result;
    switch (operation.type) {
      case 'startLanding': {
        this.starts++;
        if (this.reuseFirst && this.snapshot.jobs.length) {
          result = { type: 'landingJob', job: this.snapshot.jobs[0] };
          break;
        }
        const job: LandingJob = { id: operation.id, sequence: this.sequence, queueId: 'queue', taskId: 'task', cwd: '/repo', kind: 'land', base: operation.base, strategy: operation.strategy, state: 'queued', position: 2, result: null };
        this.snapshot.jobs = [...this.snapshot.jobs, job];
        if (this.startReply) await this.startReply.promise;
        result = { type: 'landingJob', job };
        break;
      }
      case 'landingQueue': case 'landingSnapshot':
        result = { type: 'landingQueue', snapshot: { ...structuredClone(this.snapshot), jobs: this.snapshot.jobs.map(job => ({ ...job, result: null })) } };
        if (operation.type === 'landingQueue') {
          if (this.queueError) throw new Error('queue offline');
          if (this.queueReply) await this.queueReply.promise;
        }
        break;
      case 'landingJob': result = { type: 'landingJob', job: this.snapshot.jobs.find(job => job.id === operation.id) ?? null }; break;
      case 'cancelQueuedLanding': {
        const outcome = await this.cancelReply!.promise;
        result = { type: 'landingCanceled', outcome };
        break;
      }
      default: throw new Error(`unexpected ${operation.type}`);
    }
    return { type: 'workspace', result };
  }
  update(state: LandingJob['state'], result: LandingJob['result'] = null) {
    const job = this.snapshot.jobs.at(-1)!;
    this.snapshot = { ...this.snapshot, revision: this.snapshot.revision + 1, jobs: [{ ...job, state, position: state === 'queued' ? 1 : null, result }] };
    this.changed?.('queue', this.snapshot.revision);
  }
}
async function flush() { for (let i = 0; i < 12; i++) await Promise.resolve(); }
function setup() { const daemon = new Daemon(); const store = new LandingStore(daemon as unknown as WakuClient); return { daemon, store }; }

describe('landing projection', () => {
  test('records the origin ID before dispatch, never on attachment', async () => {
    const { daemon, store } = setup();
    const started: string[] = [];
    const record = (id: string) => {
      expect(daemon.starts).toBe(0);
      started.push(id);
    };
    const pending = store.land('task', '/repo', 'main', 'rebase', undefined, record);
    await flush();
    expect(store.land('task', '/repo', 'main', 'rebase', undefined, record)).toBe(pending);
    expect(started).toEqual(['job-1']);
    daemon.update('finished', { type: 'land', outcome: { alreadyLanded: { base: 'main' } } });
    await pending;
  });

  test('only the admitted caller records a landed notice, once, even across duplicate observations', async () => {
    const { daemon, store } = setup();
    daemon.reuseFirst = true;
    const receipts: string[] = [];
    const first = store.land('task', '/repo', 'main', 'rebase', (id, landed) => receipts.push(id + ':' + landed.base));
    const attached = store.land('other-task', '/repo', 'main', 'rebase', () => receipts.push('duplicate'));
    await flush();
    daemon.update('finished', { type: 'land', outcome: { landed: { base: 'main', commits: [], ahead: 1 } } });
    await Promise.all([first, attached]);
    store.retryStatus('task', '/repo');
    await flush();
    expect(receipts).toEqual(['job-1:main']);
  });

  test('reconnect recovers the original receipt even when a newer landing is visible', async () => {
    const { daemon, store } = setup();
    const receipts: string[] = [];
    const started = store.land('task', '/repo', 'dev', 'merge', (id, landed) => receipts.push(id + ':' + landed.base)).catch(error => error);
    await flush();
    daemon.connected = false;
    daemon.connection?.('disconnected');
    expect(await started).toBeInstanceOf(Error);
    const original = daemon.snapshot.jobs[0]!;
    daemon.snapshot = { ...daemon.snapshot, revision: 2, jobs: [
      { ...original, state: 'finished', result: { type: 'land', outcome: { landed: { base: 'dev', commits: [], ahead: 2 } } } },
      { ...original, id: 'newer', sequence: 2, state: 'running' },
    ] };
    daemon.connected = true;
    daemon.connection?.('connected');
    await flush();
    expect(receipts).toEqual(['job-1:dev']);
    expect(store.get('task', '/repo').job?.id).toBe('newer');
    expect(daemon.starts).toBe(1);
  });

  test('an expired job cannot transfer its receipt to another operation', async () => {
    const { daemon, store } = setup();
    const receipts: string[] = [];
    const started = store.land('task', '/repo', 'main', 'rebase', id => receipts.push(id)).catch(error => error);
    await flush();
    daemon.connected = false;
    daemon.connection?.('disconnected');
    await started;
    daemon.snapshot = { ...daemon.snapshot, epoch: 'restarted', jobs: [] };
    daemon.connected = true;
    daemon.connection?.('connected');
    await flush();
    expect(store.get('task', '/repo').phase).toBe('unavailable');
    expect(receipts).toEqual([]);
    expect(daemon.starts).toBe(1);
  });

  test('refresh after confirmed expiry unlocks the checkout without retrying the operation', async () => {
    const { daemon, store } = setup();
    const receipts: string[] = [];
    const started = store.land('task', '/repo', 'dev', 'rebase', id => receipts.push(id)).catch(error => error);
    await flush();
    daemon.connected = false;
    daemon.connection?.('disconnected');
    await started;
    daemon.snapshot = { ...daemon.snapshot, epoch: 'restarted', revision: 0, jobs: [] };
    daemon.connected = true;
    daemon.connection?.('connected');
    await flush();
    expect(store.get('task', '/repo').phase).toBe('unavailable');
    await store.retryStatus('task', '/repo', { inspectCheckout: true });
    await flush();
    expect(store.get('task', '/repo')).toMatchObject({ phase: 'known', job: null, expired: true });
    expect(daemon.starts).toBe(1);
    const fresh = store.land('task', '/repo', 'dev');
    await flush();
    expect(daemon.starts).toBe(2);
    expect(store.get('task', '/repo').expired).toBeFalsy();
    daemon.update('finished', { type: 'land', outcome: { landed: { base: 'dev', commits: [], ahead: 1 } } });
    await fresh;
    expect(receipts).toEqual([]);
  });

  test('expired job recovery must observe the checkout before allowing a fresh landing', async () => {
    const { daemon, store } = setup();
    const receipts: string[] = [];
    const first = store.land('task', '/repo', 'dev', 'rebase', id => receipts.push(id)).catch(error => error);
    await flush();
    const original = daemon.snapshot.jobs[0]!;
    daemon.snapshot = { ...daemon.snapshot, revision: 1, jobs: [] };
    await store.retryStatus('task', '/repo');
    expect(await first).toBeInstanceOf(Error);
    daemon.queueError = true;
    await store.retryStatus('task', '/repo', { inspectCheckout: true });
    expect(store.get('task', '/repo')).toMatchObject({ phase: 'unavailable', error: 'queue offline' });
    daemon.queueError = false;
    daemon.snapshot.jobs = [
      { ...original, id: 'active', sequence: 4, state: 'running' },
      { ...original, id: 'another', sequence: 5, taskId: 'elsewhere', cwd: '/other' },
    ];
    await store.retryStatus('task', '/repo', { inspectCheckout: true });
    expect(store.get('task', '/repo')).toMatchObject({ phase: 'known', job: { id: 'active', state: 'running' } });
    expect(daemon.starts).toBe(1);
    expect(receipts).toEqual([]);
  });

  test('refresh ignores older history but still discovers new completed jobs', async () => {
    const { daemon, store } = setup();
    const first = store.land('task', '/repo', 'dev').catch(error => error);
    await flush();
    const old: LandingJob = { ...daemon.snapshot.jobs[0]!, id: 'prior', sequence: 0, state: 'finished',
      result: { type: 'land', outcome: { alreadyLanded: { base: 'dev' } } } };
    daemon.snapshot = { ...daemon.snapshot, revision: 1, jobs: [old] };
    await store.retryStatus('task', '/repo');
    await first;
    daemon.changed?.('queue', 1);
    await flush();
    expect(store.get('task', '/repo').phase).toBe('unavailable');
    await store.retryStatus('task', '/repo', { inspectCheckout: true });
    const unsubscribe = store.subscribe('task', '/repo', () => {});
    await flush();
    expect(store.get('task', '/repo')).toMatchObject({ job: null, expired: true });
    daemon.snapshot = { ...daemon.snapshot, revision: 2, jobs: [old, { ...old, id: 'new', sequence: 2 }] };
    daemon.changed?.('queue', 2);
    await flush();
    expect(store.get('task', '/repo').job).toMatchObject({ id: 'new', result: old.result });
    expect(daemon.starts).toBe(1);
    unsubscribe();
  });

  test('a delayed empty checkout snapshot cannot unlock after a connection change', async () => {
    const { daemon, store } = setup();
    const first = store.land('task', '/repo', 'dev').catch(error => error);
    await flush();
    daemon.snapshot = { ...daemon.snapshot, revision: 1, jobs: [] };
    await store.retryStatus('task', '/repo');
    await first;
    daemon.queueReply = deferred<void>();
    const refresh = store.retryStatus('task', '/repo', { inspectCheckout: true });
    await flush();
    daemon.connected = false;
    daemon.connection?.('disconnected');
    daemon.connected = true;
    daemon.connection?.('connected');
    daemon.queueReply.resolve();
    await refresh;
    expect(store.get('task', '/repo').phase).toBe('unavailable');
    expect(daemon.starts).toBe(1);
  });

  test('an initial queue read failure clears on explicit successful empty refresh', async () => {
    const { daemon, store } = setup();
    daemon.queueError = true;
    const unsubscribe = store.subscribe('task', '/repo', () => {});
    await flush();
    expect(store.get('task', '/repo').phase).toBe('unavailable');
    daemon.queueError = false;
    await store.retryStatus('task', '/repo', { inspectCheckout: true });
    expect(store.get('task', '/repo')).toEqual({ phase: 'known', job: null, error: null });
    expect(daemon.starts).toBe(0);
    unsubscribe();
  });

  test('a merge retry gets a new job and retains the resolved conflict base', async () => {
    const { daemon, store } = setup();
    const initial = store.land('task', '/repo', null);
    await flush();
    expect(daemon.snapshot.jobs[0]?.strategy).toBe('rebase');
    daemon.update('finished', { type: 'land', outcome: { conflict: { base: 'dev', in_progress: 'rebase', files: [] } } });
    await initial;
    const retry = store.land('task', '/repo', 'dev', 'merge');
    await flush();
    expect(daemon.snapshot.jobs.at(-1)).toMatchObject({ id: 'job-2', base: 'dev', strategy: 'merge' });
    daemon.update('finished', { type: 'land', outcome: { alreadyLanded: { base: 'dev' } } });
    await expect(retry).resolves.toEqual({ alreadyLanded: { base: 'dev' } });
  });

  test('deduplicates starts, survives navigation, and cancellation loses truthfully to execution', async () => {
    const { daemon, store } = setup();
    const unsubscribe = store.subscribe('task', '/repo', () => {});
    const landing = store.land('task', '/repo', 'main');
    expect(store.land('task', '/repo', 'main')).toBe(landing);
    await flush();
    expect(store.get('task', '/repo').job?.position).toBe(2);
    expect(daemon.starts).toBe(1);
    unsubscribe();
    store.subscribe('other-task', '/other', () => {});
    expect(store.get('task', '/repo').job?.state).toBe('queued');
    daemon.cancelReply = deferred<string>();
    const cancel = store.cancel('task', '/repo');
    expect(store.get('task', '/repo').phase).toBe('canceling');
    daemon.update('running');
    daemon.cancelReply.resolve('alreadyRunning');
    await cancel;
    expect(store.get('task', '/repo').job?.state).toBe('running');
    daemon.update('finished', { type: 'land', outcome: { alreadyLanded: { base: 'main' } } });
    await expect(landing).resolves.toEqual({ alreadyLanded: { base: 'main' } });
    expect(daemon.starts).toBe(1);
  });

  test('acknowledged cancellation is neutral, and disconnection never resubmits', async () => {
    const { daemon, store } = setup();
    const landing = store.land('task', '/repo', 'main').catch(error => error);
    await flush();
    daemon.cancelReply = deferred<string>();
    const cancel = store.cancel('task', '/repo');
    expect(store.get('task', '/repo').job?.state).toBe('queued');
    daemon.update('canceled');
    daemon.cancelReply.resolve('canceled');
    await cancel;
    expect(await landing).toBeInstanceOf(LandingCanceledError);
    const next = store.land('task', '/repo', 'main').catch(error => error);
    await flush();
    daemon.connected = false;
    daemon.connection?.('disconnected');
    expect(store.get('task', '/repo').phase).toBe('unavailable');
    expect(await next).toBeInstanceOf(Error);
    daemon.connected = true;
    daemon.connection?.('connected');
    await flush();
    expect(daemon.starts).toBe(2);
    expect(store.get('task', '/repo').job?.state).toBe('queued');
  });
  test('a late admission response cannot regress an already finished job', async () => {
    const { daemon, store } = setup();
    daemon.startReply = deferred<void>();
    const landing = store.land('task', '/repo', 'main');
    daemon.update('finished', { type: 'land', outcome: { alreadyLanded: { base: 'main' } } });
    await expect(landing).resolves.toEqual({ alreadyLanded: { base: 'main' } });
    daemon.startReply.resolve();
    await flush();
    expect(store.get('task', '/repo').job?.state).toBe('finished');
    daemon.connected = false;
    daemon.connection?.('disconnected');
    daemon.snapshot = { ...daemon.snapshot, epoch: 'new-daemon', jobs: [] };
    daemon.connected = true;
    daemon.connection?.('connected');
    await flush();
    expect(store.get('task', '/repo').phase).toBe('unavailable');
    expect(daemon.starts).toBe(1);
  });

  test('one result lookup settles every task attached to the same job', async () => {
    const { daemon, store } = setup();
    daemon.reuseFirst = true;
    const first = store.land('task', '/repo', 'main');
    const second = store.land('other-task', '/repo', 'main');
    await flush();
    expect(store.get('task', '/repo').job?.id).toBe(store.get('other-task', '/repo').job?.id);
    daemon.update('finished', { type: 'land', outcome: { alreadyLanded: { base: 'main' } } });
    const results = await Promise.all([first, second]);
    expect(results).toHaveLength(2);
    expect(results[0]).toEqual(results[1]);
  });

});

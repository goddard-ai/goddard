package storage

import (
	"context"
	"database/sql"
	"encoding/binary"
	"encoding/json"
	"errors"
	"io"
	"net"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/renamecard"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// Uses a real Rust host to verify that a parked question does not occupy the
// shared ingress gate and cannot be replayed as uncertain while still active.
func testStableDeferredIngressAgainstHost(t *testing.T, ctx context.Context, root string, owner *runtimeipc.SharedController, db *sql.DB, sessionID string) {
	t.Helper()
	controller, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer controller.Close()
	session := runtimeipc.SessionRef{SessionID: sessionID, Generation: 1}
	grant, err := controller.IssueGrant(ctx, owner.Grant().Epoch, session, 60000)
	if err != nil {
		t.Fatal(err)
	}
	endpoint, err := runtimeipc.ReadEndpoint(root)
	if err != nil {
		t.Fatal(err)
	}
	agent, err := net.Dial("unix", endpoint.Socket)
	if err != nil {
		t.Fatal(err)
	}
	defer agent.Close()
	call := func(request any) json.RawMessage {
		t.Helper()
		data, err := json.Marshal(request)
		if err != nil {
			t.Fatal(err)
		}
		var size [4]byte
		binary.BigEndian.PutUint32(size[:], uint32(len(data)))
		if _, err = agent.Write(append(size[:], data...)); err != nil {
			t.Fatal(err)
		}
		if _, err = io.ReadFull(agent, size[:]); err != nil {
			t.Fatal(err)
		}
		data = make([]byte, binary.BigEndian.Uint32(size[:]))
		if _, err = io.ReadFull(agent, data); err != nil {
			t.Fatal(err)
		}
		return data
	}
	if reply := call(map[string]any{"namespace": endpoint.Namespace, "auth": map[string]any{"role": "agent", "grant": grant}}); !strings.Contains(string(reply), `"response":"ok"`) {
		t.Fatal("agent authentication failed")
	}
	const task = "10000000-0000-4000-8000-000000000092"
	const askID = "10000000-0000-4000-8000-000000000081"
	const otherID = "10000000-0000-4000-8000-000000000082"
	const cancelledID = "10000000-0000-4000-8000-000000000083"
	const externalID = "10000000-0000-4000-8000-000000000084"
	const recoveredID = "10000000-0000-4000-8000-000000000085"
	const restoredID = "10000000-0000-4000-8000-000000000086"
	const restoredTurn = "10000000-0000-4000-8000-000000000087"
	const restoredCard = "agent-ask-10000000-0000-4000-8000-000000000088"
	const renameOtherID = "10000000-0000-4000-8000-000000000089"
	const renameCancelledID = "10000000-0000-4000-8000-000000000090"
	// Model a daemon replacement after its answer transaction committed but
	// before the host learned the result. The host retains uncertainty.
	if reply := call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": recoveredID, "class": "cli", "subject": map[string]any{"type": "agentAsk"}, "deadlineMs": time.Now().Add(time.Minute).UnixMilli()}}); !strings.Contains(string(reply), `"response":"ingress"`) {
		t.Fatal("recovery ingress failed")
	}
	recoveryService, err := owner.OpenServiceStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer recoveryService.Close()
	forwarded, err := recoveryService.ServiceDrain(ctx, owner.Grant().Epoch, 0)
	if err != nil || len(forwarded) != 1 || forwarded[0].RequestID != recoveredID {
		t.Fatalf("recovery drain: %+v %v", forwarded, err)
	}
	namespace, instance := owner.Identity()
	if claimed, outcome := reserveStableIngress(ctx, db, task, session, forwarded[0], uint64(time.Now().Unix()), func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return nil }, namespace, instance, strconv.FormatUint(owner.Grant().Epoch, 10)); !claimed {
		t.Fatalf("recovery admission: %s", outcome)
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if err = SaveStableLink(ctx, conn, StableLink{SessionID: task, Namespace: namespace, RuntimeSessionID: session.SessionID, RuntimeInstance: instance, Generation: session.Generation, Status: "live"}); err != nil {
		t.Fatal(err)
	}
	conn.Close()
	if _, err = db.ExecContext(ctx, `CREATE TABLE go_stable_ask_cards (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, turn_id TEXT NOT NULL, card_id TEXT NOT NULL UNIQUE, questions_json TEXT NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	if _, err = db.ExecContext(ctx, `INSERT INTO go_stable_ask_cards VALUES (?,?,?,?,?,?,?,?)`, recoveredID, task, instance, session.SessionID, session.Generation, "turn", "card", `[]`); err != nil {
		t.Fatal(err)
	}
	answer := json.RawMessage(`{"outcome":"completed","result":{"type":"agentAskResult","outcome":{"type":"cancelled"}}}`)
	if err = completeStableAgentAsk(ctx, db, task, session, recoveredID, "cli", answer, owner.Grant().Epoch); err != nil {
		t.Fatal(err)
	}
	if _, err = recoveryService.ServiceResult(ctx, owner.Grant().Epoch, recoveredID, ingressOutcome("uncertain", "lost report")); err != nil {
		t.Fatal(err)
	}
	if owner.Grant().Epoch < 2 {
		t.Fatal("fixture needs a replacement controller epoch")
	}
	if reply := call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": restoredID, "class": "cli", "subject": map[string]any{"type": "agentAsk"}, "deadlineMs": time.Now().Add(time.Minute).UnixMilli()}}); !strings.Contains(string(reply), `"response":"ingress"`) {
		t.Fatal("restoration ingress failed")
	}
	restoreForwarded, err := recoveryService.ServiceDrain(ctx, owner.Grant().Epoch, 0)
	if err != nil || len(restoreForwarded) != 1 || restoreForwarded[0].RequestID != restoredID {
		t.Fatalf("restoration drain: %+v %v", restoreForwarded, err)
	}
	if claimed, out := reserveStableIngress(ctx, db, task, session, restoreForwarded[0], uint64(time.Now().Unix()), func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return nil }, namespace, instance, strconv.FormatUint(owner.Grant().Epoch-1, 10)); !claimed {
		t.Fatalf("restore admission: %s", out)
	}
	if _, err := db.ExecContext(ctx, `INSERT INTO go_stable_ask_cards VALUES (?,?,?,?,?,?,?,?)`, restoredID, task, instance, session.SessionID, session.Generation, restoredTurn, restoredCard, `[{"question":"restore"}]`); err != nil {
		t.Fatal(err)
	}
	started := make(chan struct{}, 1)
	other := make(chan struct{}, 1)
	cancelStarted := make(chan struct{}, 1)
	renameCancelStarted := make(chan struct{}, 1)
	externalStarted := make(chan struct{}, 1)
	externalStopped := make(chan struct{}, 1)
	releaseAsk := make(chan struct{})
	var releaseOnce sync.Once
	defer releaseOnce.Do(func() { close(releaseAsk) })
	var askCalls, otherCalls, cancelCalls, renameCancelCalls, externalCalls, restoreCalls atomic.Int32
	route := func(_ context.Context, request runtimeipc.ForwardedRequest, _ bool) (string, runtimeipc.SessionRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, func()) {
		return task, session, func(ctx context.Context, delivered runtimeipc.ForwardedRequest) json.RawMessage {
			if delivered.RequestID == restoredID {
				restoreCalls.Add(1)
				observed := runtimeipc.IngressRecoveryFromContext(ctx)
				card, err := takeoverPreparedAgentAsk(ctx, db, task, namespace, instance, restoredTurn, observed, owner.Grant().Epoch, uint64(time.Now().UnixMilli()))
				if err != nil || card == nil || card.card != restoredCard {
					return ingressOutcome("failed", "takeover failed")
				}
				return json.RawMessage(`{"outcome":"completed","result":{"type":"agentAskResult","outcome":{"type":"cancelled"}}}`)
			}
			if delivered.RequestID == externalID {
				externalCalls.Add(1)
				externalStarted <- struct{}{}
				<-ctx.Done()
				externalStopped <- struct{}{}
				return ingressOutcome("uncertain", "host settled the request")
			}
			if delivered.RequestID == cancelledID || delivered.RequestID == renameCancelledID {
				if delivered.RequestID == cancelledID {
					cancelCalls.Add(1)
					cancelStarted <- struct{}{}
				} else {
					renameCancelCalls.Add(1)
					renameCancelStarted <- struct{}{}
				}
				<-ctx.Done()
				return ingressOutcome("uncertain", "worker was cancelled")
			}
			if delivered.RequestID == askID {
				askCalls.Add(1)
				if !delivered.DeferredExecution {
					return ingressOutcome("failed", "question was not deferred")
				}
				started <- struct{}{}
				select {
				case <-releaseAsk:
				case <-ctx.Done():
					return ingressOutcome("uncertain", "cancelled")
				}
				return json.RawMessage(`{"outcome":"completed","result":{"answer":"yes"}}`)
			}
			otherCalls.Add(1)
			other <- struct{}{}
			return json.RawMessage(`{"outcome":"completed","result":{"other":true}}`)
		}, func() {}
	}
	// A changed admission or redacted card must never authorize replay.
	for _, mutation := range []struct{ set, restore string }{
		{`UPDATE go_stable_ask_admissions SET grant_id='foreign' WHERE request_id='` + recoveredID + `'`, `UPDATE go_stable_ask_admissions SET grant_id='` + grant.GrantID + `' WHERE request_id='` + recoveredID + `'`},
		{`UPDATE go_stable_ask_cards SET questions_json='null' WHERE request_id='` + recoveredID + `'`, `UPDATE go_stable_ask_cards SET questions_json='[]' WHERE request_id='` + recoveredID + `'`},
	} {
		if _, err = db.ExecContext(ctx, mutation.set); err != nil {
			t.Fatal(err)
		}
		cursor := 0
		if err = recoverCompletedAgentAsks(ctx, owner, recoveryService, db, route, &cursor); err != nil {
			t.Fatal(err)
		}
		if reply := call(map[string]any{"op": "ingressQuery", "requestId": recoveredID}); !strings.Contains(string(reply), `"state":"uncertain"`) {
			t.Fatalf("mismatched evidence was reported: %s", reply)
		}
		if _, err = db.ExecContext(ctx, mutation.restore); err != nil {
			t.Fatal(err)
		}
	}
	loopCtx, stop := context.WithCancel(ctx)
	defer stop()
	done := make(chan error, 1)
	go func() { done <- RunStableIngressService(loopCtx, owner, db, route) }()
	for !strings.Contains(string(call(map[string]any{"op": "ingressQuery", "requestId": recoveredID})), `"state":"completed"`) {
		if ctx.Err() != nil {
			t.Fatal("completed receipt was not reconciled")
		}
		time.Sleep(10 * time.Millisecond)
	}
	for !strings.Contains(string(call(map[string]any{"op": "ingressQuery", "requestId": restoredID})), `"state":"completed"`) {
		if ctx.Err() != nil {
			t.Fatal("prepared question was not restored")
		}
		time.Sleep(10 * time.Millisecond)
	}
	if restoreCalls.Load() != 1 {
		t.Fatalf("restored question executed %d times", restoreCalls.Load())
	}
	if askCalls.Load() != 0 {
		t.Fatal("recovery executed the question again")
	}
	submit := func(id, kind string) {
		reply := call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": id, "class": "cli", "subject": map[string]any{"type": kind}, "deadlineMs": time.Now().Add(time.Minute).UnixMilli()}})
		if !strings.Contains(string(reply), `"response":"ingress"`) {
			t.Fatalf("submit: %s", reply)
		}
	}
	submit(askID, "agentAsk")
	select {
	case <-started:
	case <-ctx.Done():
		t.Fatal("question did not start")
	}
	// A second independent service stream must skip the in-flight reservation.
	second, err := owner.OpenServiceStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer second.Close()
	if err = ServiceStableIngress(ctx, owner, second, db, route, uint64(time.Now().Unix()), 0); err != nil {
		t.Fatal(err)
	}
	submit(otherID, "agentScratch")
	select {
	case <-other:
	case <-ctx.Done():
		t.Fatal("other agent command was blocked")
	}
	query := func(id string) json.RawMessage { return call(map[string]any{"op": "ingressQuery", "requestId": id}) }
	for !strings.Contains(string(query(otherID)), `"state":"completed"`) {
		if ctx.Err() != nil {
			t.Fatal("other command did not complete")
		}
		time.Sleep(10 * time.Millisecond)
	}
	if reply := query(askID); strings.Contains(string(reply), `"state":"uncertain"`) || strings.Contains(string(reply), `"state":"completed"`) {
		t.Fatalf("active ask was prematurely settled: %s", reply)
	}
	if askCalls.Load() != 1 || otherCalls.Load() != 1 {
		t.Fatalf("duplicate execution: ask=%d other=%d", askCalls.Load(), otherCalls.Load())
	}
	releaseOnce.Do(func() { close(releaseAsk) })
	for !strings.Contains(string(query(askID)), `"state":"completed"`) {
		if ctx.Err() != nil {
			t.Fatal("question outcome not reported")
		}
		time.Sleep(10 * time.Millisecond)
	}
	// A rename awaiting approval also leaves the ingress gate free. If another
	// service settles it, the next drain cancels the local waiter.
	submit(externalID, "agentRenameSelf")
	select {
	case <-externalStarted:
	case <-ctx.Done():
		t.Fatal("externally settled rename did not start")
	}
	submit(renameOtherID, "agentScratch")
	select {
	case <-other:
	case <-ctx.Done():
		t.Fatal("rename blocked another agent command")
	}
	if _, err = second.ServiceResult(ctx, owner.Grant().Epoch, externalID, json.RawMessage(`{"outcome":"failed","detail":"settled elsewhere"}`)); err != nil {
		t.Fatal(err)
	}
	select {
	case <-externalStopped:
	case <-ctx.Done():
		t.Fatal("host-withdrawn question stayed active")
	}
	for owner.DeferredIngressActive(externalID) {
		if ctx.Err() != nil {
			t.Fatal("withdrawn worker did not release its slot")
		}
		time.Sleep(10 * time.Millisecond)
	}
	if externalCalls.Load() != 1 {
		t.Fatalf("withdrawn rename executed %d times", externalCalls.Load())
	}

	// Shutdown while both requests are active leaves their receipts uncertain;
	// a later service must not execute either effect again.
	submit(cancelledID, "agentAsk")
	submit(renameCancelledID, "agentRenameSelf")
	select {
	case <-cancelStarted:
	case <-ctx.Done():
		t.Fatal("second question did not start")
	}
	select {
	case <-renameCancelStarted:
	case <-ctx.Done():
		t.Fatal("second rename did not start")
	}
	stop()
	if err = <-done; !errors.Is(err, context.Canceled) {
		t.Fatalf("service stop: %v", err)
	}
	for owner.DeferredIngressActive(cancelledID) || owner.DeferredIngressActive(renameCancelledID) {
		if ctx.Err() != nil {
			t.Fatal("cancelled worker did not release its slot")
		}
		time.Sleep(10 * time.Millisecond)
	}
	retryCtx, stopRetry := context.WithCancel(ctx)
	retryDone := make(chan error, 1)
	go func() { retryDone <- RunStableIngressService(retryCtx, owner, db, route) }()
	for !strings.Contains(string(query(cancelledID)), `"state":"uncertain"`) || !strings.Contains(string(query(renameCancelledID)), `"state":"uncertain"`) {
		if ctx.Err() != nil {
			stopRetry()
			t.Fatal("cancelled receipt was not reconciled as uncertain")
		}
		time.Sleep(10 * time.Millisecond)
	}
	stopRetry()
	if err = <-retryDone; !errors.Is(err, context.Canceled) {
		t.Fatalf("retry stop: %v", err)
	}
	if askCalls.Load() != 1 || cancelCalls.Load() != 1 || renameCancelCalls.Load() != 1 {
		t.Fatalf("request executed more than once: first=%d question=%d rename=%d", askCalls.Load(), cancelCalls.Load(), renameCancelCalls.Load())
	}
}

// Exercises the managed takeover against the actual host's live grant and
// working-turn snapshot, using an isolated database and runtime fixture.
func testManagedPreparedAskTakeover(t *testing.T, ctx context.Context, root string, owner *runtimeipc.SharedController, attachment *ManagedStableAttachment, db *sql.DB, task string, session runtimeipc.SessionRef, turn string) {
	t.Helper()
	if owner.Grant().Epoch < 2 {
		t.Fatal("replacement epoch unavailable")
	}
	controller, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer controller.Close()
	grant, err := controller.IssueGrant(ctx, owner.Grant().Epoch, session, 60000)
	if err != nil {
		t.Fatal(err)
	}
	endpoint, err := runtimeipc.ReadEndpoint(root)
	if err != nil {
		t.Fatal(err)
	}
	agent, err := net.Dial("unix", endpoint.Socket)
	if err != nil {
		t.Fatal(err)
	}
	defer agent.Close()
	call := func(request any) json.RawMessage {
		t.Helper()
		data, err := json.Marshal(request)
		if err != nil {
			t.Fatal(err)
		}
		var size [4]byte
		binary.BigEndian.PutUint32(size[:], uint32(len(data)))
		if _, err = agent.Write(append(size[:], data...)); err != nil {
			t.Fatal(err)
		}
		if _, err = io.ReadFull(agent, size[:]); err != nil {
			t.Fatal(err)
		}
		data = make([]byte, binary.BigEndian.Uint32(size[:]))
		if _, err = io.ReadFull(agent, data); err != nil {
			t.Fatal(err)
		}
		return data
	}
	if reply := call(map[string]any{"namespace": endpoint.Namespace, "auth": map[string]any{"role": "agent", "grant": grant}}); !strings.Contains(string(reply), `"response":"ok"`) {
		t.Fatal("agent auth failed")
	}
	const id = "40000000-0000-4000-8000-000000000081"
	const card = "agent-ask-40000000-0000-4000-8000-000000000082"
	if reply := call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": id, "class": "cli", "subject": map[string]any{"type": "agentAsk"}, "deadlineMs": time.Now().Add(time.Minute).UnixMilli()}}); !strings.Contains(string(reply), `"response":"ingress"`) {
		t.Fatal("agent submission failed")
	}
	service, err := owner.OpenServiceStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer service.Close()
	forwarded, err := service.ServiceDrain(ctx, owner.Grant().Epoch, 0)
	if err != nil || len(forwarded) != 1 || forwarded[0].RequestID != id {
		t.Fatalf("drain: %+v %v", forwarded, err)
	}
	namespace, instance := owner.Identity()
	if claimed, out := reserveStableIngress(ctx, db, task, session, forwarded[0], uint64(time.Now().Unix()), func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return nil }, namespace, instance, strconv.FormatUint(owner.Grant().Epoch-1, 10)); !claimed {
		t.Fatalf("admission: %s", out)
	}
	if _, err = db.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_ask_cards (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, turn_id TEXT NOT NULL, card_id TEXT NOT NULL UNIQUE, questions_json TEXT NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	if _, err = db.ExecContext(ctx, `INSERT INTO go_stable_ask_cards VALUES (?,?,?,?,?,?,?,?)`, id, task, instance, session.SessionID, session.Generation, turn, card, `[{"question":"restore"}]`); err != nil {
		t.Fatal(err)
	}
	observed, err := service.ServiceIngressInspect(ctx, owner.Grant().Epoch, session, id)
	if err != nil || observed == nil {
		t.Fatalf("inspection: %v", err)
	}
	recovered, questions, intent, err := attachment.ClaimPreparedAgentAsk(ctx, turn, observed)
	if err != nil || len(intent) != 0 || recovered != card || string(questions) != `[{"question":"restore"}]` {
		t.Fatalf("managed takeover: %s %s %v", recovered, questions, err)
	}
	var epoch string
	if err = db.QueryRowContext(ctx, `SELECT epoch FROM go_stable_ask_owners WHERE request_id=?`, id).Scan(&epoch); err != nil || epoch != strconv.FormatUint(owner.Grant().Epoch, 10) {
		t.Fatalf("owner epoch: %s %v", epoch, err)
	}
	if _, err = service.ServiceResult(ctx, owner.Grant().Epoch, id, ingressOutcome("failed", "fixture cleanup")); err != nil {
		t.Fatal(err)
	}
	const renameID = "40000000-0000-4000-8000-000000000083"
	const renameCard = "agent-rename-40000000-0000-4000-8000-000000000084"
	const desktopRuntime = "40000000-0000-4000-8000-000000000085"
	if reply := call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": renameID, "class": "cli", "subject": map[string]any{"type": "agentRenameSelf", "title": "new title"}, "deadlineMs": time.Now().Add(time.Minute).UnixMilli()}}); !strings.Contains(string(reply), `"response":"ingress"`) {
		t.Fatal("rename submission failed")
	}
	forwarded, err = service.ServiceDrain(ctx, owner.Grant().Epoch, 0)
	if err != nil || len(forwarded) != 1 || forwarded[0].RequestID != renameID {
		t.Fatalf("rename drain: %+v %v", forwarded, err)
	}
	if claimed, out := reserveStableIngress(ctx, db, task, session, forwarded[0], uint64(time.Now().Unix()), func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return nil }, namespace, instance, strconv.FormatUint(owner.Grant().Epoch-1, 10)); !claimed {
		t.Fatalf("rename admission: %s", out)
	}
	payload, err := renamecard.Encode(renameCard, "new title", "old title")
	if err != nil {
		t.Fatal(err)
	}
	if _, err = db.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_rename_cards (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, card_id TEXT NOT NULL UNIQUE, payload_json TEXT NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	if _, err = db.ExecContext(ctx, `INSERT INTO go_stable_rename_cards VALUES (?,?,?,?,?,?,?)`, renameID, task, instance, session.SessionID, session.Generation, renameCard, string(payload)); err != nil {
		t.Fatal(err)
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	link, err := LoadStableLink(ctx, conn, task)
	if err != nil || link == nil {
		t.Fatalf("rename link: %v", err)
	}
	if err = writeStableDaemonRoute(ctx, conn, *link, desktopRuntime, owner.Grant().Epoch-1, false); err != nil {
		t.Fatal(err)
	}
	if err = writeStableDaemonRoute(ctx, conn, *link, desktopRuntime, owner.Grant().Epoch-1, true); err != nil {
		t.Fatal(err)
	}
	if count, claimErr := claimStableDaemonRouteEpoch(ctx, conn, namespace, instance, owner.Grant().Epoch); claimErr != nil || count != 1 {
		t.Fatalf("rename route claim: %d %v", count, claimErr)
	}
	_ = conn.Close()
	observed, err = service.ServiceIngressInspect(ctx, owner.Grant().Epoch, session, renameID)
	if err != nil || observed == nil {
		t.Fatalf("rename inspection: %v", err)
	}
	unlock, err := attachment.LockAgentAskPublication(ctx)
	if err != nil {
		t.Fatal(err)
	}
	recoveredCard, recoveredPayload, option, applied, err := attachment.ClaimPreparedAgentRename(ctx, desktopRuntime, observed)
	unlock()
	if err != nil || recoveredCard != renameCard || string(recoveredPayload) != string(payload) || option != "" || applied {
		t.Fatalf("managed rename takeover: %s %q %v %v", recoveredCard, option, applied, err)
	}
	if _, err = service.ServiceResult(ctx, owner.Grant().Epoch, renameID, ingressOutcome("failed", "fixture cleanup")); err != nil {
		t.Fatal(err)
	}
}

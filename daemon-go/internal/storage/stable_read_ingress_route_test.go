package storage

import (
	"context"
	"encoding/json"
	"fmt"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestReadIngressRouteCertification(t *testing.T) {
	ctx := context.Background()
	for _, scenario := range []string{"success", "interleaved write", "stale epoch", "failed completion", "failed reservation", "extra reservation write", "extra completion write", "extra marker insertion", "extra marker deletion", "extra route reservation", "extra route completion", "abandoned"} {
		t.Run(scenario, func(t *testing.T) {
			db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
			if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
				t.Fatal(err)
			}
			row := StableLink{SessionID: "10000000-0000-4000-8000-000000000001", Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000002", RuntimeInstance: "10000000-0000-4000-8000-000000000003", Generation: 1, Status: "live"}
			runtime := "10000000-0000-4000-8000-000000000004"
			if err := SaveStableLink(ctx, conn, row); err != nil {
				t.Fatal(err)
			}
			if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, false); err != nil {
				t.Fatal(err)
			}
			if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, true); err != nil {
				t.Fatal(err)
			}
			session := runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: 1}
			request := runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000005", Session: session, Class: "cli", Subject: json.RawMessage(`{"type":"agentReadSession"}`)}
			owner := readIngressOwner{namespace: row.Namespace, instance: row.RuntimeInstance, epoch: 7}
			if scenario == "stale epoch" {
				owner.epoch = 6
			}
			if scenario == "extra reservation write" || scenario == "extra completion write" {
				if _, err := conn.ExecContext(ctx, `CREATE TABLE extra_write(id INTEGER)`); err != nil {
					t.Fatal(err)
				}
				operation := "INSERT"
				if scenario == "extra completion write" {
					operation = "UPDATE"
				}
				if _, err := conn.ExecContext(ctx, `CREATE TRIGGER extra_receipt_write AFTER `+operation+` ON stable_runtime_receipts BEGIN INSERT INTO extra_write VALUES(1); END`); err != nil {
					t.Fatal(err)
				}
			}
			if scenario == "extra marker insertion" || scenario == "extra marker deletion" {
				if _, err := conn.ExecContext(ctx, readIngressFenceSchema); err != nil {
					t.Fatal(err)
				}
				if _, err := conn.ExecContext(ctx, `CREATE TABLE extra_write(id INTEGER)`); err != nil {
					t.Fatal(err)
				}
				operation := "INSERT"
				if scenario == "extra marker deletion" {
					operation = "DELETE"
				}
				if _, err := conn.ExecContext(ctx, `CREATE TRIGGER extra_marker_write AFTER `+operation+` ON go_stable_read_ingress_fences BEGIN INSERT INTO extra_write VALUES(1); END`); err != nil {
					t.Fatal(err)
				}
			}
			if scenario == "extra route reservation" || scenario == "extra route completion" {
				if _, err := conn.ExecContext(ctx, `CREATE TABLE extra_write(id INTEGER)`); err != nil {
					t.Fatal(err)
				}
				pending := "1"
				if scenario == "extra route completion" {
					pending = "0"
				}
				if _, err := conn.ExecContext(ctx, `CREATE TRIGGER extra_route_write AFTER UPDATE ON go_stable_daemon_routes WHEN NEW.state='active' AND NEW.checkpoint_pending=`+pending+` BEGIN INSERT INTO extra_write VALUES(1); END`); err != nil {
					t.Fatal(err)
				}
			}
			if scenario == "failed reservation" {
				if _, err := conn.ExecContext(ctx, `CREATE TRIGGER fail_read_reservation BEFORE UPDATE ON go_stable_daemon_routes WHEN NEW.checkpoint_pending=1 BEGIN SELECT RAISE(ABORT,'failure'); END`); err != nil {
					t.Fatal(err)
				}
			}
			claimed, certified, out := reserveReadIngress(ctx, db, row.SessionID, session, request, 1, owner)
			if scenario == "failed reservation" || scenario == "extra marker insertion" || scenario == "extra route reservation" {
				if claimed || certified {
					t.Fatal("failed reservation accepted")
				}
				got, err := LoadActiveDaemonRoute(ctx, conn, row.SessionID)
				if err != nil || got != runtime {
					t.Fatalf("failed reservation changed route: %q %v", got, err)
				}
				var n int
				if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM stable_runtime_receipts WHERE request_id=?`, request.RequestID).Scan(&n); err != nil || n != 0 {
					t.Fatalf("failed reservation left receipt: %d %v", n, err)
				}
				return
			}
			if !claimed || certified != (scenario != "stale epoch" && scenario != "extra reservation write") {
				t.Fatalf("reserve: claimed %v certified %v outcome %s", claimed, certified, out)
			}
			check := func(want string) {
				t.Helper()
				got, err := LoadActiveDaemonRoute(ctx, conn, row.SessionID)
				if err != nil || got != want {
					t.Fatalf("route %q, want %q: %v", got, want, err)
				}
			}
			check("")
			if scenario == "abandoned" {
				return
			}
			if scenario == "interleaved write" {
				if _, err := conn.ExecContext(ctx, `INSERT INTO stable_runtime_receipts VALUES (?,?,?,?,?,?)`, "10000000-0000-4000-8000-000000000006", row.SessionID, 1, "cli", `{"outcome":"uncertain","detail":"other"}`, 2); err != nil {
					t.Fatal(err)
				}
			}
			if scenario == "stale epoch" || scenario == "extra reservation write" {
				return
			}
			if scenario == "failed completion" {
				if _, err := conn.ExecContext(ctx, `CREATE TRIGGER fail_read_completion BEFORE UPDATE ON stable_runtime_receipts BEGIN SELECT RAISE(ABORT,'failure'); END`); err != nil {
					t.Fatal(err)
				}
			}
			err := completeReadIngress(ctx, db, row.SessionID, session, request, owner, json.RawMessage(`{"outcome":"completed","result":{"ok":true}}`))
			if (err == nil) != (scenario != "failed completion" && scenario != "extra marker deletion" && scenario != "extra route completion") {
				t.Fatalf("complete: %v", err)
			}
			if scenario == "success" {
				check(runtime)
			} else {
				check("")
			}
			var receipt string
			if err = conn.QueryRowContext(ctx, `SELECT outcome FROM stable_runtime_receipts WHERE request_id=?`, request.RequestID).Scan(&receipt); err != nil {
				t.Fatal(err)
			}
			if (scenario == "failed completion" || scenario == "extra marker deletion" || scenario == "extra route completion") && receipt != string(stableIngressPending) {
				t.Fatalf("failed receipt changed: %s", receipt)
			}
		})
	}
}

func TestAbandonedReadRouteEpochClaim(t *testing.T) {
	ctx := context.Background()
	for _, scenario := range []string{"recover", "same epoch", "skipped epoch", "foreign host", "dirty route", "legacy marker", "extra marker", "changed receipt", "trigger failure", "extra trigger write", "task deletion"} {
		t.Run(scenario, func(t *testing.T) {
			db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
			if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
				t.Fatal(err)
			}
			row := StableLink{SessionID: "10000000-0000-4000-8000-000000000001", Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000002", RuntimeInstance: "10000000-0000-4000-8000-000000000003", Generation: 1, Status: "live"}
			runtime := "10000000-0000-4000-8000-000000000004"
			owner := readIngressOwner{namespace: row.Namespace, instance: row.RuntimeInstance, epoch: 7}
			if err := SaveStableLink(ctx, conn, row); err != nil {
				t.Fatal(err)
			}
			if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, false); err != nil {
				t.Fatal(err)
			}
			if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, true); err != nil {
				t.Fatal(err)
			}
			session := runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: 1}
			request := runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000005", Session: session, Class: "cli", Subject: json.RawMessage(`{"type":"agentReadSession"}`)}
			claimed, fenced, out := reserveReadIngress(ctx, db, row.SessionID, session, request, 1, owner)
			if !claimed || !fenced {
				t.Fatalf("reserve: %s", out)
			}
			execSQL := func(q string, args ...any) {
				t.Helper()
				if _, err := conn.ExecContext(ctx, q, args...); err != nil {
					t.Fatal(err)
				}
			}
			epoch := uint64(8)
			instance := row.RuntimeInstance
			switch scenario {
			case "same epoch":
				epoch = 7
			case "skipped epoch":
				epoch = 9
			case "foreign host":
				instance = "10000000-0000-4000-8000-000000000009"
			case "task deletion":
				execSQL(`BEGIN IMMEDIATE`)
				if err := deleteStoredSessionRows(ctx, conn, row.SessionID); err != nil {
					t.Fatal(err)
				}
				execSQL(`COMMIT`)
			case "dirty route":
				execSQL(`UPDATE go_stable_daemon_routes SET state='dirty' WHERE task_id=?`, row.SessionID)
			case "legacy marker":
				execSQL(`UPDATE go_stable_read_ingress_fences SET daemon_runtime_id=''`)
			case "extra marker":
				execSQL(`INSERT INTO go_stable_read_ingress_fences SELECT ?,task_id,namespace,runtime_instance,runtime_session_id,generation,epoch,daemon_runtime_id FROM go_stable_read_ingress_fences`, "10000000-0000-4000-8000-000000000006")
			case "changed receipt":
				execSQL(`UPDATE stable_runtime_receipts SET outcome=? WHERE request_id=?`, `{"outcome":"completed","result":{}}`, request.RequestID)
			case "trigger failure":
				execSQL(`CREATE TRIGGER fail_recovery BEFORE DELETE ON go_stable_read_ingress_fences BEGIN SELECT RAISE(ABORT,'failure'); END`)
			case "extra trigger write":
				execSQL(`CREATE TABLE extra_write(id INTEGER)`)
				execSQL(`CREATE TRIGGER extra_recovery AFTER DELETE ON go_stable_read_ingress_fences BEGIN INSERT INTO extra_write VALUES(1); END`)
			}
			count, err := claimStableDaemonRouteEpoch(ctx, conn, row.Namespace, instance, epoch)
			failure := scenario == "trigger failure" || scenario == "extra trigger write"
			if (err != nil) != failure {
				t.Fatalf("claim %d %v", count, err)
			}
			if scenario == "recover" && count != 1 || scenario != "recover" && count != 0 {
				t.Fatalf("claimed %d", count)
			}
			expected := ""
			if scenario == "recover" {
				expected = runtime
			}
			got, err := LoadDaemonRouteForEpoch(ctx, conn, row.SessionID, row.Namespace, row.RuntimeInstance, 8)
			if err != nil || got != expected {
				t.Fatalf("claimed route %q want %q: %v", got, expected, err)
			}
			var markerCount int
			if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_read_ingress_fences WHERE request_id=?`, request.RequestID).Scan(&markerCount); err != nil {
				t.Fatal(err)
			}
			if (markerCount == 0) != (scenario == "recover" || scenario == "task deletion") {
				t.Fatalf("marker count %d", markerCount)
			}
			if scenario == "recover" {
				var receipt string
				if err = conn.QueryRowContext(ctx, `SELECT outcome FROM stable_runtime_receipts WHERE request_id=?`, request.RequestID).Scan(&receipt); err != nil || receipt != string(stableIngressPending) {
					t.Fatalf("receipt %s %v", receipt, err)
				}
				if err = completeReadIngress(ctx, db, row.SessionID, session, request, owner, json.RawMessage(`{"outcome":"completed","result":{}}`)); err == nil {
					t.Fatal("old owner completed after takeover")
				}
			}
		})
	}
}

func TestAbandonedReadCompletionRacesEpochClaim(t *testing.T) {
	ctx := context.Background()
	for i := 0; i < 12; i++ {
		db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
		if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
			t.Fatal(err)
		}
		row := StableLink{SessionID: "10000000-0000-4000-8000-000000000001", Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000002", RuntimeInstance: "10000000-0000-4000-8000-000000000003", Generation: 1, Status: "live"}
		runtime := "10000000-0000-4000-8000-000000000004"
		owner := readIngressOwner{namespace: row.Namespace, instance: row.RuntimeInstance, epoch: 7}
		if err := SaveStableLink(ctx, conn, row); err != nil {
			t.Fatal(err)
		}
		if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, false); err != nil {
			t.Fatal(err)
		}
		if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, true); err != nil {
			t.Fatal(err)
		}
		session := runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: 1}
		request := runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000005", Session: session, Class: "cli", Subject: json.RawMessage(`{"type":"agentReadSession"}`)}
		claimed, fenced, out := reserveReadIngress(ctx, db, row.SessionID, session, request, 1, owner)
		if !claimed || !fenced {
			t.Fatalf("reserve: %s", out)
		}
		start := make(chan struct{})
		complete := make(chan error, 1)
		claims := make(chan error, 1)
		go func() {
			<-start
			complete <- completeReadIngress(ctx, db, row.SessionID, session, request, owner, json.RawMessage(`{"outcome":"completed","result":{}}`))
		}()
		go func() {
			<-start
			c, err := db.Conn(ctx)
			if err != nil {
				claims <- err
				return
			}
			defer c.Close()
			n, err := claimStableDaemonRouteEpoch(ctx, c, row.Namespace, row.RuntimeInstance, 8)
			if err == nil && n != 1 {
				err = fmt.Errorf("claimed %d routes", n)
			}
			claims <- err
		}()
		close(start)
		completionErr, claimErr := <-complete, <-claims
		if claimErr != nil {
			t.Fatal(claimErr)
		}
		got, err := LoadDaemonRouteForEpoch(ctx, conn, row.SessionID, row.Namespace, row.RuntimeInstance, 8)
		if err != nil || got != runtime {
			t.Fatalf("route %q: %v", got, err)
		}
		var receipt string
		if err = conn.QueryRowContext(ctx, `SELECT outcome FROM stable_runtime_receipts WHERE request_id=?`, request.RequestID).Scan(&receipt); err != nil {
			t.Fatal(err)
		}
		if completionErr == nil && receipt != `{"outcome":"completed","result":{}}` {
			t.Fatalf("completed receipt %q", receipt)
		}
		if completionErr != nil && receipt != string(stableIngressPending) {
			t.Fatalf("abandoned receipt %q", receipt)
		}
	}
}

func TestReadIngressFenceUpgradeLeavesOldMarkerUnqualified(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "10000000-0000-4000-8000-000000000001", Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000002", RuntimeInstance: "10000000-0000-4000-8000-000000000003", Generation: 1, Status: "live"}
	runtime := "10000000-0000-4000-8000-000000000004"
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, false); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, true); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `CREATE TABLE go_stable_read_ingress_fences (request_id TEXT PRIMARY KEY,task_id TEXT NOT NULL,namespace TEXT NOT NULL,runtime_instance TEXT NOT NULL,runtime_session_id TEXT NOT NULL,generation INTEGER NOT NULL,epoch TEXT NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	old := "10000000-0000-4000-8000-000000000006"
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_read_ingress_fences VALUES(?,?,?,?,?,?,?)`, old, "10000000-0000-4000-8000-000000000007", row.Namespace, row.RuntimeInstance, row.RuntimeSessionID, 1, "7"); err != nil {
		t.Fatal(err)
	}
	session := runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: 1}
	request := runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000005", Session: session, Class: "cli", Subject: json.RawMessage(`{"type":"agentReadSession"}`)}
	claimed, fenced, out := reserveReadIngress(ctx, db, row.SessionID, session, request, 1, readIngressOwner{namespace: row.Namespace, instance: row.RuntimeInstance, epoch: 7})
	if !claimed || !fenced {
		t.Fatalf("reserve after upgrade: %s", out)
	}
	for id, want := range map[string]string{old: "", request.RequestID: runtime} {
		var got string
		if err := conn.QueryRowContext(ctx, `SELECT daemon_runtime_id FROM go_stable_read_ingress_fences WHERE request_id=?`, id).Scan(&got); err != nil || got != want {
			t.Fatalf("marker %s runtime %q: %v", id, got, err)
		}
	}
}

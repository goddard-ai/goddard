package boss

import (
	"database/sql"
	"encoding/json"
	"testing"
)

func TestAssistantOriginUsesLatestVisibleHumanPrompt(t *testing.T) {
	ctx := t.Context()
	db, err := sql.Open("sqlite3", ":memory:")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_, err = conn.ExecContext(ctx, `
		CREATE TABLE sessions(id TEXT, boss_managed INTEGER, archived_at INTEGER);
		CREATE TABLE session_details(session_id TEXT, data TEXT);
		CREATE TABLE messages(id TEXT, session_id TEXT, turn_id TEXT, position INTEGER, role TEXT, hidden INTEGER, sent_by_task TEXT);
		INSERT INTO sessions VALUES ('boss',1,NULL);
		INSERT INTO session_details VALUES ('boss','{"turns":[{"id":"old","status":"completed"},{"id":"current","status":"running"}]}');
		INSERT INTO messages VALUES
		('20000000-0000-4000-8000-000000000041','boss','current',0,'user',0,NULL),
		('20000000-0000-4000-8000-000000000042','boss','current',1,'user',0,NULL),
		('hidden','boss','current',2,'user',1,NULL),
		('employee','boss','current',3,'user',0,'other'),
		('reply','boss','current',4,'assistant',0,NULL),
		('previous','boss','old',5,'user',0,NULL);
		BEGIN IMMEDIATE;`)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.ExecContext(ctx, "ROLLBACK")
	state := json.RawMessage(`{"sessionId":"boss"}`)
	employee := json.RawMessage(`{"workGoal":"assistant","supervisorId":"boss","ticket":{"assistantPrompt":"20000000-0000-4000-8000-000000000042"}}`)
	if err := validateAssistantOrigin(ctx, conn, state, employee); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `UPDATE session_details SET data=json_set(data,'$.turns[#-1].status','completed')`); err != nil {
		t.Fatal(err)
	}
	if err := validateAssistantOrigin(ctx, conn, state, employee); err == nil {
		t.Fatal("admitted an Assistant after the originating turn finished")
	}
}

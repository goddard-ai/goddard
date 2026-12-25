package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
)

type stableACPToolState struct {
	Kind  string `json:"kind"`
	Title string `json:"title"`
}
type stableACPState struct {
	Tools    map[string]stableACPToolState `json:"tools"`
	Calls    map[string]map[string]bool    `json:"calls"`
	Finished map[string]bool               `json:"finished"`
}

func cloneStableACPState(in *stableACPState) *stableACPState {
	out := &stableACPState{Tools: map[string]stableACPToolState{}, Calls: map[string]map[string]bool{}, Finished: map[string]bool{}}
	if in == nil {
		return out
	}
	for k, v := range in.Tools {
		out.Tools[k] = v
	}
	for k, values := range in.Calls {
		next := make(map[string]bool, len(values))
		for id, yes := range values {
			next[id] = yes
		}
		out.Calls[k] = next
	}
	for k, v := range in.Finished {
		out.Finished[k] = v
	}
	return out
}
func (s *stableACPState) valid() bool {
	if s == nil || s.Tools == nil || s.Calls == nil || s.Finished == nil {
		return false
	}
	for id, v := range s.Tools {
		if id == "" || v.Title == "" || !oneOf(v.Kind, "tool", "command", "fileChange", "fileRead", "fileSearch", "fileList", "search", "plan", "reasoning") {
			return false
		}
	}
	for parent, children := range s.Calls {
		if parent == "" || children == nil {
			return false
		}
		for id, yes := range children {
			if id == "" || !yes {
				return false
			}
		}
	}
	for parent := range s.Finished {
		if parent == "" {
			return false
		}
	}
	return true
}

const stableACPStateSchema = `CREATE TABLE IF NOT EXISTS go_stable_acp_state (
 task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL,
 generation INTEGER NOT NULL, state_json TEXT NOT NULL,
 PRIMARY KEY(task_id,runtime_instance,runtime_session_id,generation)
)`

func loadStableACPState(ctx context.Context, conn *sql.Conn, row StableLink) (*stableACPState, error) {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_acp_state')`).Scan(&exists); err != nil || !exists {
		return nil, err
	}
	var raw string
	err := conn.QueryRowContext(ctx, `SELECT state_json FROM go_stable_acp_state WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation).Scan(&raw)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	var state stableACPState
	if json.Unmarshal([]byte(raw), &state) != nil || !state.valid() {
		return nil, errors.New("invalid saved ACP parser state")
	}
	return &state, nil
}
func recordStableACPState(ctx context.Context, conn *sql.Conn, row StableLink, state *stableACPState) error {
	if state == nil {
		return nil
	}
	if !state.valid() {
		return errors.New("invalid ACP parser state")
	}
	if _, err := conn.ExecContext(ctx, stableACPStateSchema); err != nil {
		return err
	}
	raw, err := json.Marshal(state)
	if err != nil {
		return err
	}
	_, err = conn.ExecContext(ctx, `INSERT INTO go_stable_acp_state(task_id,runtime_instance,runtime_session_id,generation,state_json) VALUES(?,?,?,?,?) ON CONFLICT(task_id,runtime_instance,runtime_session_id,generation) DO UPDATE SET state_json=excluded.state_json`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, string(raw))
	return err
}

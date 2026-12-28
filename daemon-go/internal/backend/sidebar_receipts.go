package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"reflect"
	"runtime"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type sidebarIntent struct {
	Client     string       `json:"client_id"`
	Generation uint64       `json:"generation"`
	Operation  string       `json:"operation_id"`
	Revision   *uint64      `json:"expected_revision"`
	Expected   *sidebarEdit `json:"expected"`
	Edit       sidebarEdit  `json:"edit"`
}
type sidebarEdit struct {
	Type     string          `json:"type"`
	ID       string          `json:"id"`
	Edit     json.RawMessage `json:"edit,omitempty"`
	Archived *bool           `json:"archived,omitempty"`
	Pinned   *bool           `json:"pinned,omitempty"`
	Dormant  *bool           `json:"dormant,omitempty"`
	task     storage.TaskMetadataEdit
}

type sidebarReceipt struct {
	Intent sidebarIntent   `json:"intent"`
	Result json.RawMessage `json:"result"`
}
type sidebarResult struct {
	Type    string                     `json:"type"`
	Reason  string                     `json:"reason,omitempty"`
	Session map[string]json.RawMessage `json:"session,omitempty"`
	State   json.RawMessage            `json:"state,omitempty"`
}

func (e *sidebarEdit) validate() error {
	var err error
	e.ID, err = wireuuid.Normalize(e.ID)
	if err != nil {
		return err
	}
	switch e.Type {
	case "task":
		e.task, err = storage.DecodeTaskMetadataEdit(e.Edit)
		return err
	case "deliverablePin":
		if e.Pinned != nil {
			return nil
		}
	case "deliverableArchive":
		if e.Archived != nil {
			return nil
		}
	case "deliverableDormant":
		if e.Dormant != nil {
			return nil
		}
	}
	return errors.New("invalid sidebar edit")
}

func (i *sidebarIntent) validate() error {
	const nilID = "00000000-0000-0000-0000-000000000000"
	var err error
	i.Client, err = wireuuid.Normalize(i.Client)
	if err != nil {
		return err
	}
	i.Operation, err = wireuuid.Normalize(i.Operation)
	if err != nil || i.Client == nilID || i.Operation == nilID || i.Generation == 0 {
		return errors.New("invalid sidebar intent identity")
	}
	if i.Expected != nil {
		if err = i.Expected.validate(); err != nil {
			return err
		}
	}
	return i.Edit.validate()
}

func (e sidebarEdit) sameField(other sidebarEdit) bool {
	return e.Type == other.Type && e.ID == other.ID && e.task.Kind() == other.task.Kind()
}

func (i sidebarIntent) equal(other sidebarIntent) bool {
	// Compare decoded edits, independent of JSON field order and omission of nulls.
	i.Edit.Edit = nil
	other.Edit.Edit = nil
	if i.Expected != nil {
		v := *i.Expected
		v.Edit = nil
		i.Expected = &v
	}
	if other.Expected != nil {
		v := *other.Expected
		v.Edit = nil
		other.Expected = &v
	}
	return reflect.DeepEqual(i, other)
}

func blockedSidebar(reason string) sidebarResult {
	return sidebarResult{Type: "blocked", Reason: reason}
}
func sidebarReply(result sidebarResult) (json.RawMessage, error) {
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "sidebarIntent", "result": result}})
}

type sidebarReceipts struct {
	path   string
	rows   []sidebarReceipt
	failed bool
}

func openSidebarReceipts(path string) *sidebarReceipts {
	r := &sidebarReceipts{path: path}
	raw, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return r
	}
	if err != nil || json.Unmarshal(raw, &r.rows) != nil || r.rows == nil {
		r.failed = true
		return r
	}
	for n := range r.rows {
		row := &r.rows[n]
		if row.Intent.validate() != nil {
			r.failed = true
			break
		}
		if len(row.Result) == 0 || bytes.Equal(row.Result, []byte("null")) || string(row.Result) == `"Applied"` {
			continue
		}
		var failure struct {
			Blocked *struct {
				Reason *string `json:"reason"`
			}
		}
		if json.Unmarshal(row.Result, &failure) != nil || failure.Blocked == nil || failure.Blocked.Reason == nil {
			r.failed = true
			break
		}
	}
	return r
}

func (r *sidebarReceipts) save() error {
	dir := filepath.Dir(r.path)
	f, err := os.CreateTemp(dir, ".sidebar-receipts-*")
	if err != nil {
		return err
	}
	defer os.Remove(f.Name())
	err = json.NewEncoder(f).Encode(r.rows)
	if err == nil {
		err = f.Sync()
	}
	if closeErr := f.Close(); err == nil {
		err = closeErr
	}
	if err != nil {
		return err
	}
	if err = os.Rename(f.Name(), r.path); err != nil {
		return err
	}
	if runtime.GOOS == "windows" {
		return nil
	}
	parent, err := os.Open(dir)
	if err != nil {
		return err
	}
	defer parent.Close()
	return parent.Sync()
}

func (b *FixtureMetadataBackend) applySidebar(ctx context.Context, raw json.RawMessage) (json.RawMessage, error) {
	var cmd struct{ Intent sidebarIntent }
	if err := json.Unmarshal(raw, &cmd); err != nil {
		return nil, err
	}
	i := cmd.Intent
	if err := i.validate(); err != nil {
		return nil, err
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.receipts == nil {
		b.receipts = openSidebarReceipts(b.SidebarPath)
	}
	r := b.receipts
	if r.failed {
		return sidebarReply(blockedSidebar("Sidebar synchronization receipts could not be loaded. Repair the receipt file before retrying."))
	}
	var predecessor *sidebarEdit
	index := len(r.rows)
	for n, old := range r.rows {
		if old.Intent.Client != i.Client || !i.Edit.sameField(old.Intent.Edit) {
			continue
		}
		if old.Intent.Generation > i.Generation {
			return sidebarReply(sidebarResult{Type: "superseded"})
		}
		applied := string(old.Result) == `"Applied"`
		if old.Intent.Generation == i.Generation {
			if !old.Intent.equal(i) {
				return nil, errors.New("sidebar intent identity conflict")
			}
			if applied {
				current, err := b.executeSidebar(ctx, i, nil, true)
				if err != nil {
					return nil, err
				}
				return sidebarReply(current)
			}
			var failure struct{ Blocked *struct{ Reason string } }
			if json.Unmarshal(old.Result, &failure) == nil && failure.Blocked != nil {
				return sidebarReply(blockedSidebar(failure.Blocked.Reason))
			}
			return sidebarReply(blockedSidebar("An earlier save was interrupted; refresh and explicitly retry this change."))
		}
		index = n
		if applied {
			predecessor = &old.Intent.Edit
		}
		break
	}
	if index == len(r.rows) {
		if index >= 100000 {
			return nil, errors.New("sidebar receipt capacity exhausted")
		}
		r.rows = append(r.rows, sidebarReceipt{})
	}
	// Persist the high-water mark before applying effects. On either write
	// failure, keep the unresolved generation fenced in memory as well.
	r.rows[index] = sidebarReceipt{Intent: i}
	if err := r.save(); err != nil {
		return nil, err
	}
	result, err := b.executeSidebar(ctx, i, predecessor, false)
	if err != nil {
		result = blockedSidebar("The daemon could not save this change. Refresh its state before retrying.")
	}
	r.rows[index].Result = json.RawMessage(`"Applied"`)
	if result.Type == "blocked" {
		r.rows[index].Result, _ = json.Marshal(map[string]any{"Blocked": map[string]string{"reason": result.Reason}})
	}
	if err := r.save(); err != nil {
		r.rows[index].Result = nil
		return nil, err
	}
	return sidebarReply(result)
}

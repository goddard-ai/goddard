package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"math"
	"os"
	"path/filepath"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ComposerDraftStore shares Rust's independent atomic JSON document. Snapshot
// generations are process-local; keyed edits and snapshots use the same gate.
type ComposerDraftStore struct {
	mu     sync.Mutex
	path   string
	latest uint64
}

func NewComposerDraftStore(dataDir string) *ComposerDraftStore {
	return &ComposerDraftStore{path: filepath.Join(dataDir, "composer-drafts.json")}
}

type draftField struct {
	name, kind          string
	required, omitEmpty bool
	children            []draftField
}

var draftSpanFields = []draftField{{name: "row", kind: "string", required: true}, {name: "index", kind: "uint", required: true}, {name: "start", kind: "uint", required: true}, {name: "end", kind: "uint", required: true}, {name: "text", kind: "string", required: true}, {name: "block_break", kind: "bool", required: true}}
var draftFileFields = []draftField{{name: "path", kind: "string", required: true}, {name: "start", kind: "uint", required: true}, {name: "end", kind: "uint", required: true}, {name: "start_line", kind: "uint", required: true}, {name: "end_line", kind: "uint", required: true}, {name: "source", kind: "string"}, {name: "plan_session", kind: "uuid"}}
var draftHistoryFields = []draftField{{name: "session_id", kind: "uuid", required: true}, {name: "turn", kind: "uint"}, {name: "author", kind: "string"}, {name: "created_at", kind: "uint"}}
var draftAttachmentFields = []draftField{{name: "path", kind: "string", required: true}, {name: "mention", kind: "string", required: true}, {name: "name", kind: "string", required: true}, {name: "is_dir", kind: "bool", required: true}, {name: "is_image", kind: "bool", required: true}, {name: "blob_reference", kind: "string"}, {name: "pasted_text_preview", kind: "string"}, {name: "session_id", kind: "uuid"}}
var draftAnnotationFields = []draftField{{name: "id", kind: "uint", required: true}, {name: "message_id", kind: "uuid", required: true}, {name: "spans", kind: "array", required: true, children: draftSpanFields}, {name: "comment", kind: "string", omitEmpty: true}, {name: "file", kind: "object", children: draftFileFields}, {name: "history", kind: "object", children: draftHistoryFields}}
var draftFields = []draftField{{name: "text", kind: "string", omitEmpty: true}, {name: "attachments", kind: "array", omitEmpty: true, children: draftAttachmentFields}, {name: "annotations", kind: "array", omitEmpty: true, children: draftAnnotationFields}}

// normalizeDraftObject mirrors serde's known-field validation and omission of
// defaults. Unknown fields are ignored, including editor-only inline atoms.
func normalizeDraftObject(raw json.RawMessage, schema []draftField) (map[string]json.RawMessage, error) {
	names := make([]string, 0, len(schema))
	for _, f := range schema {
		names = append(names, f.name)
	}
	fields, err := strictFields(raw, names...)
	if err != nil || !wirejson.ValidSurrogates(raw) {
		return nil, errors.New("invalid composer draft")
	}
	out := make(map[string]json.RawMessage)
	for _, f := range schema {
		value, exists := fields[f.name]
		if !exists {
			if f.required {
				return nil, errors.New("missing composer draft field")
			}
			continue
		}
		if bytes.Equal(bytes.TrimSpace(value), []byte("null")) {
			if f.required || f.omitEmpty {
				return nil, errors.New("null composer draft field")
			}
			continue
		}
		var normalized any
		switch f.kind {
		case "string", "uuid":
			var s *string
			if json.Unmarshal(value, &s) != nil || s == nil {
				return nil, errors.New("invalid composer draft text")
			}
			if f.kind == "uuid" {
				id, e := wireuuid.Normalize(*s)
				if e != nil {
					return nil, errors.New("invalid composer draft identity")
				}
				*s = id
			}
			if f.omitEmpty && *s == "" {
				continue
			}
			normalized = *s
		case "bool":
			var v *bool
			if json.Unmarshal(value, &v) != nil || v == nil {
				return nil, errors.New("invalid composer draft flag")
			}
			normalized = *v
		case "uint":
			var v *uint64
			if json.Unmarshal(value, &v) != nil || v == nil {
				return nil, errors.New("invalid composer draft number")
			}
			normalized = *v
		case "object":
			v, e := normalizeDraftObject(value, f.children)
			if e != nil {
				return nil, e
			}
			normalized = v
		case "array":
			var values []json.RawMessage
			if json.Unmarshal(value, &values) != nil || values == nil {
				return nil, errors.New("invalid composer draft list")
			}
			if f.omitEmpty && len(values) == 0 {
				continue
			}
			items := make([]map[string]json.RawMessage, 0, len(values))
			for _, item := range values {
				v, e := normalizeDraftObject(item, f.children)
				if e != nil {
					return nil, e
				}
				items = append(items, v)
			}
			normalized = items
		default:
			return nil, errors.New("invalid composer draft schema")
		}
		encoded, err := json.Marshal(normalized)
		if err != nil {
			return nil, err
		}
		out[f.name] = encoded
	}
	return out, nil
}

type composerDrafts map[string]map[string]json.RawMessage

func decodeComposerDrafts(raw json.RawMessage) (composerDrafts, error) {
	fields, err := strictFields(raw, "new_sessions", "sessions", "deliverables")
	if err != nil || !wirejson.ValidSurrogates(raw) {
		return nil, errors.New("invalid composer drafts")
	}
	out := make(composerDrafts)
	for _, name := range []string{"new_sessions", "sessions", "deliverables"} {
		value, ok := fields[name]
		if !ok {
			continue
		}
		decoder := json.NewDecoder(bytes.NewReader(value))
		token, err := decoder.Token()
		if err != nil || token != json.Delim('{') {
			return nil, errors.New("invalid composer draft map")
		}
		for decoder.More() {
			token, err = decoder.Token()
			if err != nil {
				return nil, err
			}
			id, ok := token.(string)
			if !ok {
				return nil, errors.New("invalid composer draft identity")
			}
			var draft json.RawMessage
			if err = decoder.Decode(&draft); err != nil {
				return nil, err
			}
			id, err = wireuuid.Normalize(id)
			if err != nil {
				return nil, errors.New("invalid composer draft identity")
			}
			normalized, e := normalizeDraftObject(draft, draftFields)
			if e != nil {
				return nil, e
			}
			encoded, e := json.Marshal(normalized)
			if e != nil {
				return nil, e
			}
			if out[name] == nil {
				out[name] = make(map[string]json.RawMessage)
			}
			out[name][id] = encoded
		}
		if _, err = decoder.Token(); err != nil {
			return nil, err
		}
	}
	return out, nil
}

func (s *ComposerDraftStore) loadLocked() (composerDrafts, error) {
	raw, err := os.ReadFile(s.path)
	if errors.Is(err, os.ErrNotExist) {
		return make(composerDrafts), nil
	}
	if err != nil {
		return nil, err
	}
	return decodeComposerDrafts(raw)
}
func (s *ComposerDraftStore) Load() (json.RawMessage, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	drafts, err := s.loadLocked()
	if err != nil {
		return nil, err
	}
	return json.Marshal(drafts)
}
func (s *ComposerDraftStore) writeLocked(drafts composerDrafts) error {
	data, err := json.MarshalIndent(drafts, "", "  ")
	if err != nil {
		return err
	}
	if err = os.MkdirAll(filepath.Dir(s.path), 0755); err != nil {
		return err
	}
	tmp := s.path + ".tmp"
	if err = os.WriteFile(tmp, data, 0666); err != nil {
		return err
	}
	return os.Rename(tmp, s.path)
}
func (s *ComposerDraftStore) Save(raw json.RawMessage, generation uint64) error {
	drafts, err := decodeComposerDrafts(raw)
	if err != nil {
		return err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if generation < s.latest {
		return nil
	}
	if err = s.writeLocked(drafts); err != nil {
		return err
	}
	s.latest = generation
	return nil
}

type draftChange struct {
	group, id string
	value     json.RawMessage
}

func decodeDraftChanges(raw json.RawMessage) ([]draftChange, error) {
	var items []json.RawMessage
	if json.Unmarshal(raw, &items) != nil || items == nil {
		return nil, errors.New("invalid composer draft changes")
	}
	changes := make([]draftChange, 0, len(items))
	for _, rawItem := range items {
		fields, err := strictFields(rawItem, "target", "draft")
		if err != nil {
			return nil, err
		}
		target, err := strictFields(fields["target"], "type")
		if err != nil {
			return nil, err
		}
		var group, idField string
		switch jsonString(target["type"]) {
		case "newSession":
			group, idField = "new_sessions", "projectId"
		case "session":
			group, idField = "sessions", "sessionId"
		case "deliverable":
			group, idField = "deliverables", "deliverableId"
		default:
			return nil, errors.New("invalid composer draft target")
		}
		target, err = strictFields(fields["target"], "type", idField)
		if err != nil {
			return nil, err
		}
		var id string
		if json.Unmarshal(target[idField], &id) != nil {
			return nil, errors.New("invalid composer draft target identity")
		}
		id, err = wireuuid.Normalize(id)
		if err != nil {
			return nil, err
		}
		var value json.RawMessage
		if rawDraft, ok := fields["draft"]; ok && !bytes.Equal(bytes.TrimSpace(rawDraft), []byte("null")) {
			draft, e := normalizeDraftObject(rawDraft, draftFields)
			if e != nil {
				return nil, e
			}
			if len(draft) != 0 {
				value, e = json.Marshal(draft)
				if e != nil {
					return nil, e
				}
			}
		}
		changes = append(changes, draftChange{group: group, id: id, value: value})
	}
	return changes, nil
}
func (s *ComposerDraftStore) Apply(raw json.RawMessage) error {
	changes, err := decodeDraftChanges(raw)
	if err != nil {
		return err
	}
	if len(changes) == 0 {
		return nil
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	drafts, err := s.loadLocked()
	if err != nil {
		return err
	}
	changed := false
	for _, change := range changes {
		group := drafts[change.group]
		old, exists := group[change.id]
		if change.value == nil {
			if exists {
				delete(group, change.id)
				changed = true
			}
			if len(group) == 0 {
				delete(drafts, change.group)
			}
			continue
		}
		if exists && bytes.Equal(old, change.value) {
			continue
		}
		if group == nil {
			group = make(map[string]json.RawMessage)
			drafts[change.group] = group
		}
		group[change.id] = change.value
		changed = true
	}
	if !changed {
		return nil
	}
	if err = s.writeLocked(drafts); err != nil {
		return err
	}
	if s.latest < math.MaxUint64 {
		s.latest++
	}
	return nil
}

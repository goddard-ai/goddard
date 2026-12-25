// Package boss contains experimental readers for the Rust daemon's Boss store.
package boss

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"sort"
	"strings"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

type collection struct {
	field    string
	payloads []string
	children []collection
}

var collections = []collection{
	{field: "chains", payloads: []string{"request"}, children: []collection{
		{field: "steps", payloads: []string{"definition"}, children: []collection{
			{field: "attempts", payloads: []string{"sealed", "provisionalResult", "terminal"}}, {field: "approvals"},
		}}, {field: "history"},
	}},
	{field: "outcomes", children: []collection{{field: "assignments"}, {field: "handoffs"}, {field: "history"}}},
	{field: "planning", children: []collection{{field: "approvedRevisions", payloads: []string{"content"}}, {field: "items"}, {field: "history"}}},
	{field: "personas", payloads: []string{"markdown"}}, {field: "employees", payloads: []string{"requestFingerprint"}},
	{field: "retiredEmployees", payloads: []string{"requestFingerprint"}}, {field: "deliverables"}, {field: "instructionPins"},
	{field: "completionReports"}, {field: "outbox"}, {field: "waves"}, {field: "waveOutbox"},
}
var counselCollections = []collection{{field: "recommendations"}}

type recordKey struct{ collection, parent, id string }
type record struct {
	key      recordKey
	position int64
	data     string
}
type groupKey struct{ collection, parent string }

type snapshot struct {
	groups   map[groupKey][]record
	rows     map[recordKey]record
	payloads map[string]string
	visited  map[recordKey]bool
}

// ReadSnapshot reconstructs the raw JSON and revision from one consistent
// SQLite snapshot. A nil result means no coordinator exists. This does not
// validate the reconstructed JSON against Rust's BossState type, nor provide
// the mutation, recovery, or scheduling behavior of the Boss service.
func ReadSnapshot(ctx context.Context, db *sql.DB) (json.RawMessage, int64, error) {
	tx, err := db.BeginTx(ctx, &sql.TxOptions{ReadOnly: true})
	if err != nil {
		return nil, 0, err
	}
	defer tx.Rollback()
	result, revision, err := readSnapshot(ctx, tx)
	if err != nil {
		return nil, 0, err
	}
	if err = tx.Commit(); err != nil {
		return nil, 0, err
	}
	return result, revision, nil
}

// ReadSnapshotInTransaction reads Boss state using the caller's existing
// transaction. The caller must hold its reservation through the dependent
// write; this function neither starts nor ends that transaction.
func ReadSnapshotInTransaction(ctx context.Context, conn *sql.Conn) (json.RawMessage, int64, error) {
	if conn == nil {
		return nil, 0, fmt.Errorf("Boss transaction is unavailable")
	}
	return readSnapshot(ctx, conn)
}

type snapshotReader interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
	QueryContext(context.Context, string, ...any) (*sql.Rows, error)
}

func readSnapshot(ctx context.Context, tx snapshotReader) (json.RawMessage, int64, error) {
	var version, revision int64
	var coordinator string
	err := tx.QueryRowContext(ctx, "SELECT schema_version, revision, data FROM boss_coordinator WHERE id=1").Scan(&version, &revision, &coordinator)
	if err == sql.ErrNoRows {
		var count int64
		if err = tx.QueryRowContext(ctx, "SELECT count(*) FROM boss_records").Scan(&count); err != nil {
			return nil, 0, err
		}
		if count != 0 {
			return nil, 0, fmt.Errorf("Boss records exist without a coordinator")
		}
		return nil, 0, nil
	}
	if err != nil {
		return nil, 0, err
	}
	if version != 1 {
		return nil, 0, fmt.Errorf("unsupported Boss database schema %d", version)
	}
	s := snapshot{groups: map[groupKey][]record{}, rows: map[recordKey]record{}, payloads: map[string]string{}, visited: map[recordKey]bool{}}
	rows, err := tx.QueryContext(ctx, "SELECT collection, parent_id, id, position, data FROM boss_records")
	if err != nil {
		return nil, 0, err
	}
	for rows.Next() {
		var r record
		if err = rows.Scan(&r.key.collection, &r.key.parent, &r.key.id, &r.position, &r.data); err != nil {
			rows.Close()
			return nil, 0, err
		}
		s.rows[r.key] = r
		s.groups[groupKey{r.key.collection, r.key.parent}] = append(s.groups[groupKey{r.key.collection, r.key.parent}], r)
	}
	if err = rows.Err(); err != nil {
		rows.Close()
		return nil, 0, err
	}
	if err = rows.Close(); err != nil {
		return nil, 0, err
	}
	rows, err = tx.QueryContext(ctx, "SELECT digest, data FROM boss_payloads")
	if err != nil {
		return nil, 0, err
	}
	for rows.Next() {
		var digest, data string
		if err = rows.Scan(&digest, &data); err != nil {
			rows.Close()
			return nil, 0, err
		}
		s.payloads[digest] = data
	}
	if err = rows.Err(); err != nil {
		rows.Close()
		return nil, 0, err
	}
	if err = rows.Close(); err != nil {
		return nil, 0, err
	}
	value, err := decode(coordinator)
	if err != nil {
		return nil, 0, err
	}
	if err = s.restore(value, "", "", collections); err != nil {
		return nil, 0, err
	}
	if obj, ok := value.(map[string]any); ok {
		if err = s.restore(obj["counsel"], "", "counsel.", counselCollections); err != nil {
			return nil, 0, err
		}
	}
	if len(s.visited) != len(s.rows) {
		return nil, 0, fmt.Errorf("unreachable Boss records")
	}
	output, err := json.Marshal(value)
	if err != nil {
		return nil, 0, err
	}
	return output, revision, nil
}

func decode(data string) (any, error) {
	if !utf8.ValidString(data) || !wirejson.ValidSurrogates([]byte(data)) {
		return nil, fmt.Errorf("invalid Unicode in Boss JSON")
	}
	dec := json.NewDecoder(strings.NewReader(data))
	dec.UseNumber()
	var value any
	if err := dec.Decode(&value); err != nil {
		return nil, err
	}
	var extra any
	if err := dec.Decode(&extra); err != io.EOF {
		if err == nil {
			return nil, fmt.Errorf("trailing JSON")
		}
		return nil, err
	}
	return value, nil
}

// Rust serde_json preserves non-ASCII characters and does not HTML-escape
// strings when encoding the parent path tuple.
func quotePath(s string) string {
	var b strings.Builder
	b.WriteByte('"')
	for _, r := range s {
		switch r {
		case '"':
			b.WriteString(`\"`)
		case '\\':
			b.WriteString(`\\`)
		case '\b':
			b.WriteString(`\b`)
		case '\f':
			b.WriteString(`\f`)
		case '\n':
			b.WriteString(`\n`)
		case '\r':
			b.WriteString(`\r`)
		case '\t':
			b.WriteString(`\t`)
		default:
			if r < 0x20 {
				fmt.Fprintf(&b, `\u%04x`, r)
			} else {
				b.WriteRune(r)
			}
		}
	}
	b.WriteByte('"')
	return b.String()
}
func path(k recordKey) string {
	return "[" + quotePath(k.collection) + "," + quotePath(k.parent) + "," + quotePath(k.id) + "]"
}

func (s *snapshot) restore(value any, parent, prefix string, specs []collection) error {
	obj, ok := value.(map[string]any)
	if !ok {
		return nil
	}
	for _, spec := range specs {
		array, ok := obj[spec.field].([]any)
		if !ok {
			continue
		}
		name := prefix + spec.field
		matching := s.groups[groupKey{name, parent}]
		// Rust's BTreeMap iteration gives deterministic identity order for tied positions.
		sort.Slice(matching, func(i, j int) bool {
			if matching[i].position == matching[j].position {
				return matching[i].key.id < matching[j].key.id
			}
			return matching[i].position < matching[j].position
		})
		for i, r := range matching {
			if r.position != int64(i) {
				return fmt.Errorf("invalid Boss record ordering")
			}
			s.visited[r.key] = true
			row, err := decode(r.data)
			if err != nil {
				return err
			}
			if fields, ok := row.(map[string]any); ok {
				for _, field := range spec.payloads {
					if ref, exists := fields[field]; exists && ref != nil {
						refObj, ok := ref.(map[string]any)
						if !ok {
							return fmt.Errorf("invalid Boss payload reference")
						}
						digest, ok := refObj["payload"].(string)
						if !ok {
							return fmt.Errorf("invalid Boss payload reference")
						}
						data, ok := s.payloads[digest]
						if !ok {
							return fmt.Errorf("missing Boss payload")
						}
						sum := sha256.Sum256([]byte(data))
						if hex.EncodeToString(sum[:]) != digest {
							return fmt.Errorf("Boss payload digest mismatch")
						}
						fields[field], err = decode(data)
						if err != nil {
							return err
						}
					}
				}
			}
			if err = s.restore(row, path(r.key), name+".", spec.children); err != nil {
				return err
			}
			array = append(array, row)
		}
		obj[spec.field] = array
	}
	return nil
}

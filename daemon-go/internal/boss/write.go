package boss

import (
	"bytes"
	"context"
	"crypto/sha256"
	"database/sql"
	"database/sql/driver"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"math"
	"reflect"
	"sort"
	"strconv"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// ErrRevisionConflict indicates that another owner changed the Boss store.
var ErrRevisionConflict = errors.New("Boss storage revision conflict")

type storedRecord struct {
	position  int64
	lifecycle sql.NullString
	data      string
}
type encodedSnapshot struct {
	coordinator string
	rows        map[recordKey]storedRecord
	payloads    map[string]string
}

// jsonValue uses serde_json's unescaped Unicode and sorted object keys. Values
// come from decode, which retains numbers without a float64 round trip.
func jsonValue(value any) (string, error) {
	switch v := value.(type) {
	case nil:
		return "null", nil
	case bool:
		if v {
			return "true", nil
		}
		return "false", nil
	case string:
		return quotePath(v), nil
	case json.Number:
		return string(v), nil
	case []any:
		var b bytes.Buffer
		b.WriteByte('[')
		for i, item := range v {
			if i > 0 {
				b.WriteByte(',')
			}
			data, err := jsonValue(item)
			if err != nil {
				return "", err
			}
			b.WriteString(data)
		}
		b.WriteByte(']')
		return b.String(), nil
	case map[string]any:
		keys := make([]string, 0, len(v))
		for k := range v {
			keys = append(keys, k)
		}
		sort.Strings(keys)
		var b bytes.Buffer
		b.WriteByte('{')
		for i, k := range keys {
			if i > 0 {
				b.WriteByte(',')
			}
			b.WriteString(quotePath(k))
			b.WriteByte(':')
			data, err := jsonValue(v[k])
			if err != nil {
				return "", err
			}
			b.WriteString(data)
		}
		b.WriteByte('}')
		return b.String(), nil
	default:
		return "", fmt.Errorf("unsupported Boss JSON value %T", value)
	}
}

func encodeSnapshot(raw []byte) (*encodedSnapshot, error) {
	value, err := decode(string(raw))
	if err != nil {
		return nil, err
	}
	s := &encodedSnapshot{rows: map[recordKey]storedRecord{}, payloads: map[string]string{}}
	if err = s.extract(value, "", "", collections); err != nil {
		return nil, err
	}
	if obj, ok := value.(map[string]any); ok {
		if err = s.extract(obj["counsel"], "", "counsel.", counselCollections); err != nil {
			return nil, err
		}
	}
	s.coordinator, err = jsonValue(value)
	if err != nil {
		return nil, err
	}
	return s, nil
}
func (s *encodedSnapshot) extract(value any, parent, prefix string, specs []collection) error {
	obj, ok := value.(map[string]any)
	if !ok {
		return nil
	}
	for _, spec := range specs {
		array, ok := obj[spec.field].([]any)
		if !ok {
			continue
		}
		obj[spec.field] = []any{}
		name := prefix + spec.field
		for i, row := range array {
			identity := strconv.Itoa(i)
			fields, _ := row.(map[string]any)
			for _, key := range []string{"id", "sessionId", "eventId"} {
				if v, exists := fields[key]; exists {
					var err error
					identity, err = jsonValue(v)
					if err != nil {
						return err
					}
					break
				}
			}
			k := recordKey{name, parent, identity}
			if _, exists := s.rows[k]; exists {
				return fmt.Errorf("duplicate Boss record identity")
			}
			if err := s.extract(row, path(k), name+".", spec.children); err != nil {
				return err
			}
			for _, field := range spec.payloads {
				if payload, exists := fields[field]; exists && payload != nil {
					data, err := jsonValue(payload)
					if err != nil {
						return err
					}
					sum := sha256.Sum256([]byte(data))
					digest := hex.EncodeToString(sum[:])
					s.payloads[digest] = data
					fields[field] = map[string]any{"payload": digest}
				}
			}
			var lifecycle sql.NullString
			if v, exists := fields["status"]; exists {
				lifecycle.String, lifecycle.Valid = v.(string)
			} else if v, exists := fields["state"]; exists {
				lifecycle.String, lifecycle.Valid = v.(string)
			}
			data, err := jsonValue(row)
			if err != nil {
				return err
			}
			s.rows[k] = storedRecord{position: int64(i), lifecycle: lifecycle, data: data}
		}
	}
	return nil
}

func sameJSON(left, right string) bool {
	a, err := decode(left)
	if err != nil {
		return false
	}
	b, err := decode(right)
	return err == nil && reflect.DeepEqual(a, b)
}

func sameRecord(a, b storedRecord) bool {
	return a.position == b.position && a.lifecycle == b.lifecycle && sameJSON(a.data, b.data)
}

// Preserve Rust payload bytes when only object key order differs. Their digest
// is part of the record, so rehashing an equivalent value would rewrite both.
func (s *encodedSnapshot) reusePayloads(old map[string]string) error {
	byValue := map[string]string{}
	keys := make([]string, 0, len(old))
	for key := range old {
		keys = append(keys, key)
	}
	sort.Strings(keys)
	for _, key := range keys {
		data := old[key]
		sum := sha256.Sum256([]byte(data))
		if hex.EncodeToString(sum[:]) != key {
			continue
		}
		value, err := decode(data)
		if err != nil {
			continue
		}
		canonical, err := jsonValue(value)
		if err != nil {
			return err
		}
		if _, exists := byValue[canonical]; !exists {
			byValue[canonical] = key
		}
	}
	aliases := map[string]string{}
	for digest, data := range s.payloads {
		if oldDigest, ok := byValue[data]; ok && oldDigest != digest {
			aliases[digest] = oldDigest
			delete(s.payloads, digest)
			s.payloads[oldDigest] = old[oldDigest]
		}
	}
	if len(aliases) == 0 {
		return nil
	}
	fieldsByCollection := map[string][]string{}
	var collect func(string, []collection)
	collect = func(prefix string, specs []collection) {
		for _, spec := range specs {
			name := prefix + spec.field
			fieldsByCollection[name] = spec.payloads
			collect(name+".", spec.children)
		}
	}
	collect("", collections)
	collect("counsel.", counselCollections)
	for key, row := range s.rows {
		fields := fieldsByCollection[key.collection]
		if len(fields) == 0 {
			continue
		}
		value, err := decode(row.data)
		if err != nil {
			return err
		}
		obj, ok := value.(map[string]any)
		if !ok {
			continue
		}
		changed := false
		for _, field := range fields {
			ref, ok := obj[field].(map[string]any)
			if !ok {
				continue
			}
			digest, ok := ref["payload"].(string)
			if !ok {
				continue
			}
			if replacement, ok := aliases[digest]; ok {
				ref["payload"] = replacement
				changed = true
			}
		}
		if changed {
			row.data, err = jsonValue(value)
			if err != nil {
				return err
			}
			s.rows[key] = row
		}
	}
	return nil
}

// SaveSnapshot writes raw reconstructed JSON using the Rust Boss schema. The
// expected revision must come from a prior validated load (nil means absent).
// The caller owns the data-directory lock, durability configuration and full
// BossState validation. This experimental API does not implement the Boss
// service. For atomic session changes use SaveSnapshotWithSession.
func SaveSnapshot(ctx context.Context, db *sql.DB, expected *int64, raw json.RawMessage) (int64, error) {
	return saveSnapshot(ctx, db, expected, raw, nil)
}

// SessionWrite writes a prepared session batch on the supplied connection.
// It must execute only SQL for that batch, return every failure, and never
// change transaction or connection settings. It must not retain the connection.
type SessionWrite func(context.Context, *sql.Conn) error

// SaveSnapshotWithSession commits the Boss snapshot and session batch in the
// same FULL-synchronous immediate transaction. The callback is invoked once
// even when the Boss snapshot is unchanged. The caller must prepare the batch
// before calling, keep its live state locked until the commit succeeds, and
// publish or clear dirty state only after success. As with SaveSnapshot, full
// BossState validation and the data-directory lock remain the caller's job.
func SaveSnapshotWithSession(ctx context.Context, db *sql.DB, expected *int64, raw json.RawMessage, session SessionWrite) (int64, error) {
	if session == nil {
		return 0, errors.New("session write is required")
	}
	return saveSnapshot(ctx, db, expected, raw, session)
}

func saveSnapshot(ctx context.Context, db *sql.DB, expected *int64, raw json.RawMessage, session SessionWrite) (int64, error) {
	next, err := encodeSnapshot(raw)
	if err != nil {
		return 0, err
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return 0, err
	}
	defer conn.Close()
	if session != nil {
		var previousSync int
		if err = conn.QueryRowContext(ctx, "PRAGMA synchronous").Scan(&previousSync); err != nil {
			return 0, err
		}
		if _, err = conn.ExecContext(ctx, "PRAGMA synchronous=FULL"); err != nil {
			return 0, err
		}
		defer func() {
			if _, restoreErr := conn.ExecContext(context.Background(), fmt.Sprintf("PRAGMA synchronous=%d", previousSync)); restoreErr != nil {
				log.Printf("could not restore SQLite synchronous policy after shared Boss commit: %v", restoreErr)
				_ = conn.Raw(func(any) error { return driver.ErrBadConn })
			}
		}()
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return 0, err
	}
	committed := false
	defer func() {
		if !committed {
			_, _ = conn.ExecContext(context.Background(), "ROLLBACK")
		}
	}()
	revision, err := saveSnapshotUnderTransaction(ctx, conn, expected, next, session, false)
	if err != nil {
		return 0, err
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return 0, err
	}
	committed = true
	return revision, nil
}

// saveSnapshotUnderTransaction never commits or rolls back. The caller owns an
// immediate transaction and must roll it back after any error.
func saveSnapshotUnderTransaction(ctx context.Context, conn *sql.Conn, expected *int64, next *encodedSnapshot, session SessionWrite, certifyWrites bool) (int64, error) {
	var revision, version int64
	var coordinator string
	err := conn.QueryRowContext(ctx, "SELECT schema_version,revision,data FROM boss_coordinator WHERE id=1").Scan(&version, &revision, &coordinator)
	exists := err == nil
	if err != nil && err != sql.ErrNoRows {
		return 0, err
	}
	if exists != (expected != nil) || (exists && revision != *expected) {
		return 0, ErrRevisionConflict
	}
	if exists && version != 1 {
		return 0, fmt.Errorf("unsupported Boss database schema %d", version)
	}
	old := &encodedSnapshot{coordinator: coordinator, rows: map[recordKey]storedRecord{}, payloads: map[string]string{}}
	rows, err := conn.QueryContext(ctx, "SELECT collection,parent_id,id,position,lifecycle,data FROM boss_records")
	if err != nil {
		return 0, err
	}
	for rows.Next() {
		var k recordKey
		var r storedRecord
		if err = rows.Scan(&k.collection, &k.parent, &k.id, &r.position, &r.lifecycle, &r.data); err != nil {
			rows.Close()
			return 0, err
		}
		old.rows[k] = r
	}
	if err = rows.Err(); err != nil {
		rows.Close()
		return 0, err
	}
	if err = rows.Close(); err != nil {
		return 0, err
	}
	if !exists && len(old.rows) > 0 {
		return 0, fmt.Errorf("Boss records exist without a coordinator")
	}
	rows, err = conn.QueryContext(ctx, "SELECT digest,data FROM boss_payloads")
	if err != nil {
		return 0, err
	}
	for rows.Next() {
		var key, data string
		if err = rows.Scan(&key, &data); err != nil {
			rows.Close()
			return 0, err
		}
		old.payloads[key] = data
	}
	if err = rows.Err(); err != nil {
		rows.Close()
		return 0, err
	}
	if err = rows.Close(); err != nil {
		return 0, err
	}
	if err = next.reusePayloads(old.payloads); err != nil {
		return 0, err
	}
	// Validate reachability, ordering and payloads in the current store before
	// replacing anything, even if the caller used a stale or fabricated state.
	if exists {
		value, e := decode(old.coordinator)
		if e != nil {
			return 0, e
		}
		check := snapshot{groups: map[groupKey][]record{}, rows: map[recordKey]record{}, payloads: old.payloads, visited: map[recordKey]bool{}}
		for k, r := range old.rows {
			item := record{key: k, position: r.position, data: r.data}
			check.rows[k] = item
			g := groupKey{k.collection, k.parent}
			check.groups[g] = append(check.groups[g], item)
		}
		if e = check.restore(value, "", "", collections); e != nil {
			return 0, e
		}
		if obj, ok := value.(map[string]any); ok {
			if e = check.restore(obj["counsel"], "", "counsel.", counselCollections); e != nil {
				return 0, e
			}
		}
		if len(check.visited) != len(check.rows) {
			return 0, fmt.Errorf("unreachable Boss records")
		}
	}
	changed := !exists || !sameJSON(old.coordinator, next.coordinator) || len(old.rows) != len(next.rows) || len(old.payloads) != len(next.payloads)
	for k, r := range next.rows {
		if prev, ok := old.rows[k]; !ok || !sameRecord(prev, r) {
			changed = true
		}
	}
	for k, data := range next.payloads {
		if prev, ok := old.payloads[k]; ok {
			if prev != data {
				return 0, fmt.Errorf("Boss payload digest mismatch")
			}
		} else {
			changed = true
		}
	}
	if session != nil {
		if err = session(ctx, conn); err != nil {
			return 0, err
		}
	}
	if !changed {
		return revision, nil
	}
	if exists && revision == math.MaxInt64 {
		return 0, fmt.Errorf("Boss storage revision exhausted")
	}
	newRevision := revision + 1
	if !exists {
		newRevision = 1
	}
	// The experimental admission path certifies the expected global route
	// invalidation along with each Boss write. Errors require a rollback.
	write := func(query string, args ...any) error {
		if certifyWrites {
			return storage.CertifyBossSnapshotWrite(ctx, conn, query, args...)
		}
		_, err := conn.ExecContext(ctx, query, args...)
		return err
	}
	for digest, data := range next.payloads {
		if _, ok := old.payloads[digest]; !ok {
			if err = write("INSERT OR IGNORE INTO boss_payloads(digest,data) VALUES(?,?)", digest, data); err != nil {
				return 0, err
			}
		}
	}
	for k, r := range next.rows {
		if prev, ok := old.rows[k]; !ok || !sameRecord(prev, r) {
			if err = write("INSERT INTO boss_records(collection,parent_id,id,position,lifecycle,data) VALUES(?,?,?,?,?,?) ON CONFLICT(collection,parent_id,id) DO UPDATE SET position=excluded.position,lifecycle=excluded.lifecycle,data=excluded.data", k.collection, k.parent, k.id, r.position, r.lifecycle, r.data); err != nil {
				return 0, err
			}
		}
	}
	for k := range old.rows {
		if _, ok := next.rows[k]; !ok {
			if err = write("DELETE FROM boss_records WHERE collection=? AND parent_id=? AND id=?", k.collection, k.parent, k.id); err != nil {
				return 0, err
			}
		}
	}
	for digest := range old.payloads {
		if _, ok := next.payloads[digest]; exists && !ok {
			if err = write("DELETE FROM boss_payloads WHERE digest=?", digest); err != nil {
				return 0, err
			}
		}
	}
	if exists && sameJSON(old.coordinator, next.coordinator) {
		next.coordinator = old.coordinator
	}
	if err = write("INSERT INTO boss_coordinator(id,schema_version,revision,data) VALUES(1,1,?,?) ON CONFLICT(id) DO UPDATE SET schema_version=1,revision=excluded.revision,data=excluded.data", newRevision, next.coordinator); err != nil {
		return 0, err
	}
	return newRevision, nil
}

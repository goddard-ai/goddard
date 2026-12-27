package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type WireframeDocument struct {
	Task, ID, Path, Revision, Actor string
	PreviousGone                    func(string) bool
	Label                           func(string, *string) (string, error)
}
type WireframeOperation struct {
	Type     string  `json:"type"`
	Screen   string  `json:"screen,omitempty"`
	Anchor   *string `json:"anchor"`
	Thread   string  `json:"thread,omitempty"`
	Body     string  `json:"body"`
	Key      string  `json:"key"`
	Message  string  `json:"message,omitempty"`
	Offset   uint32  `json:"offset,omitempty"`
	Resolved *bool   `json:"resolved,omitempty"`
}
type wireframeMessage struct {
	ID      string `json:"id"`
	Author  string `json:"authorId"`
	Label   string `json:"authorLabel"`
	Body    string `json:"body"`
	Created uint64 `json:"createdAt"`
}
type wireframeThread struct {
	ID       string             `json:"id"`
	Screen   string             `json:"screen"`
	Anchor   *string            `json:"anchor"`
	Label    string             `json:"label"`
	Revision string             `json:"revision"`
	Resolved bool               `json:"resolved"`
	Messages []wireframeMessage `json:"messages"`
	Unread   bool               `json:"unread"`
}
type wireframeDiscussion struct {
	Threads   []wireframeThread         `json:"threads"`
	Seen      map[string]map[string]int `json:"seen"`
	Mutations map[string]string         `json:"mutations"`
}
type WireframePage struct {
	Document string            `json:"document"`
	Path     string            `json:"path"`
	Revision string            `json:"revision"`
	Threads  []wireframeThread `json:"threads"`
	Next     *uint32           `json:"nextOffset"`
}

// The Rust store uses the exact serialized enum as its retry fingerprint.
// Preserve variant field order, including null anchors on screen comments.
func (op WireframeOperation) fingerprint() (string, error) {
	if op.Type == "add" {
		return serdeText(struct {
			Type   string  `json:"type"`
			Screen string  `json:"screen"`
			Anchor *string `json:"anchor"`
			Body   string  `json:"body"`
			Key    string  `json:"key"`
		}{op.Type, op.Screen, op.Anchor, op.Body, op.Key})
	}
	return serdeText(struct {
		Type   string `json:"type"`
		Thread string `json:"thread"`
		Body   string `json:"body"`
		Key    string `json:"key"`
	}{op.Type, op.Thread, op.Body, op.Key})
}

func (d *wireframeDiscussion) apply(doc WireframeDocument, op WireframeOperation) error {
	var thread *wireframeThread
	if op.Type != "list" && op.Type != "add" {
		for n := range d.Threads {
			if d.Threads[n].ID == op.Thread {
				thread = &d.Threads[n]
				break
			}
		}
	}
	var label string
	if op.Type == "add" || op.Type == "reply" {
		key := doc.Actor + ":" + op.Key
		fingerprint, err := op.fingerprint()
		if err != nil {
			return err
		}
		if previous, ok := d.Mutations[key]; ok {
			if previous != fingerprint {
				return errors.New("idempotency key already used for different comment content")
			}
			return nil
		}
		if op.Type == "add" {
			label, err = doc.Label(op.Screen, op.Anchor)
			if err != nil {
				return err
			}
		}
		if len(op.Key) == 0 || len(op.Key) > 128 {
			return errors.New("idempotency key must contain 1–128 bytes")
		}
		d.Mutations[key] = fingerprint
	}
	if op.Type != "list" && op.Type != "add" && thread == nil {
		return errors.New("unknown wireframe thread")
	}
	mark := func(id string, index int) {
		if d.Seen[doc.Actor] == nil {
			d.Seen[doc.Actor] = map[string]int{}
		}
		d.Seen[doc.Actor][id] = max(index, d.Seen[doc.Actor][id])
	}
	switch op.Type {
	case "list", "get":
		return nil
	case "resolve":
		if op.Resolved == nil {
			return errors.New("missing resolved flag")
		}
		thread.Resolved = *op.Resolved
	case "read":
		for n, m := range thread.Messages {
			if m.ID == op.Message {
				mark(thread.ID, n+1)
				return nil
			}
		}
		return errors.New("unknown wireframe comment")
	case "add", "reply":
		if op.Type == "add" && len(d.Threads) >= 200 {
			return errors.New("wireframe has reached its 200-thread limit")
		}
		if thread != nil && len(thread.Messages) >= 128 {
			return errors.New("thread has reached its 128-message limit")
		}
		if strings.TrimSpace(op.Body) == "" || len(op.Body) > 16384 {
			return errors.New("comments must contain 1–16384 UTF-8 bytes")
		}
		id, err := wireuuid.New()
		if err != nil {
			return err
		}
		author := "User"
		if doc.Actor != "user" {
			author = "Agent"
		}
		msg := wireframeMessage{id, doc.Actor, author, op.Body, uint64(time.Now().Unix())}
		if op.Type == "reply" {
			thread.Messages = append(thread.Messages, msg)
			return nil
		}
		id, err = wireuuid.New()
		if err != nil {
			return err
		}
		d.Threads = append(d.Threads, wireframeThread{ID: id, Screen: op.Screen, Anchor: op.Anchor, Label: label, Revision: doc.Revision, Messages: []wireframeMessage{msg}})
		mark(id, 1)
	default:
		return errors.New("unknown wireframe comment operation")
	}
	return nil
}

func WireframeComments(ctx context.Context, db *sql.DB, doc WireframeDocument, op WireframeOperation) (*WireframePage, error) {
	// Check the old path before acquiring SQLite's write lock. The transaction
	// must still see that same path before moving the discussion.
	key := doc.Task + ":" + doc.ID
	var previous string
	err := db.QueryRowContext(ctx, "SELECT path FROM wireframe_discussions WHERE id=?", key).Scan(&previous)
	if err != nil && !errors.Is(err, sql.ErrNoRows) {
		return nil, err
	}
	move := err == nil && previous != doc.Path
	if move && (doc.PreviousGone == nil || !doc.PreviousGone(previous)) {
		return nil, fmt.Errorf("another file already uses wireframe document ID %s; assign a new ID to a separate proposal", doc.ID)
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return nil, err
	}
	defer conn.ExecContext(context.WithoutCancel(ctx), "ROLLBACK")

	var path, raw string
	d := wireframeDiscussion{Threads: []wireframeThread{}, Seen: map[string]map[string]int{}, Mutations: map[string]string{}}
	err = conn.QueryRowContext(ctx, "SELECT path,data FROM wireframe_discussions WHERE id=?", key).Scan(&path, &raw)
	if err == nil {
		if path != doc.Path && (!move || path != previous) {
			return nil, fmt.Errorf("another file already uses wireframe document ID %s; assign a new ID to a separate proposal", doc.ID)
		}
		if len(raw) > 1<<20 || json.Unmarshal([]byte(raw), &d) != nil || d.Threads == nil || d.Seen == nil || d.Mutations == nil {
			return nil, errors.New("invalid wireframe discussion")
		}
	} else if !errors.Is(err, sql.ErrNoRows) {
		return nil, err
	}
	if err = d.apply(doc, op); err != nil {
		return nil, err
	}
	data, err := serdeText(d)
	if err != nil {
		return nil, err
	}
	if len(data) > 1<<20 {
		return nil, errors.New("wireframe discussion exceeds the 1 MiB limit")
	}
	_, err = conn.ExecContext(ctx, `INSERT INTO wireframe_discussions(id,task_id,document_id,path,revision,data)
VALUES(?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET path=excluded.path,revision=excluded.revision,data=excluded.data
WHERE wireframe_discussions.path != excluded.path OR wireframe_discussions.revision != excluded.revision OR wireframe_discussions.data != excluded.data`, key, doc.Task, doc.ID, doc.Path, doc.Revision, data)
	if err != nil {
		return nil, err
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return nil, err
	}
	page := &WireframePage{Document: doc.ID, Path: doc.Path, Revision: doc.Revision, Threads: []wireframeThread{}}
	for n, t := range d.Threads {
		if op.Type == "get" && t.ID != op.Thread || op.Type == "list" && uint32(n) < op.Offset {
			continue
		}
		if len(page.Threads) == 10 {
			offset := uint32(n)
			page.Next = &offset
			break
		}
		t.Unread = false
		for i, m := range t.Messages {
			if i >= d.Seen[doc.Actor][t.ID] && m.Author != doc.Actor {
				t.Unread = true
				break
			}
		}
		page.Threads = append(page.Threads, t)
	}
	return page, nil
}

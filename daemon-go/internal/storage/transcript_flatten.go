package storage

import (
	"bytes"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"math"
	"math/bits"
	"sort"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const fnvOffset uint64 = 0xcbf29ce484222325
const fnvPrime uint64 = 0x100000001b3

func transcriptHash(data []byte) uint64 {
	h := fnvOffset
	for _, b := range data {
		h ^= uint64(b)
		h *= fnvPrime
	}
	return h
}

type transcriptFold uint64

func (f *transcriptFold) add(n uint64) {
	*f = transcriptFold(bits.RotateLeft64((uint64(*f)^n)*fnvPrime, 23))
}
func (f *transcriptFold) text(s string) { f.add(transcriptHash([]byte(s))) }
func (f *transcriptFold) uuid(value *string) error {
	if value == nil {
		f.add(math.MaxUint64)
		return nil
	}
	id, err := wireuuid.Normalize(*value)
	if err != nil {
		return err
	}
	data, err := hex.DecodeString(strings.ReplaceAll(id, "-", ""))
	if err != nil {
		return err
	}
	f.add(binary.BigEndian.Uint64(data[:8]))
	f.add(binary.BigEndian.Uint64(data[8:]))
	return nil
}
func boolNum(v bool) uint64 {
	if v {
		return 1
	}
	return 0
}

// serdeText marshals without Go's HTML escaping and removes its mandatory
// U+2028/U+2029 escaping, matching serde_json's UTF-8 output.
func serdeText(v any) (string, error) {
	var b bytes.Buffer
	enc := json.NewEncoder(&b)
	enc.SetEscapeHTML(false)
	if err := enc.Encode(v); err != nil {
		return "", err
	}
	data := bytes.TrimSuffix(b.Bytes(), []byte("\n"))
	var out bytes.Buffer
	for i := 0; i < len(data); i++ {
		if data[i] == '\\' && i+1 < len(data) {
			if i+5 < len(data) && data[i+1] == 'u' && data[i+2] == '2' && data[i+3] == '0' && data[i+4] == '2' && (data[i+5] == '8' || data[i+5] == '9') {
				if data[i+5] == '8' {
					out.WriteString("\u2028")
				} else {
					out.WriteString("\u2029")
				}
				i += 5
				continue
			}
			out.WriteByte(data[i])
			i++
			out.WriteByte(data[i])
			continue
		}
		out.WriteByte(data[i])
	}
	return out.String(), nil
}

type indexAttachment struct {
	Path          string  `json:"path"`
	Mention       string  `json:"mention"`
	Name          string  `json:"name"`
	IsDir         bool    `json:"is_dir"`
	IsImage       bool    `json:"is_image"`
	BlobReference *string `json:"blob_reference"`
}
type indexAtom struct {
	Label     string  `json:"label"`
	Payload   string  `json:"payload"`
	SessionID *string `json:"session_id"`
}

func present(raw json.RawMessage) bool {
	return len(raw) > 0 && !bytes.Equal(bytes.TrimSpace(raw), []byte("null"))
}

// orderedObject follows serde struct/variant field order rather than Go map order.
func orderedObject(value map[string]any, names ...string) (string, error) {
	var b strings.Builder
	b.WriteByte('{')
	first := true
	for _, name := range names {
		v, ok := value[name]
		if !ok {
			continue
		}
		if !first {
			b.WriteByte(',')
		}
		first = false
		key, err := serdeText(name)
		if err != nil {
			return "", err
		}
		encoded, err := serdeText(v)
		if err != nil {
			return "", err
		}
		b.WriteString(key)
		b.WriteByte(':')
		b.WriteString(encoded)
	}
	b.WriteByte('}')
	return b.String(), nil
}
func serializeReference(value map[string]any) (string, error) {
	return orderedObject(value, "projectRoot", "worktree")
}
func serializeMessageMetadata(raw json.RawMessage, field string) (string, error) {
	switch field {
	case "reference":
		value, ok := decodeReferenceContext(raw)
		if !ok {
			return "", errors.New("invalid message reference context")
		}
		return serializeReference(value)
	case "report":
		value, ok := decodeReportTrigger(raw)
		if !ok {
			return "", errors.New("invalid message report trigger")
		}
		if nested, ok := value["referenceContext"].(map[string]any); ok {
			encoded, err := serializeReference(nested)
			if err != nil {
				return "", err
			}
			value["referenceContext"] = json.RawMessage(encoded)
		}
		return orderedObject(value, "eventId", "employee", "employeeName", "jobTitle", "kind", "boundary", "referenceContext")
	case "notice":
		value, ok := decodeNotice(raw)
		if !ok {
			return "", errors.New("invalid message notice")
		}
		switch value["type"] {
		case "bossAnswer":
			return orderedObject(value, "type", "prompt", "excerpt")
		case "bossOutcomeCompleted":
			return orderedObject(value, "type", "outcome")
		case "bossNeedsHandoff":
			return orderedObject(value, "type", "employee", "project", "outcome")
		case "bossDecision":
			return orderedObject(value, "type", "employee", "blocker")
		case "status":
			return orderedObject(value, "type", "kind")
		case "providerSwitched":
			return orderedObject(value, "type", "from", "to", "restarted")
		case "landed":
			entries := value["commits"].([]map[string]any)
			encoded := make([]json.RawMessage, 0, len(entries))
			for _, entry := range entries {
				v, err := orderedObject(entry, "sha", "short_sha", "subject", "body", "author", "author_email", "authored_at", "additions", "deletions")
				if err != nil {
					return "", err
				}
				encoded = append(encoded, json.RawMessage(v))
			}
			value["commits"] = encoded
			return orderedObject(value, "type", "base", "commits", "ahead")
		case "transferReceived":
			if entries, ok := value["entries"].([]map[string]any); ok {
				encoded := make([]json.RawMessage, 0, len(entries))
				for _, entry := range entries {
					v, err := orderedObject(entry, "name", "isDir", "sizeBytes")
					if err != nil {
						return "", err
					}
					encoded = append(encoded, json.RawMessage(v))
				}
				value["entries"] = encoded
			}
			return orderedObject(value, "type", "peerName", "title", "path", "isDir", "isImage", "sizeBytes", "entries", "entryCount")
		}
	}
	return "", errors.New("invalid message metadata field")
}

func messageIndexFingerprint(m newMessage, position int) (uint64, error) {

	var attachments []indexAttachment
	if len(m.Attachments) > 0 && json.Unmarshal(m.Attachments, &attachments) != nil {
		return 0, errors.New("invalid message attachments")
	}
	var atoms []indexAtom
	if len(m.Atoms) > 0 && json.Unmarshal(m.Atoms, &atoms) != nil {
		return 0, errors.New("invalid message atoms")
	}
	h := transcriptFold(fnvOffset)
	h.add(uint64(position))
	h.add(m.CreatedAt)
	h.add(boolNum(m.Streaming))
	h.add(boolNum(m.Hidden))
	h.text(m.Role)
	if err := h.uuid(&m.ID); err != nil {
		return 0, err
	}
	if err := h.uuid(m.TurnID); err != nil {
		return 0, err
	}
	if err := h.uuid(m.SentByTask); err != nil {
		return 0, err
	}
	data := []byte(m.Content)
	i := 0
	for ; i+8 <= len(data); i += 8 {
		h.add(binary.LittleEndian.Uint64(data[i : i+8]))
	}
	var tail [8]byte
	copy(tail[:], data[i:])
	h.add(binary.LittleEndian.Uint64(tail[:]))
	h.add(uint64(len(data)))
	if m.DisplayContent != nil {
		h.add(1)
		h.text(*m.DisplayContent)
	} else {
		h.add(0)
	}
	for _, metadata := range []struct {
		raw   json.RawMessage
		field string
	}{{m.Notice, "notice"}, {m.ReportTrigger, "report"}, {m.ReferenceContext, "reference"}} {
		if present(metadata.raw) {
			encoded, err := serializeMessageMetadata(metadata.raw, metadata.field)
			if err != nil {
				return 0, err
			}
			h.add(1)
			h.text(encoded)
		} else {
			h.add(0)
		}
	}
	h.add(uint64(len(attachments)))
	for _, a := range attachments {
		h.text(a.Path)
		h.text(a.Mention)
		h.text(a.Name)
		h.add(boolNum(a.IsDir))
		h.add(boolNum(a.IsImage))
		if a.BlobReference != nil {
			h.add(1)
			h.text(*a.BlobReference)
		} else {
			h.add(0)
		}
	}
	for _, a := range atoms {
		h.text(a.Label)
		h.text(a.Payload)
		if err := h.uuid(a.SessionID); err != nil {
			return 0, err
		}
	}
	return uint64(h), nil
}

type indexTranslation struct {
	Key  string            `json:"key"`
	Args map[string]string `json:"args,omitempty"`
}
type indexReasoning struct {
	Content  string `json:"content"`
	Started  uint64 `json:"started_at_ms"`
	Finished uint64 `json:"finished_at_ms"`
}
type indexFileChange struct {
	Path      string  `json:"path"`
	Additions *uint64 `json:"additions,omitempty"`
	Deletions *uint64 `json:"deletions,omitempty"`
	Status    *string `json:"status,omitempty"`
	Diff      *string `json:"diff,omitempty"`
}
type indexActivity struct {
	ID                 string            `json:"id"`
	SourceID           *string           `json:"source_id"`
	Kind               string            `json:"kind"`
	Title              string            `json:"title"`
	TitleI18n          *indexTranslation `json:"title_i18n,omitempty"`
	ToolName           *string           `json:"tool_name,omitempty"`
	MCPServer          *string           `json:"mcp_server,omitempty"`
	Detail             *string           `json:"detail"`
	Arguments          *string           `json:"arguments,omitempty"`
	Output             *string           `json:"output,omitempty"`
	OutputTruncated    bool              `json:"output_truncated,omitempty"`
	ImageURLs          []string          `json:"image_urls,omitempty"`
	Failed             bool              `json:"failed"`
	Complete           bool              `json:"complete"`
	FileChanges        []indexFileChange `json:"file_changes,omitempty"`
	DisplayTarget      *string           `json:"display_target,omitempty"`
	DisplayDescription *string           `json:"display_description,omitempty"`
	Reasoning          *indexReasoning   `json:"reasoning,omitempty"`
}
type indexBlock struct {
	After   uint64  `json:"after_message"`
	TurnID  *string `json:"turn_id"`
	Content struct {
		Kind string          `json:"kind"`
		Data []indexActivity `json:"data"`
	} `json:"content"`
	original int
}

func activityEntry(a indexActivity, b indexBlock, idx int) (TranscriptIndexEntry, error) {
	var err error
	a.ID, err = wireuuid.Normalize(a.ID)
	if err != nil {
		return TranscriptIndexEntry{}, err
	}
	compact := a
	compact.Detail = nil
	compact.Arguments = nil
	compact.Output = nil
	compact.OutputTruncated = false
	compact.Reasoning = nil
	compact.FileChanges = nil
	compact.ImageURLs = nil
	if a.ToolName != nil && *a.ToolName == "image_gen" {
		for _, url := range a.ImageURLs {
			if strings.HasPrefix(url, "waku-blob:") || (strings.HasPrefix(url, "data:image/") && len(url) <= 16*1024) {
				compact.ImageURLs = append(compact.ImageURLs, url)
			}
		}
	}
	compactJSON, err := serdeText(compact)
	if err != nil {
		return TranscriptIndexEntry{}, err
	}
	bi, ai := uint32(b.original), uint32(idx)
	entry := TranscriptIndexEntry{ID: a.ID, Kind: "activity", TurnID: b.TurnID, AfterMessage: uint32(b.After), BlockIndex: &bi, ActivityIndex: &ai, Compact: &compactJSON}
	add := func(name string, data []byte, truncated bool) {
		entry.Payloads = append(entry.Payloads, TranscriptIndexPayload{Field: name, Fingerprint: transcriptHash(data), Truncated: truncated, Content: data})
	}
	for _, field := range []struct {
		name  string
		value *string
	}{{"output", a.Output}, {"arguments", a.Arguments}, {"detail", a.Detail}} {
		if field.value != nil {
			add(field.name, []byte(*field.value), a.OutputTruncated)
		}
	}
	if a.Reasoning != nil {
		s, e := serdeText(a.Reasoning)
		if e != nil {
			return entry, e
		}
		add("reasoning", []byte(s), false)
	}
	if len(a.FileChanges) > 0 {
		s, e := serdeText(a.FileChanges)
		if e != nil {
			return entry, e
		}
		add("file_changes", []byte(s), false)
	}
	if len(a.ImageURLs) > 0 {
		s, e := serdeText(a.ImageURLs)
		if e != nil {
			return entry, e
		}
		add("image_urls", []byte(s), false)
	}
	h := transcriptFold(fnvOffset)
	h.add(2)
	if err = h.uuid(&a.ID); err != nil {
		return entry, err
	}
	if err = h.uuid(b.TurnID); err != nil {
		return entry, err
	}
	h.add(uint64(b.After))
	h.add(uint64(b.original))
	h.add(uint64(idx))
	h.text(compactJSON)
	for _, p := range entry.Payloads {
		h.add(p.Fingerprint)
	}
	entry.Fingerprint = uint64(h)
	return entry, nil
}

// FlattenTranscript projects a validated, hydrated session into index entries.
// Legacy reasoning blocks require normalization before projection.
func FlattenTranscript(session map[string]json.RawMessage) ([]TranscriptIndexEntry, error) {
	var messages []newMessage
	if raw := session["messages"]; len(raw) > 0 {
		if err := json.Unmarshal(raw, &messages); err != nil {
			return nil, err
		}
	}
	var blocks []indexBlock
	if raw := session["transcript_blocks"]; len(raw) > 0 {
		if err := json.Unmarshal(raw, &blocks); err != nil {
			return nil, err
		}
	}
	for i := range blocks {
		blocks[i].original = i
		if blocks[i].Content.Kind != "activities" {
			return nil, errors.New("legacy transcript blocks require normalization")
		}
		if blocks[i].TurnID != nil {
			id, err := wireuuid.Normalize(*blocks[i].TurnID)
			if err != nil {
				return nil, err
			}
			blocks[i].TurnID = &id
		}
	}
	sort.SliceStable(blocks, func(i, j int) bool { return blocks[i].After < blocks[j].After })
	entries := make([]TranscriptIndexEntry, 0, len(messages))
	next := 0
	for anchor := 0; anchor <= len(messages); anchor++ {
		for next < len(blocks) && uint64(blocks[next].After) == uint64(anchor) {
			b := blocks[next]
			next++
			for i, a := range b.Content.Data {
				entry, err := activityEntry(a, b, i)
				if err != nil {
					return nil, err
				}
				entries = append(entries, entry)
			}
		}
		if anchor < len(messages) {
			m := messages[anchor]
			id, err := wireuuid.Normalize(m.ID)
			if err != nil {
				return nil, err
			}
			m.ID = id
			if m.TurnID != nil {
				id, err := wireuuid.Normalize(*m.TurnID)
				if err != nil {
					return nil, err
				}
				m.TurnID = &id
			}
			fingerprint, err := messageIndexFingerprint(m, anchor)
			if err != nil {
				return nil, err
			}
			h := transcriptFold(fnvOffset)
			h.add(1)
			h.add(fingerprint)
			entries = append(entries, TranscriptIndexEntry{ID: id, Kind: "message", TurnID: m.TurnID, AfterMessage: uint32(anchor), Fingerprint: uint64(h)})
		}
	}
	return entries, nil
}

package storage

import (
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// detailSignature follows waku_protocol::model::detail_prefix_signature.
// The zero initial value is intentional and differs from the usual FNV offset.
type detailSignature uint64

func (h *detailSignature) bytes(b []byte) {
	for _, v := range b {
		*h = detailSignature((uint64(*h) ^ uint64(v)) * fnvPrime)
	}
}
func (h *detailSignature) marker(v byte) { h.bytes([]byte{v}) }
func (h *detailSignature) text(v string) { h.bytes([]byte(v)); h.marker(0xff) }
func (h *detailSignature) optionalText(v any) {
	if v == nil {
		h.marker(0xfe)
	} else {
		h.text(v.(string))
	}
}
func (h *detailSignature) boolean(v any) { h.marker(byte(boolNum(v == true))) }
func (h *detailSignature) number(v uint64) {
	var b [8]byte
	binary.LittleEndian.PutUint64(b[:], v)
	h.bytes(b[:])
}
func (h *detailSignature) id(v string) error {
	id, err := wireuuid.Normalize(v)
	if err != nil {
		return err
	}
	b, err := hex.DecodeString(strings.ReplaceAll(id, "-", ""))
	if err == nil {
		h.bytes(b)
	}
	return err
}
func (h *detailSignature) encoded(v string) { h.bytes([]byte(v)); h.marker(0xfe) }
func (h *detailSignature) json(v any) error {
	s, err := serdeText(v)
	if err == nil {
		h.encoded(s)
	}
	return err
}
func (h *detailSignature) metadata(v any, kind string) error {
	if v == nil {
		return h.json(nil)
	}
	raw, err := json.Marshal(v)
	if err != nil {
		return err
	}
	s, err := serializeMessageMetadata(raw, kind)
	if err == nil {
		h.encoded(s)
	}
	return err
}
func (h *detailSignature) objectArray(v any, fields ...string) error {
	items := []map[string]any{}
	if v != nil {
		items = v.([]map[string]any)
	}
	encoded, err := orderedObjectArray(items, fields...)
	if err != nil {
		return err
	}
	return h.json(encoded)
}

// savedDetailPrefixSignature hashes validated message and block prefixes using
// the same defaults, UUID bytes, and serde field order as the Rust protocol.
func savedDetailPrefixSignature(messages, blocks []sessionFields) (uint64, error) {
	var h detailSignature
	for _, fields := range messages {
		m, ok := decodeEmbeddedMessage(mustMarshalSave(fields))
		if !ok {
			return 0, errors.New("invalid prefix message")
		}
		h.marker(1)
		if err := h.id(m["id"].(string)); err != nil {
			return 0, err
		}
		for _, v := range []any{m["turn_id"], m["role"]} {
			if err := h.json(v); err != nil {
				return 0, err
			}
		}
		h.text(m["content"].(string))
		if err := h.metadata(m["notice"], "notice"); err != nil {
			return 0, err
		}
		h.optionalText(m["display_content"])
		if err := h.objectArray(m["attachments"], "path", "mention", "name", "is_dir", "is_image", "blob_reference", "pasted_text_preview", "session_id"); err != nil {
			return 0, err
		}
		if err := h.json(m["sent_by_task"]); err != nil {
			return 0, err
		}
		if err := h.metadata(m["report_trigger"], "report"); err != nil {
			return 0, err
		}
		if err := h.metadata(m["reference_context"], "reference"); err != nil {
			return 0, err
		}
		h.boolean(m["hidden"])
		h.number(m["created_at"].(uint64))
		h.boolean(m["streaming"])
	}
	for _, fields := range blocks {
		b, ok := decodeTranscriptBlock(mustMarshalSave(fields))
		if !ok {
			return 0, errors.New("invalid prefix block")
		}
		h.marker(2)
		h.number(b["after_message"].(uint64))
		if err := h.json(b["turn_id"]); err != nil {
			return 0, err
		}
		for _, a := range b["content"].(map[string]any)["data"].([]map[string]any) {
			h.marker(3)
			if err := h.id(a["id"].(string)); err != nil {
				return 0, err
			}
			for _, v := range []any{a["source_id"], a["kind"]} {
				if err := h.json(v); err != nil {
					return 0, err
				}
			}
			h.text(a["title"].(string))
			if title, ok := a["title_i18n"].(map[string]any); ok {
				encoded, err := orderedObject(title, "key", "args")
				if err != nil {
					return 0, err
				}
				h.encoded(encoded)
			} else if err := h.json(nil); err != nil {
				return 0, err
			}
			for _, v := range []any{a["tool_name"], a["mcp_server"]} {
				if err := h.json(v); err != nil {
					return 0, err
				}
			}
			for _, v := range []any{a["detail"], a["arguments"], a["output"]} {
				h.optionalText(v)
			}
			h.boolean(a["output_truncated"])
			if images, ok := a["image_urls"].([]string); ok {
				for _, image := range images {
					h.text(image)
				}
			}
			h.boolean(a["failed"])
			h.boolean(a["complete"])
			if err := h.objectArray(a["file_changes"], "path", "additions", "deletions", "status", "diff"); err != nil {
				return 0, err
			}
			h.optionalText(a["display_target"])
			h.optionalText(a["display_description"])
			if reasoning, ok := a["reasoning"].(map[string]any); ok {
				h.text(reasoning["content"].(string))
				h.number(reasoning["started_at_ms"].(uint64))
				h.number(reasoning["finished_at_ms"].(uint64))
			}
		}
	}
	return uint64(h), nil
}

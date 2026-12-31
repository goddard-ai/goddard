package backend

import (
	"bytes"
	"encoding/base64"
	"encoding/json"
	"errors"
	"strings"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// Keep binary payloads out of the activity stream and ingress receipts.
// The local CLI receives paths, while desktop activities use blob references.
func computerResult(raw json.RawMessage, blobs *storage.BlobStore) (any, []string, error) {
	var result any
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.UseNumber()
	if err := decoder.Decode(&result); err != nil {
		return nil, nil, err
	}
	object, _ := result.(map[string]any)
	content, _ := object["content"].([]any)
	var refs []string
	for i, block := range content {
		item, _ := block.(map[string]any)
		if item["type"] != "image" {
			continue
		}
		mime, ok := item["mimeType"].(string)
		if !ok {
			mime = "image/png"
		}
		data, ok := item["data"].(string)
		if !ok || !strings.HasPrefix(mime, "image/") || blobs == nil {
			return nil, nil, errors.New("invalid computer use image")
		}
		decoded, err := base64.StdEncoding.DecodeString(data)
		if err != nil {
			return nil, nil, errors.New("invalid computer use image encoding")
		}
		ref, path, err := blobs.Store(mime, decoded)
		if err != nil {
			return nil, nil, err
		}
		refs = append(refs, ref)
		content[i] = map[string]string{"type": "image", "mimeType": mime, "path": path}
	}
	return result, refs, nil
}

func computerJSON(value any) string {
	raw, _ := json.MarshalIndent(value, "", "  ")
	return string(raw)
}

func computerOutput(value any) string {
	switch v := value.(type) {
	case nil:
		return ""
	case string:
		return strings.TrimSpace(v)
	case []any:
		var parts []string
		for _, item := range v {
			if text := computerOutput(item); text != "" {
				parts = append(parts, text)
			}
		}
		return strings.Join(parts, "\n\n")
	case map[string]string:
		if v["type"] == "image" {
			return ""
		}
	case map[string]any:
		switch v["type"] {
		case "image", "inputImage":
			return ""
		case "text":
			if text, ok := v["text"].(string); ok {
				return strings.TrimSpace(text)
			}
		}
		if v["structuredContent"] != nil {
			return computerJSON(v["structuredContent"])
		}
		if v["content"] != nil {
			return computerOutput(v["content"])
		}
	}
	return computerJSON(value)
}

func (k *computerKernel) finish(id string, title *string, args map[string]any, raw json.RawMessage) (json.RawMessage, error) {
	value, refs, err := computerResult(raw, k.blobs)
	if err != nil {
		return nil, err
	}
	result, err := json.Marshal(value)
	if err != nil {
		return nil, err
	}
	a := k.approvals
	if a == nil {
		return result, nil
	}
	activityID, err := wireuuid.New()
	if err != nil {
		return nil, err
	}
	label := "Computer use"
	if title != nil && strings.TrimSpace(*title) != "" {
		label = *title
	}
	object, _ := value.(map[string]any)
	failed := object["isError"] == true
	activity := map[string]any{"id": activityID, "source_id": id, "kind": "tool", "title": label, "detail": nil, "complete": true, "failed": failed}
	clip := func(text string) string {
		if utf8.RuneCountInString(text) > 8000 {
			activity["output_truncated"] = true
			return string([]rune(text)[:8000])
		}
		return text
	}
	activity["arguments"] = clip(computerJSON(args))
	if output := clip(computerOutput(value)); output != "" {
		activity["output"] = output
		if failed {
			first, _, _ := strings.Cut(output, "\n")
			activity["detail"] = strings.TrimSpace(first)
		}
	}
	if len(refs) > 0 {
		activity["image_urls"] = refs
	}
	payload, err := json.Marshal(activity)
	if err != nil {
		return nil, err
	}
	a.hub.Emit(a.task, a.runtime, transport.DriverEvent{Kind: "richActivity", Payload: payload}, true)
	return result, nil
}

package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/whistle"
)

type DictationBackend struct {
	Model    *whistle.Model
	Fallback transport.RequestBackend
}

func (b *DictationBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	switch kind {
	case "getWhistleStatus", "downloadWhistleModel", "transcribe":
		if agent != "" {
			return nil, errors.New("dictation requires user authority")
		}
	default:
		return b.Fallback.Handle(ctx, request, agent)
	}
	if kind == "transcribe" {
		fields, err = exactObject(request.Command, "type", "pcm", "language", "keywords")
		if err != nil {
			return nil, err
		}
		var pcm []int16
		if raw := fields["pcm"]; bytes.Contains(raw, []byte("null")) || json.Unmarshal(raw, &pcm) != nil || pcm == nil {
			return nil, errors.New("invalid Whistle audio samples")
		}
		var language, keywords string
		for name, value := range map[string]*string{"language": &language, "keywords": &keywords} {
			if raw, ok := fields[name]; ok && json.Unmarshal(raw, value) != nil {
				return nil, errors.New("invalid Whistle options")
			}
		}
		result, err := b.Model.Transcribe(pcm, language, keywords)
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "transcription", "text": result.Text, "language": result.Language, "words": result.Words}})
	}
	if kind == "downloadWhistleModel" {
		if err = b.Model.Download(ctx); err != nil {
			return nil, err
		}
	}
	available, downloaded := b.Model.Status()
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "whistleStatus", "available": available, "downloaded": downloaded}})
}

package backend

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// BlobBackend serves the daemon's content-addressed clipboard payloads.
type BlobBackend struct {
	Store    *storage.BlobStore
	Sweep    func(context.Context)
	Fallback transport.RequestBackend
}

func (b *BlobBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	if kind != "storeBlob" && kind != "readBlob" && kind != "sweepBlobs" {
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	names := []string{"type"}
	if kind == "storeBlob" {
		names = append(names, "mimeType", "bytes")
	} else if kind == "readBlob" {
		names = append(names, "reference")
	}
	fields, err = exactObject(request.Command, names...)
	if err != nil {
		return nil, err
	}
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	if kind == "sweepBlobs" {
		if b.Sweep == nil {
			return nil, errors.New("asset sweep is not initialized")
		}
		b.Sweep(ctx)
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	}
	if b.Store == nil {
		return nil, errors.New("blob backend is not initialized")
	}
	if kind == "storeBlob" {
		var mime, encoded *string
		if json.Unmarshal(fields["mimeType"], &mime) != nil || mime == nil || json.Unmarshal(fields["bytes"], &encoded) != nil || encoded == nil {
			return nil, errors.New("invalid blob payload")
		}
		data, err := decodeWireBase64(*encoded)
		if err != nil {
			return nil, errors.New("invalid blob payload")
		}
		ref, path, err := b.Store.Store(*mime, data)
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "blobStored", "reference": ref, "path": path}})
	}
	var ref *string
	if json.Unmarshal(fields["reference"], &ref) != nil || ref == nil {
		return nil, errors.New("invalid blob reference")
	}
	data, err := b.Store.Read(*ref)
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "blobData", "bytes": base64.StdEncoding.EncodeToString(data)}})
}

func decodeWireBase64(encoded string) ([]byte, error) {
	data, err := base64.StdEncoding.Strict().DecodeString(encoded)
	if err != nil || base64.StdEncoding.EncodeToString(data) != encoded {
		return nil, errors.New("invalid base64 payload")
	}
	return data, nil
}

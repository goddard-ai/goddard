package backend

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// AttachmentBackend materializes uploads and reads their immutable snapshots.
type AttachmentBackend struct {
	Store    *storage.AttachmentStore
	Fallback transport.RequestBackend
}

func (b *AttachmentBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	if kind != "importAttachment" && kind != "importPathAttachment" && kind != "readAttachment" {
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	names := []string{"type"}
	switch kind {
	case "importAttachment":
		names = append(names, "name", "upload")
	case "importPathAttachment":
		names = append(names, "path")
	case "readAttachment":
		names = append(names, "reference", "path")
	}
	fields, err = exactObject(request.Command, names...)
	if err != nil {
		return nil, err
	}
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	if b.Store == nil {
		return nil, errors.New("attachment backend is not initialized")
	}
	var path, ref, name *string
	switch kind {
	case "readAttachment":
		if json.Unmarshal(fields["reference"], &ref) != nil || ref == nil || json.Unmarshal(fields["path"], &path) != nil || path == nil {
			return nil, errors.New("invalid attachment request")
		}
		data, err := b.Store.Read(*ref, *path)
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "blobData", "bytes": base64.StdEncoding.EncodeToString(data)}})
	case "importPathAttachment":
		if json.Unmarshal(fields["path"], &path) != nil || path == nil {
			return nil, errors.New("invalid attachment path")
		}
		attachment, err := b.Store.ImportPath(*path)
		if err != nil {
			return nil, err
		}
		return attachmentResponse(attachment)
	default:
		if json.Unmarshal(fields["name"], &name) != nil || name == nil {
			return nil, errors.New("invalid attachment name")
		}
		directory, entries, err := decodeAttachmentUpload(fields["upload"])
		if err != nil {
			return nil, err
		}
		attachment, err := b.Store.Import(*name, directory, entries)
		if err != nil {
			return nil, err
		}
		return attachmentResponse(attachment)
	}
}
func attachmentResponse(attachment storage.StoredAttachment) (json.RawMessage, error) {
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "attachmentStored", "attachment": attachment}})
}
func decodeAttachmentUpload(raw json.RawMessage) (bool, []storage.AttachmentEntry, error) {
	fields, err := exactObject(raw, "kind")
	if err != nil {
		return false, nil, err
	}
	var kind string
	if json.Unmarshal(fields["kind"], &kind) != nil {
		return false, nil, errors.New("invalid attachment upload")
	}
	switch kind {
	case "file":
		fields, err = exactObject(raw, "kind", "data_base64")
		if err != nil {
			return false, nil, err
		}
		var encoded *string
		if json.Unmarshal(fields["data_base64"], &encoded) != nil || encoded == nil {
			return false, nil, errors.New("invalid attachment upload")
		}
		data, err := decodeWireBase64(*encoded)
		if err != nil {
			return false, nil, err
		}
		return false, []storage.AttachmentEntry{{Data: data}}, nil
	case "directory":
		fields, err = exactObject(raw, "kind", "entries")
		if err != nil {
			return false, nil, err
		}
		var rawEntries []json.RawMessage
		if json.Unmarshal(fields["entries"], &rawEntries) != nil || rawEntries == nil {
			return false, nil, errors.New("invalid attachment entries")
		}
		if len(rawEntries) > 4096 {
			return false, nil, errors.New("attachment directory contains too many files")
		}
		entries := make([]storage.AttachmentEntry, 0, len(rawEntries))
		total := 0
		for _, rawEntry := range rawEntries {
			entry, e := exactObject(rawEntry, "relativePath", "dataBase64")
			if e != nil {
				return false, nil, e
			}
			var path, encoded *string
			if json.Unmarshal(entry["relativePath"], &path) != nil || path == nil || json.Unmarshal(entry["dataBase64"], &encoded) != nil || encoded == nil {
				return false, nil, errors.New("invalid attachment entry")
			}
			data, e := decodeWireBase64(*encoded)
			if e != nil {
				return false, nil, e
			}
			if len(data) > 32*1024*1024-total {
				return false, nil, errors.New("attachment directory is too large")
			}
			total += len(data)
			entries = append(entries, storage.AttachmentEntry{RelativePath: *path, Data: data})
		}
		return true, entries, nil
	default:
		return false, nil, errors.New("invalid attachment upload")
	}
}

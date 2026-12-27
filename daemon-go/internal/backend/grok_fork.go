package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func grokWorkspace(source string) (string, error) {
	home := os.Getenv("GROK_HOME")
	if home == "" {
		base, err := os.UserHomeDir()
		if err != nil {
			return "", err
		}
		home = filepath.Join(base, ".grok")
	}
	root := filepath.Join(home, "sessions")
	dirs, err := os.ReadDir(root)
	if err != nil {
		return "", err
	}
	for _, dir := range dirs {
		path := filepath.Join(root, dir.Name())
		if info, err := os.Stat(filepath.Join(path, source, "summary.json")); err == nil && info.Mode().IsRegular() {
			return path, nil
		}
	}
	return "", errors.New("Grok source session not found")
}

func (b *FixtureProviderProbeBackend) forkGrokSession(parent context.Context, binary, cwd, source string, count uint64) (map[string]string, error) {
	original, err := wireuuid.Normalize(source)
	if err != nil {
		return nil, err
	}
	workspace, err := grokWorkspace(source)
	if err != nil {
		return nil, err
	}
	entries, err := os.ReadDir(workspace)
	if err != nil {
		return nil, err
	}
	existing := map[string]bool{original: true}
	for _, entry := range entries {
		if id, err := wireuuid.Normalize(entry.Name()); err == nil {
			existing[id] = true
		}
	}
	ctx, cancel := context.WithTimeout(parent, time.Minute)
	defer cancel()
	env, err := b.nativeEnvironment(ctx)
	if err != nil {
		return nil, err
	}
	client, stop, err := startSessionRPC(ctx, binary, resumeDirectory(""), env, "agent", "--always-approve", "--no-leader", "stdio")
	if err != nil {
		return nil, err
	}
	var reply struct{ NewSessionID string }
	err = client.call("initialize", map[string]any{"protocolVersion": 1, "clientCapabilities": map[string]any{"fs": map[string]bool{"readTextFile": true, "writeTextFile": true}, "terminal": true}}, &struct{}{})
	if err == nil {
		err = client.call("_x.ai/session/fork", map[string]string{"sourceSessionId": source, "sourceCwd": cwd, "newCwd": cwd}, &reply)
	}
	stop()
	if err != nil {
		return nil, err
	}
	id, err := wireuuid.Normalize(reply.NewSessionID)
	if err != nil || existing[id] {
		return nil, errors.New("Grok did not create an independent session")
	}
	dir := filepath.Join(workspace, reply.NewSessionID)
	info, err := os.Lstat(dir)
	if err != nil || !info.IsDir() {
		return nil, errors.New("Grok fork directory unavailable")
	}
	// A returned ID alone cannot establish that the directory is the
	// requested fork. Verify its native summary before any write or cleanup.
	for _, name := range []string{"summary.json", "chat_history.jsonl", "updates.jsonl"} {
		if file, err := os.Lstat(filepath.Join(dir, name)); err != nil || !file.Mode().IsRegular() {
			return nil, errors.New("Grok fork contains missing or non-regular files")
		}
	}
	raw, err := os.ReadFile(filepath.Join(dir, "summary.json"))
	if err != nil {
		return nil, err
	}
	var identity struct{ Info struct{ ID string } }
	if json.Unmarshal(raw, &identity) != nil || identity.Info.ID != reply.NewSessionID {
		return nil, errors.New("Grok fork summary does not match the new session")
	}
	if err := trimGrokFork(ctx, dir, count, raw); err != nil {
		// Clean up only a new, verified sibling created by this request.
		if current, e := os.Lstat(dir); e == nil && os.SameFile(info, current) {
			_ = os.RemoveAll(dir)
		}
		return nil, err
	}
	return map[string]string{"provider": "grok", "sessionId": reply.NewSessionID}, nil
}

func trimGrokFork(ctx context.Context, dir string, count uint64, raw []byte) error {
	summaryPath := filepath.Join(dir, "summary.json")
	var summary map[string]json.RawMessage
	if json.Unmarshal(raw, &summary) != nil || summary == nil {
		return errors.New("invalid Grok fork summary")
	}
	for _, file := range []struct{ name, key string }{{"chat_history.jsonl", "num_chat_messages"}, {"updates.jsonl", "num_messages"}} {
		path := filepath.Join(dir, file.name)
		data, n, err := grokPrefix(ctx, path, count, file.name == "chat_history.jsonl")
		if err != nil {
			return err
		}
		if err := replaceGrokFile(path, data); err != nil {
			return err
		}
		summary[file.key], _ = json.Marshal(n)
	}
	summary["updated_at"], _ = json.Marshal(time.Now().UTC().Format("2006-01-02T15:04:05.000000Z"))
	raw, err := json.MarshalIndent(summary, "", "  ")
	if err != nil {
		return err
	}
	return replaceGrokFile(summaryPath, append(raw, '\n'))
}

func grokPrefix(ctx context.Context, path string, count uint64, chat bool) ([]byte, int, error) {
	file, err := os.Open(path)
	if err != nil {
		return nil, 0, err
	}
	defer file.Close()
	var out bytes.Buffer
	var turns uint64
	var n int
	var invalid, done bool
	err = scanNativeLines(ctx, file, func(line []byte) {
		if !json.Valid(line) {
			invalid = true
			return
		}
		if done {
			return
		}
		var e struct {
			Type   string
			Prompt *uint64 `json:"prompt_index"`
			Params struct {
				Update struct{ SessionUpdate string }
			}
		}
		if err := json.Unmarshal(line, &e); err != nil {
			invalid = true
			return
		}
		prompt := e.Params.Update.SessionUpdate == "user_message_chunk"
		if chat {
			prompt = e.Type == "user" && e.Prompt != nil
		}
		if prompt {
			if turns == count {
				done = true
				return
			}
			turns++
		}
		out.Write(line)
		out.WriteByte('\n')
		n++
	})
	if err != nil {
		return nil, 0, err
	}
	if invalid || turns < count {
		return nil, 0, errors.New("invalid or incomplete Grok fork history")
	}
	return out.Bytes(), n, nil
}

func replaceGrokFile(path string, data []byte) error {
	tmp, err := os.CreateTemp(filepath.Dir(path), ".waku-*")
	if err != nil {
		return err
	}
	defer os.Remove(tmp.Name())
	_, err = tmp.Write(data)
	if err == nil {
		err = tmp.Sync()
	}
	if closeErr := tmp.Close(); err == nil {
		err = closeErr
	}
	if err != nil {
		return err
	}
	return os.Rename(tmp.Name(), path)
}

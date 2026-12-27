package friends

import (
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"slices"
)

var errUnknownLink = errors.New("no sync link with that id")

func (s *Store) SyncRepository(id string) (string, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	var p projects
	if err := read(filepath.Join(s.Dir, "share.json"), &p); err != nil {
		return "", err
	}
	for _, l := range p.Links {
		if l.ID == id {
			if l.Repo == "" {
				return "", errors.New("missing sync repository")
			}
			return l.Repo, nil
		}
	}
	return "", errUnknownLink
}

func (s *Store) SetSyncConfig(id string, autoPush bool, enabled []string) error {
	s.gitMu.Lock()
	defer s.gitMu.Unlock()
	s.mu.Lock()
	defer s.mu.Unlock()
	path := filepath.Join(s.Dir, "share.json")
	data, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return errUnknownLink
	}
	if err != nil {
		return err
	}
	var p projects
	if err = json.Unmarshal(data, &p); err != nil {
		return err
	}
	index := slices.IndexFunc(p.Links, func(l link) bool { return l.ID == id })
	if index < 0 {
		return errUnknownLink
	}
	l := &p.Links[index]
	l.AutoPush = &autoPush
	l.Enabled = branches(slices.Clone(enabled))
	l.Paused = branches(slices.DeleteFunc(l.Paused, func(branch string) bool {
		_, ok := slices.BinarySearch(l.Enabled, branch)
		return !ok
	}))
	// Preserve all other fields, including share and alert records owned by Rust.
	var doc map[string]json.RawMessage
	var links []map[string]json.RawMessage
	if err = json.Unmarshal(data, &doc); err != nil {
		return err
	}
	if err = json.Unmarshal(doc["links"], &links); err != nil {
		return err
	}
	for key, value := range map[string]any{"auto_push": autoPush, "enabled_branches": l.Enabled, "paused_branches": l.Paused} {
		links[index][key], err = json.Marshal(value)
		if err != nil {
			return err
		}
	}
	doc["links"], err = json.Marshal(links)
	if err != nil {
		return err
	}
	data, err = json.MarshalIndent(doc, "", "  ")
	if err != nil {
		return err
	}
	var d document
	if err = read(filepath.Join(s.Dir, "friends.json"), &d); err != nil {
		return err
	}
	if d.DisplayName == "" {
		d.DisplayName = s.DefaultName
	}
	if err = install(path, data, false); err != nil {
		return err
	}
	if s.Publish != nil {
		raw, err := json.Marshal(s.snapshot(d, p))
		if err != nil {
			return err
		}
		s.Publish(raw)
	}
	return nil
}

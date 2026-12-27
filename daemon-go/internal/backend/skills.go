package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"unicode"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"go.yaml.in/yaml/v3"
)

const (
	skillFile         = "SKILL.md"
	disabledSkillFile = skillFile + ".disabled"
	maxSkillBytes     = 256 << 10
	maxSkillPreview   = 32 << 10
	maxSkillInstalls  = 500
)

type skillInstall struct {
	Source    any    `json:"source"`
	Dir       string `json:"dir"`
	SkillFile string `json:"skillFile"`
	Enabled   bool   `json:"enabled"`
}

type skillEntry struct {
	Name            string         `json:"name"`
	Description     string         `json:"description"`
	Scope           string         `json:"scope"`
	Project         *string        `json:"project"`
	Installs        []skillInstall `json:"installs"`
	Enabled         bool           `json:"enabled"`
	AllowedTools    *string        `json:"allowedTools"`
	Body            string         `json:"body"`
	SupportingFiles int            `json:"supportingFiles"`
	TotalBytes      int64          `json:"totalBytes"`
	ModifiedAt      *int64         `json:"modifiedAt"`
	Duplicates      int            `json:"duplicates"`
	RowKey          uint64         `json:"rowKey"`
}

type skillRoot struct {
	provider, path string
	project        *string
}

func skillRoots(projects [][]*string) []skillRoot {
	home, _ := os.UserHomeDir()
	config, _ := os.UserConfigDir()
	roots := []skillRoot{}
	locations := []struct{ provider, user, project string }{
		{"", ".agents/skills", ".agents/skills"},
		{"claude", ".claude/skills", ".claude/skills"},
		{"codex", ".codex/skills", ".codex/skills"},
		{"copilot", ".copilot/skills", ".github/skills"},
		{"openCode", ".config/opencode/skills", ".opencode/skills"},
		{"cursor", ".cursor/skills", ".cursor/skills"},
		{"devin", "devin/skills", ".devin/skills"},
		{"droid", ".factory/skills", ".factory/skills"},
		{"fx", ".fx/skills", "skills"},
		{"pi", ".pi/agent/skills", ".pi/skills"},
		{"ohMyPi", ".omp/agent/skills", ".omp/skills"},
		{"amp", ".config/agents/skills", ""},
	}
	for _, location := range locations {
		base, suffix := home, location.user
		if location.provider == "devin" {
			base = config
		}
		if override := os.Getenv("CLAUDE_CONFIG_DIR"); location.provider == "claude" && filepath.IsAbs(override) {
			base, suffix = override, "skills"
		}
		if base != "" {
			roots = append(roots, skillRoot{location.provider, filepath.Join(base, suffix), nil})
		}
	}
	for _, p := range projects {
		for _, location := range locations {
			if location.project != "" {
				roots = append(roots, skillRoot{location.provider, filepath.Join(*p[1], location.project), p[0]})
			}
		}
	}
	return roots
}

func skillMetadata(text string) (map[string]string, string) {
	fields := map[string]string{}
	rest, ok := strings.CutPrefix(text, "---")
	block, body, end := strings.Cut(rest, "\n---")
	if !ok || !end {
		return fields, text
	}
	return commandMetadata(block), strings.TrimLeftFunc(strings.TrimLeft(body, "-"), unicode.IsSpace)
}

func commandMetadata(block string) map[string]string {
	fields := map[string]string{}
	var values map[string]any
	if yaml.Unmarshal([]byte(block), &values) == nil {
		for k, v := range values {
			var value string
			switch x := v.(type) {
			case string, bool, int, uint64, float64:
				value = fmt.Sprint(x)
			case []any:
				parts := []string{}
				for _, item := range x {
					s, ok := item.(string)
					if !ok {
						break
					}
					parts = append(parts, s)
				}
				if len(parts) == len(x) {
					value = "[" + strings.Join(parts, ", ") + "]"
				}
			}
			if value = strings.TrimSpace(value); value != "" {
				fields[k] = value
			}
		}
	}
	return fields
}

// Read in filesystem order like Rust read_dir. Stop without loading the rest
// of a large directory when the caller reaches the catalog or file limit.
func visitSkillDir(ctx context.Context, dir string, visit func(string, string, os.FileInfo) bool) {
	f, err := os.Open(dir)
	if err != nil {
		return
	}
	defer f.Close()
	for ctx.Err() == nil {
		names, err := f.Readdirnames(64)
		for _, name := range names {
			if strings.HasPrefix(name, ".") || !utf8.ValidString(name) {
				continue
			}
			path := filepath.Join(dir, name)
			if info, e := os.Stat(path); e == nil && !visit(path, name, info) {
				return
			}
		}
		if err != nil {
			return
		}
	}
}

func measureSkill(ctx context.Context, dir string) (int, int64) {
	type node struct {
		dir   string
		depth int
	}
	stack := []node{{dir, 0}}
	files := 0
	var size int64
	for len(stack) > 0 && files < 500 && ctx.Err() == nil {
		current := stack[len(stack)-1]
		stack = stack[:len(stack)-1]
		visitSkillDir(ctx, current.dir, func(path, name string, info os.FileInfo) bool {
			if info.IsDir() && current.depth < 6 {
				stack = append(stack, node{path, current.depth + 1})
			}
			if info.Mode().IsRegular() {
				files++
				size += info.Size()
			}
			return files < 500
		})
	}
	return max(0, files-1), size
}

func skillRegular(path string) bool {
	info, err := os.Stat(path)
	return err == nil && info.Mode().IsRegular()
}

func readSkill(ctx context.Context, root skillRoot, dir, name string) *skillEntry {
	path := filepath.Join(dir, skillFile)
	enabled := skillRegular(path)
	if !enabled {
		path = filepath.Join(dir, disabledSkillFile)
	}
	info, err := os.Stat(path)
	if err != nil || !info.Mode().IsRegular() || info.Size() > maxSkillBytes {
		return nil
	}
	file, err := os.Open(path)
	if err != nil {
		return nil
	}
	data, err := io.ReadAll(io.LimitReader(file, maxSkillBytes+1))
	file.Close()
	if err != nil || len(data) > maxSkillBytes || !utf8.Valid(data) {
		return nil
	}
	fields, body := skillMetadata(string(data))
	if fields["name"] != "" {
		name = fields["name"]
	}
	if len(body) > maxSkillPreview {
		end := maxSkillPreview
		for !utf8.RuneStart(body[end]) {
			end--
		}
		body = body[:end]
	}
	var source any = "shared"
	if root.provider != "" {
		source = map[string]string{"provider": root.provider}
	}
	entry := &skillEntry{Name: name, Description: fields["description"], Scope: "user", Project: root.project, Enabled: enabled, Body: strings.TrimSpace(body), Installs: []skillInstall{{source, dir, path, enabled}}}
	if root.project != nil {
		entry.Scope = "project"
	}
	if tools, ok := fields["allowed-tools"]; ok {
		entry.AllowedTools = &tools
	}
	if stamp := info.ModTime().Unix(); stamp >= 0 {
		entry.ModifiedAt = &stamp
	}
	entry.SupportingFiles, entry.TotalBytes = measureSkill(ctx, dir)
	return entry
}

func scanSkills(ctx context.Context, roots []skillRoot) []*skillEntry {
	type identity struct{ scope, project, name string }
	entries := []*skillEntry{}
	groups := map[identity]*skillEntry{}
	counts := map[string]int{}
	installs := 0
	for _, root := range roots {
		if installs >= maxSkillInstalls || ctx.Err() != nil {
			break
		}
		visitSkillDir(ctx, root.path, func(dir, name string, info os.FileInfo) bool {
			if !info.IsDir() {
				return true
			}
			next := readSkill(ctx, root, dir, name)
			if next == nil {
				return true
			}
			installs++
			key := identity{scope: next.Scope, name: next.Name}
			if root.project != nil {
				key.project = *root.project
			}
			if entry := groups[key]; entry != nil {
				entry.Installs = append(entry.Installs, next.Installs...)
				entry.Enabled = entry.Enabled || next.Enabled
				if entry.Description == "" {
					entry.Description = next.Description
				}
				if entry.Body == "" {
					entry.Body = next.Body
				}
				if entry.AllowedTools == nil {
					entry.AllowedTools = next.AllowedTools
				}
				if next.ModifiedAt != nil && (entry.ModifiedAt == nil || *next.ModifiedAt > *entry.ModifiedAt) {
					entry.ModifiedAt = next.ModifiedAt
				}
			} else {
				groups[key] = next
				counts[next.Name]++
				entries = append(entries, next)
			}
			return installs < maxSkillInstalls
		})
	}
	sort.SliceStable(entries, func(i, j int) bool {
		a, b := entries[i], entries[j]
		if a.Scope != b.Scope {
			return a.Scope == "user"
		}
		if a.Project != nil && *a.Project != *b.Project {
			return *a.Project < *b.Project
		}
		return strings.ToLower(a.Name) < strings.ToLower(b.Name)
	})
	for _, entry := range entries {
		entry.Duplicates = counts[entry.Name] - 1
		entry.RowKey = skillRowKey(entry.Installs)
	}
	return entries
}

func handleSkills(ctx context.Context, kind string, raw json.RawMessage, agent string) (json.RawMessage, error) {
	if agent != "" {
		return nil, errors.New("skill management requires user authority")
	}
	fields, err := exactObject(raw, "type", "projects", "dirs", "enabled")
	if err != nil {
		return nil, err
	}
	if kind == "loadSkills" {
		var projects [][]*string
		if json.Unmarshal(fields["projects"], &projects) != nil || projects == nil {
			return nil, errors.New("invalid skill projects")
		}
		for _, project := range projects {
			if len(project) != 2 || project[0] == nil || project[1] == nil {
				return nil, errors.New("invalid skill project")
			}
		}
		skills := scanSkills(ctx, skillRoots(projects))
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "skillsCatalog", "catalog": map[string]any{"skills": skills}}})
	}
	var dirs []*string
	if json.Unmarshal(fields["dirs"], &dirs) != nil || dirs == nil {
		return nil, errors.New("invalid skill directories")
	}
	for _, dir := range dirs {
		if dir == nil || *dir == "" {
			return nil, errors.New("invalid skill directory")
		}
	}
	var enabled *bool
	if kind == "setSkillsEnabled" && (json.Unmarshal(fields["enabled"], &enabled) != nil || enabled == nil) {
		return nil, errors.New("invalid skill enabled flag")
	}
	for _, dir := range dirs {
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		live, disabled := filepath.Join(*dir, skillFile), filepath.Join(*dir, disabledSkillFile)
		switch {
		case kind == "trashSkills":
			if !skillRegular(live) && !skillRegular(disabled) {
				return nil, errors.New("missing skill install")
			}
			err = storage.TrashSkillInstall(*dir)
		case *enabled:
			if !skillRegular(live) && skillRegular(disabled) {
				err = os.Rename(disabled, live)
			}
		default:
			if skillRegular(live) {
				err = os.Rename(live, disabled)
			}
		}
		if err != nil {
			return nil, err
		}
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}

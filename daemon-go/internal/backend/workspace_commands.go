package backend

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
)

const slashLimit = 500

type slashCommand struct {
	Name        string  `json:"name"`
	Description string  `json:"description"`
	Scope       string  `json:"scope"`
	Hint        *string `json:"argument_hint"`
	Template    *string `json:"template"`
}

func (b *WorkspaceFileBackend) discoverSlashCommands(ctx context.Context, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "provider", "project_root", "binary_override")
	if err != nil {
		return nil, err
	}
	var provider, root string
	var override *string
	if err := requiredWorkspaceString(fields, "provider", &provider); err != nil {
		return nil, err
	}
	if err := requiredWorkspaceString(fields, "project_root", &root); err != nil {
		return nil, err
	}
	provider, ok := providers.CanonicalProvider(provider)
	if !ok {
		return nil, errors.New("unknown provider")
	}
	if v := fields["binary_override"]; v != nil && json.Unmarshal(v, &override) != nil {
		return nil, errors.New("invalid binary override")
	}
	var cli []slashCommand
	if b.CommandProbe != nil {
		cli = b.CommandProbe.slashCatalog(ctx, provider, root, override)
	}
	files := commandFiles{ctx: ctx, provider: provider}
	home, _ := os.UserHomeDir()
	files.scan(root, home)
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	commands := mergeSlashCommands(provider, append(files.list, cli...))
	return workspaceResult(map[string]any{"type": "slashCommands", "commands": commands})
}

type commandFiles struct {
	ctx      context.Context
	provider string
	list     []slashCommand
}

func (f *commandFiles) scan(project, home string) {
	commands := func(root, scope string, expand bool, paths ...string) {
		if root == "" {
			return
		}
		for _, path := range paths {
			f.commands(filepath.Join(root, path), scope, expand, "", 0)
		}
	}
	skills := func(root string, paths ...string) {
		if root == "" {
			return
		}
		for _, path := range paths {
			f.skills(filepath.Join(root, path))
		}
	}
	switch f.provider {
	case "claude":
		config := os.Getenv("CLAUDE_CONFIG_DIR")
		if !filepath.IsAbs(config) {
			config = ""
			if home != "" {
				config = filepath.Join(home, ".claude")
			}
		}
		commands(project, "Project", false, ".claude/commands")
		commands(config, "User", false, "commands")
		skills(project, ".claude/skills")
		skills(config, "skills")
	case "codex":
		skills(project, ".codex/skills")
		commands(home, "User", true, ".codex/prompts")
		skills(home, ".codex/skills")
	case "openCode":
		commands(project, "Project", false, ".opencode/command", ".opencode/commands")
		skills(project, ".opencode/skills", ".claude/skills")
		commands(home, "User", false, ".config/opencode/command", ".config/opencode/commands")
		skills(home, ".config/opencode/skills", ".claude/skills")
	case "cursor":
		commands(project, "Project", true, ".cursor/commands")
		skills(project, ".cursor/skills")
		commands(home, "User", true, ".cursor/commands")
		skills(home, ".cursor/skills")
	case "devin":
		skills(project, ".devin/skills")
		config, _ := os.UserConfigDir()
		skills(config, "devin/skills")
	case "fx":
		skills(project, "skills", ".opencode/skills", ".codex/skills", ".claude/skills", ".claw/skills")
		skills(home, ".fx/skills", ".config/opencode/skills", ".codex/skills", ".claude/skills", ".claw/skills")
	case "pi", "ohMyPi":
		dir, folder := ".pi", "prompts"
		if f.provider == "ohMyPi" {
			dir, folder = ".omp", "commands"
		}
		commands(project, "Project", true, dir+"/"+folder)
		skills(project, dir+"/skills")
		commands(home, "User", true, dir+"/agent/"+folder)
		skills(home, dir+"/agent/skills")
	case "amp":
		skills(home, ".config/agents/skills")
	case "copilot":
		skills(project, ".github/skills")
		skills(home, ".copilot/skills")
	}
	skills(project, ".agents/skills")
	skills(home, ".agents/skills")
	commands(project, "Project", true, ".goddard/commands", ".waku/commands")
	commands(home, "User", true, ".config/goddard/commands", ".config/waku/commands")
}

func readCommandText(path string, limit int64) (string, bool) {
	info, err := os.Stat(path)
	if err != nil || !info.Mode().IsRegular() || info.Size() > limit {
		return "", false
	}
	file, err := os.Open(path)
	if err != nil {
		return "", false
	}
	defer file.Close()
	data, err := io.ReadAll(io.LimitReader(file, limit+1))
	if err != nil || int64(len(data)) > limit || !utf8.Valid(data) {
		return "", false
	}
	return string(data), true
}

func (f *commandFiles) commands(root, scope string, expand bool, prefix string, depth int) {
	if depth > 3 || len(f.list) >= slashLimit {
		return
	}
	type child struct{ path, name string }
	var children []child
	visitSkillDir(f.ctx, root, func(path, name string, info os.FileInfo) bool {
		if info.IsDir() {
			if depth < 3 {
				children = append(children, child{path, name})
			}
			return true
		}
		stem, ok := strings.CutSuffix(name, ".md")
		if !ok {
			return true
		}
		contents, ok := readCommandText(path, 64<<10)
		if !ok {
			return true
		}
		meta, body := skillMetadata(contents)
		cmd := slashCommand{Name: prefix + stem, Scope: scope, Description: meta["description"]}
		if hint := meta["argument-hint"]; hint != "" {
			cmd.Hint = &hint
		}
		if expand {
			template := strings.TrimSpace(body)
			cmd.Template = &template
		}
		if cmd.Description == "" {
			for line := range strings.SplitSeq(body, "\n") {
				line = strings.TrimSpace(line)
				if line == "" || strings.HasPrefix(line, "#") {
					continue
				}
				if chars := []rune(line); len(chars) > 100 {
					line = string(chars[:100]) + "…"
				}
				cmd.Description = line
				break
			}
		}
		f.list = append(f.list, cmd)
		return len(f.list) < slashLimit
	})
	for i := len(children) - 1; i >= 0 && len(f.list) < slashLimit; i-- {
		entry := children[i]
		f.commands(entry.path, scope, expand, prefix+entry.name+":", depth+1)
	}
}

func (f *commandFiles) skills(dir string) {
	if len(f.list) >= slashLimit {
		return
	}
	visitSkillDir(f.ctx, dir, func(path, name string, info os.FileInfo) bool {
		if !info.IsDir() {
			return true
		}
		contents, ok := readCommandText(filepath.Join(path, "SKILL.md"), 4<<20)
		if !ok {
			return true
		}
		meta, _ := skillMetadata(contents)
		if meta["name"] != "" {
			name = meta["name"]
		}
		if f.provider == "codex" && !strings.Contains(name, ":") {
			if plugin := commandPlugin(path); plugin != "" {
				name = plugin + ":" + name
			}
		}
		f.list = append(f.list, slashCommand{Name: name, Scope: "Skill", Description: meta["description"]})
		return len(f.list) < slashLimit
	})
}

func commandPlugin(path string) string {
	dir, err := canonicalExisting(path)
	if err != nil {
		return ""
	}
	for i := 0; i <= 8; i++ {
		for _, folder := range []string{".codex-plugin", ".claude-plugin"} {
			raw, ok := readCommandText(filepath.Join(dir, folder, "plugin.json"), 4<<20)
			var manifest struct {
				Name string `json:"name"`
			}
			if ok && json.Unmarshal([]byte(raw), &manifest) == nil && strings.TrimSpace(manifest.Name) != "" {
				return strings.TrimSpace(manifest.Name)
			}
		}
		if filepath.Dir(dir) == dir {
			break
		}
		dir = filepath.Dir(dir)
	}
	return ""
}

func mergeSlashCommands(provider string, commands []slashCommand) []slashCommand {
	precedence := map[string]int{"Project": 1, "User": 2, "Skill": 3, "Builtin": 4}
	byName := map[string]slashCommand{}
	for _, c := range commands {
		if prev, ok := byName[c.Name]; !ok || precedence[c.Scope] < precedence[prev.Scope] {
			byName[c.Name] = c
		}
	}
	names := []string{"resume", "land", "side", "rename", "incognito"}
	if provider == "openCode" || provider == "codex" {
		names = append(names, "compact")
	}
	hints := map[string]string{"side": "[prompt]", "rename": "[title]"}
	for _, name := range names {
		cmd := slashCommand{Name: name, Scope: "Waku", Description: localization.Translate("commands." + name + "_description")}
		if hint := hints[name]; hint != "" {
			cmd.Hint = &hint
		}
		byName[name] = cmd
	}
	list := make([]slashCommand, 0, len(byName))
	for _, c := range byName {
		list = append(list, c)
	}
	display := map[string]int{"Project": 1, "User": 2, "Skill": 3}
	sort.Slice(list, func(i, j int) bool {
		a, b := list[i], list[j]
		if display[a.Scope] != display[b.Scope] {
			return display[a.Scope] < display[b.Scope]
		}
		return a.Name < b.Name
	})
	return list
}

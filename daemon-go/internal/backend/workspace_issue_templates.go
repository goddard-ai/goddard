package backend

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"sort"
	"strings"

	"go.yaml.in/yaml/v3"
)

type issueTemplate struct {
	Name      string   `json:"name"`
	About     *string  `json:"about,omitempty"`
	Title     string   `json:"titlePrefix,omitempty"`
	Labels    []string `json:"labels"`
	Assignees []string `json:"assignees"`
	Body      string   `json:"body"`
	Filename  string   `json:"filename"`
	URL       *string  `json:"url,omitempty"`
	Kind      string   `json:"kind"`
}

func listIssueTemplates(ctx context.Context, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "cwd")
	if err != nil {
		return nil, err
	}
	var cwd string
	if err := requiredWorkspaceString(fields, "cwd", &cwd); err != nil {
		return nil, err
	}
	dir := filepath.Join(cwd, ".github", "ISSUE_TEMPLATE")
	files, _ := os.ReadDir(dir)
	sort.SliceStable(files, func(i, j int) bool { return strings.ToLower(files[i].Name()) < strings.ToLower(files[j].Name()) })
	entries := []issueTemplate{}
	var links []issueTemplate
	blank, hasMarkdown := true, false
	for _, file := range files {
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		if !file.Type().IsRegular() {
			continue
		}
		name := file.Name()
		lower := strings.ToLower(name)
		ext := filepath.Ext(lower)
		if ext != ".md" && ext != ".yml" && ext != ".yaml" {
			continue
		}
		text, ok := readCommandText(filepath.Join(dir, name), 4<<20)
		if !ok {
			continue
		}
		if lower == "config.yml" || lower == "config.yaml" {
			blank, links = issueConfig(text, blank)
			continue
		}
		entries = append(entries, parseIssueTemplate(name, text, ext == ".md"))
		hasMarkdown = hasMarkdown || ext == ".md"
	}
	if !hasMarkdown {
		for _, location := range []string{".github", "docs", ""} {
			const name = "ISSUE_TEMPLATE.md"
			if text, ok := readCommandText(filepath.Join(cwd, location, name), 4<<20); ok {
				entries = append(entries, parseIssueTemplate(name, text, true))
				break
			}
		}
	}
	return workspaceResult(map[string]any{"type": "issueTemplates", "entries": append(entries, links...), "blank_issues_enabled": blank})
}

func parseIssueTemplate(name, text string, markdown bool) issueTemplate {
	t := issueTemplate{Filename: name, Kind: "yamlForm"}
	var fields map[string]string
	if markdown {
		values, body := skillMetadata(text)
		fields = values
		t.Body = strings.TrimSpace(body)
		t.Kind = "markdown"
	} else {
		// Form schemas belong to GitHub's renderer. The picker needs metadata only.
		fields = commandMetadata(text)
	}
	t.Name = fields["name"]
	if t.Name == "" {
		t.Name = strings.TrimSuffix(name, filepath.Ext(name))
	}
	for _, key := range []string{"about", "description"} {
		if value := fields[key]; value != "" {
			t.About = &value
		}
	}
	t.Title = fields["title"]
	t.Labels = issueNames(fields["labels"])
	t.Assignees = issueNames(fields["assignees"])
	return t
}

func issueNames(value string) []string {
	names := []string{}
	if strings.HasPrefix(value, "[") && strings.HasSuffix(value, "]") {
		value = value[1 : len(value)-1]
	}
	for item := range strings.SplitSeq(value, ",") {
		if name := strings.TrimSpace(item); name != "" {
			names = append(names, name)
		}
	}
	return names
}

func issueConfig(text string, blank bool) (bool, []issueTemplate) {
	var fields map[string]any
	if yaml.Unmarshal([]byte(text), &fields) != nil {
		return blank, nil
	}
	if enabled, ok := fields["blank_issues_enabled"].(bool); ok {
		blank = enabled
	}
	links, _ := fields["contact_links"].([]any)
	var entries []issueTemplate
	for _, link := range links {
		item, _ := link.(map[string]any)
		name, named := item["name"].(string)
		url, linked := item["url"].(string)
		if !named || !linked {
			continue
		}
		t := issueTemplate{Name: name, Kind: "contactLink", URL: &url, Labels: []string{}, Assignees: []string{}}
		if about, ok := item["about"].(string); ok {
			t.About = &about
		}
		entries = append(entries, t)
	}
	return blank, entries
}

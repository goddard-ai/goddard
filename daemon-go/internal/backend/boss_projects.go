package backend

import (
	"cmp"
	"encoding/json"
	"errors"
	"fmt"
	"path/filepath"
	"slices"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type CanonicalBossProject struct {
	ID        string `json:"id"`
	Name      string `json:"name"`
	Path      string `json:"path"`
	Temporary bool   `json:"temporary"`
}

func CanonicalBossProjects(projects []storage.Project) []CanonicalBossProject {
	catalog := make([]CanonicalBossProject, 0, len(projects))
	for _, project := range projects {
		catalog = append(catalog, CanonicalBossProject{ID: project.ID, Name: project.Name, Path: project.Path, Temporary: project.Temporary})
	}
	slices.SortFunc(catalog, func(a, b CanonicalBossProject) int {
		return cmp.Or(cmp.Compare(foldASCII(a.Name), foldASCII(b.Name)), cmp.Compare(a.Path, b.Path), cmp.Compare(a.ID, b.ID))
	})
	return catalog
}

func foldASCII(name string) string {
	return strings.Map(func(c rune) rune {
		if c >= 'A' && c <= 'Z' {
			return c + ('a' - 'A')
		}
		return c
	}, name)
}

// ResolveBossProject applies the Rust catalog's explicit and bare selectors.
func ResolveBossProject(projects []CanonicalBossProject, raw json.RawMessage) (CanonicalBossProject, error) {
	var empty CanonicalBossProject
	kind, value, err := bossProjectSelector(raw)
	if err != nil {
		return empty, err
	}
	var matches []CanonicalBossProject
	var canonical string
	if kind == "path" {
		if !filepath.IsAbs(value) {
			return empty, errors.New("select an absolute registered project root")
		}
		value = filepath.Clean(value)
		canonical, _ = filepath.EvalSymlinks(value)
	}
	for _, project := range projects {
		switch kind {
		case "id":
			if project.ID == value {
				return project, nil
			}
		case "name":
			if foldASCII(project.Name) == foldASCII(value) {
				matches = append(matches, project)
			}
		case "path":
			root := filepath.Clean(project.Path)
			resolved, err := filepath.EvalSymlinks(root)
			if root == value || (canonical != "" && err == nil && resolved == canonical) {
				matches = append(matches, project)
			}
		}
	}
	switch len(matches) {
	case 0:
		return empty, fmt.Errorf("no registered project matches %q", value)
	case 1:
		project := matches[0]
		if project.Temporary {
			return empty, fmt.Errorf("%q at %q is a temporary project registration; select by ID or register a persistent project", project.Name, project.Path)
		}
		return project, nil
	default:
		var message strings.Builder
		fmt.Fprintf(&message, "%q matches %d registered projects; choose a path or ID", value, len(matches))
		for _, project := range matches[:min(len(matches), 32)] {
			fmt.Fprintf(&message, "\n  %s — %s (id %s)", project.Name, project.Path, project.ID)
		}
		if len(matches) > 32 {
			message.WriteString("\n  …additional candidates omitted; use boss projects list")
		}
		return empty, errors.New(message.String())
	}
}

func bossProjectSelector(raw json.RawMessage) (string, string, error) {
	var text string
	if err := json.Unmarshal(raw, &text); err == nil && text != "" {
		if id, err := wireuuid.Normalize(text); err == nil {
			return "id", id, nil
		}
		if filepath.IsAbs(text) || strings.HasPrefix(text, "~") || strings.ContainsAny(text, `/\`) {
			return "path", text, nil
		}
		return "name", text, nil
	}
	fields, err := exactObject(raw, "id", "name", "path")
	if err != nil {
		return "", "", errors.New("select a project by ID, name, or path")
	}
	var kind, value string
	for field, raw := range fields {
		var candidate *string
		if err := json.Unmarshal(raw, &candidate); err != nil {
			return "", "", errors.New("project selector must be text")
		}
		if candidate == nil {
			continue
		}
		if kind != "" || *candidate == "" {
			return "", "", errors.New("set exactly one project selector")
		}
		kind, value = field, *candidate
	}
	switch kind {
	case "":
		return "", "", errors.New("set exactly one project selector")
	case "id":
		value, err = wireuuid.Normalize(value)
	}
	return kind, value, err
}

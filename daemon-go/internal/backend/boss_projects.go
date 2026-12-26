package backend

import (
	"cmp"
	"slices"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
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
	foldASCII := func(name string) string {
		return strings.Map(func(c rune) rune {
			if c >= 'A' && c <= 'Z' {
				return c + ('a' - 'A')
			}
			return c
		}, name)
	}
	slices.SortFunc(catalog, func(a, b CanonicalBossProject) int {
		return cmp.Or(cmp.Compare(foldASCII(a.Name), foldASCII(b.Name)), cmp.Compare(a.Path, b.Path), cmp.Compare(a.ID, b.ID))
	})
	return catalog
}

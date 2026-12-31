package repomap

import (
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

func TestLanguagesRefreshAndScope(t *testing.T) {
	for _, repo := range []bool{false, true} {
		t.Run(fmt.Sprint(repo), func(t *testing.T) {
			root := t.TempDir()
			if repo {
				if err := exec.Command("git", "-C", root, "init", "-q").Run(); err != nil {
					t.Fatal(err)
				}
			}
			put := func(name, data string) {
				p := filepath.Join(root, name)
				if err := os.MkdirAll(filepath.Dir(p), 0700); err != nil {
					t.Fatal(err)
				}
				if err := os.WriteFile(p, []byte(data), 0600); err != nil {
					t.Fatal(err)
				}
			}
			put("src/util.ts", "// Docs\nexport function helper(a: number): string {\n return '';\n}\n")
			put("src/app.py", "class App:\n    def run(self):\n        pass\n")
			put("src/lib.rs", "struct State {}\nimpl State {\n fn go(&self) {}\n}\n")
			put("main.go", "package main\nfunc main() {}\n")
			put("App.swift", "class App {\n func launch() {}\n}\n")
			put("src/file.tsx", "import {helper} from './util';\nexport const X = <div/>;")
			put("mod.js", "export class View {}\n")
			put(".hidden.ts", "export const hide = 1;")
			put(".gitignore", "ignored/\n")
			put("ignored/secret.ts", "export const secret = 42;")
			put(".ignore", "exclude.py\n")
			put("exclude.py", "def exclude(): pass")
			if err := os.Symlink(filepath.Join(root, "main.go"), filepath.Join(root, "link.go")); err != nil {
				t.Fatal(err)
			}
			idx, err := Scan(t.Context(), root, nil)
			if err != nil {
				t.Fatal(err)
			}
			q := Query{Query: "helper"}
			s := idx.Select(q)
			got := idx.Render(q, s, nil, "offline")
			if got.Indexed != 7 || got.Mapped != 7 || idx.incoming["src/util.ts"] != 1 {
				t.Fatalf("unexpected index %+v edges %v", got, idx.incoming)
			}
			for _, want := range []string{"export function helper", "def run(self):", "fn go(&self)", "func main()", "func launch()", "export const X", "export class View"} {
				if !strings.Contains(got.Text, want) {
					t.Fatalf("missing %s in %s", want, got.Text)
				}
			}
			if err := os.Remove(filepath.Join(root, "main.go")); err != nil {
				t.Fatal(err)
			}
			put("src/util.ts", "export function replaced() {}")
			next, err := Scan(t.Context(), root, idx)
			if err != nil {
				t.Fatal(err)
			}
			p := "src\\util.ts"
			q.Path = &p
			if err := q.Validate(); err != nil {
				t.Fatal(err)
			}
			got = next.Render(q, next.Select(q), []float64{.8}, "")
			if got.Indexed != 6 || got.Mapped != 1 || got.Ranking != "jev" || !strings.Contains(got.Text, "replaced") {
				t.Fatal(got)
			}
		})
	}
}
func TestRankAndBudget(t *testing.T) {
	idx := &Index{files: map[string]file{}}
	for j := range 115 {
		idx.files[fmt.Sprintf("sample%03d.ts", j)] = file{symbols: []symbol{{1, "export const Item = 1;", ""}}}
	}
	budget := uint64(1)
	q := Query{Query: "where is item", MaxTokens: &budget, KnownPaths: []string{"sample000.ts"}, Anchors: []string{"sample099"}}
	s := idx.Select(q)
	if s.Candidates[0].Path != "sample099.ts" || len(s.Candidates) != 96 || s.omitted != 19 {
		t.Fatal("rank or limits")
	}
	got := idx.Render(q, s, []float64{1}, "")
	if got.Tokens > 64 || !got.Truncated || got.Ranking != "localFallback" || got.Mapped == 0 {
		t.Fatal(got)
	}
	scores := make([]float64, len(s.Candidates))
	scores[1] = .5
	got = idx.Render(q, s, scores, "")
	if got.Mapped != 1 || got.Ranking != "jev" || !strings.HasPrefix(got.Text, "sample001.ts:") {
		t.Fatal(got)
	}
	for _, bad := range []string{"a/../b", "..\\a", "C:/x", "/abs"} {
		if _, err := scope(bad); err == nil {
			t.Fatalf("accepted %s", bad)
		}
	}
}

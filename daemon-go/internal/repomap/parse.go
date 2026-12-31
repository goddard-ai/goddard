// Package repomap builds bounded source maps for scoped agent queries.
package repomap

import (
	"fmt"
	"strings"
	"unicode"
	"unicode/utf8"

	swift "github.com/alexaandru/go-sitter-forest/swift"
	ts "github.com/tree-sitter/go-tree-sitter"
	golang "github.com/tree-sitter/tree-sitter-go/bindings/go"
	js "github.com/tree-sitter/tree-sitter-javascript/bindings/go"
	py "github.com/tree-sitter/tree-sitter-python/bindings/go"
	rust "github.com/tree-sitter/tree-sitter-rust/bindings/go"
	typescript "github.com/tree-sitter/tree-sitter-typescript/bindings/go"
)

type grammar struct {
	lang                                *ts.Language
	defs, containers, imports, wrappers string
}
type symbol struct {
	line               int
	signature, excerpt string
}
type file struct {
	symbols []symbol
	imports []string
}

func has(set, kind string) bool { return strings.Contains(" "+set+" ", " "+kind+" ") }

var languages = func() map[string]*grammar {
	m := map[string]*grammar{}
	register := func(exts string, g grammar) {
		for _, ext := range strings.Fields(exts) {
			m["."+ext] = &g
		}
	}
	t := grammar{ts.NewLanguage(typescript.LanguageTypescript()), "function_declaration generator_function_declaration class_declaration abstract_class_declaration interface_declaration type_alias_declaration enum_declaration lexical_declaration variable_declaration method_definition method_signature property_signature public_field_definition enum_assignment", "class_declaration abstract_class_declaration interface_declaration enum_declaration", "import_statement", "export_statement"}
	register("ts mts cts", t)
	t.lang = ts.NewLanguage(typescript.LanguageTSX())
	register("tsx", t)
	register("js jsx mjs cjs", grammar{ts.NewLanguage(js.Language()), "function_declaration generator_function_declaration class_declaration lexical_declaration variable_declaration method_definition field_definition", "class_declaration", "import_statement", "export_statement"})
	register("py pyi", grammar{ts.NewLanguage(py.Language()), "function_definition class_definition assignment", "class_definition", "import_statement import_from_statement", "decorated_definition"})
	register("rs", grammar{ts.NewLanguage(rust.Language()), "function_item function_signature_item struct_item enum_item union_item trait_item impl_item mod_item type_item const_item static_item macro_definition enum_variant", "impl_item trait_item enum_item", "mod_item use_declaration", ""})
	register("go", grammar{ts.NewLanguage(golang.Language()), "function_declaration method_declaration type_declaration", "", "import_declaration", ""})
	register("swift", grammar{ts.NewLanguage(swift.GetLanguage()), "function_declaration class_declaration struct_declaration enum_declaration protocol_declaration extension_declaration typealias_declaration init_declaration", "class_declaration struct_declaration enum_declaration protocol_declaration extension_declaration", "import_declaration", ""})
	return m
}()

func limit(s string, n int) string {
	for i := range s {
		if n == 0 {
			return s[:i]
		}
		n--
	}
	return s
}

type source struct {
	data []byte
	g    *grammar
}

func (s source) declaration(node *ts.Node, prefix string) symbol {
	start := node.StartByte()
	text := string(s.data[start:node.EndByte()])
	first, body, _ := strings.Cut(text, "\n")
	var parts []string
	before := s.data[:start]
	if len(before) > 0 && before[len(before)-1] == '\n' {
		before = before[:len(before)-1]
	}
	for len(parts) < 2 && len(before) > 0 {
		i := len(before)
		for i > 0 && before[i-1] != '\n' {
			i--
		}
		line := strings.TrimSpace(string(before[i:]))
		if !strings.HasPrefix(line, "//") && !strings.HasPrefix(line, "*") && !strings.HasPrefix(line, "#") {
			break
		}
		parts = append([]string{line}, parts...)
		before = before[:max(0, i-1)]
	}
	for n := 0; n < 2 && body != ""; n++ {
		var line string
		line, body, _ = strings.Cut(body, "\n")
		parts = append(parts, strings.TrimSpace(line))
	}
	return symbol{int(node.StartPosition().Row) + 1, prefix + strings.TrimRightFunc(first, unicode.IsSpace), limit(strings.Join(parts, " "), 240)}
}
func (s source) firstDef(n *ts.Node) *ts.Node {
	stack := []*ts.Node{n}
	for len(stack) > 0 {
		last := len(stack) - 1
		node := stack[last]
		stack = stack[:last]
		if has(s.g.defs, node.Kind()) {
			return node
		}
		for i := int(node.NamedChildCount()) - 1; i >= 0; i-- {
			stack = append(stack, node.NamedChild(uint(i)))
		}
	}
	return nil
}
func capSymbols(items []symbol, n int) []symbol {
	if len(items) <= n {
		return items
	}
	return append(items[:n:n], symbol{signature: fmt.Sprintf("… +%d more declarations", len(items)-n)})
}
func (s source) definitions(parent *ts.Node, members bool, prefix string) []symbol {
	var out []symbol
	for i := uint(0); i < parent.NamedChildCount(); i++ {
		node := parent.NamedChild(i)
		kind := node.Kind()
		if has(s.g.defs, kind) {
			item := s.declaration(node, prefix)
			prefix = ""
			if item.signature == "" || (!members && strings.HasPrefix(item.signature, "mod tests")) {
				continue
			}
			out = append(out, item)
			if !members && has(s.g.containers, kind) {
				out = append(out, capSymbols(s.definitions(node, true, ""), 10)...)
			}
		} else if members && (has("class_body interface_body enum_body enum_variant_list declaration_list object_type protocol_body block", kind) || has(s.g.wrappers, kind)) {
			out = append(out, s.definitions(node, true, "")...)
		} else if !members && has(s.g.wrappers, kind) {
			if inner := s.firstDef(node); inner != nil {
				pre := string(s.data[node.StartByte():inner.StartByte()])
				out = append(out, s.definitions(node, false, pre[strings.LastIndexByte(pre, '\n')+1:])...)
			}
		}
	}
	return out
}
func (s source) importSpecs(n *ts.Node) []string {
	var out []string
	name := ""
	stack := []*ts.Node{n}
	for len(stack) > 0 {
		last := len(stack) - 1
		node := stack[last]
		stack = stack[:last]
		switch node.Kind() {
		case "string", "interpreted_string_literal", "raw_string_literal":
			out = append(out, strings.Trim(node.Utf8Text(s.data), "\"'"))
		case "dotted_name", "relative_import", "scoped_identifier", "identifier":
			if name == "" {
				name = node.Utf8Text(s.data)
			}
		default:
			for i := uint(0); i < node.NamedChildCount(); i++ {
				stack = append(stack, node.NamedChild(i))
			}
		}
	}
	if name != "" {
		out = append(out, name)
	}
	return out
}
func parse(p *ts.Parser, g *grammar, data []byte) (file, error) {
	if !utf8.Valid(data) {
		return file{}, nil
	}
	if err := p.SetLanguage(g.lang); err != nil {
		return file{}, err
	}
	tree := p.Parse(data, nil)
	if tree == nil {
		return file{}, fmt.Errorf("source parser unavailable")
	}
	defer tree.Close()
	s := source{data, g}
	root := tree.RootNode()
	f := file{symbols: capSymbols(s.definitions(root, false, ""), 8)}
	for i := uint(0); i < root.NamedChildCount(); i++ {
		n := root.NamedChild(i)
		if has(g.imports, n.Kind()) {
			f.imports = append(f.imports, s.importSpecs(n)...)
		}
	}
	return f, nil
}

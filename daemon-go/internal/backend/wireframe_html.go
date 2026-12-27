package backend

import (
	"crypto/sha256"
	"errors"
	"fmt"
	"math"
	"regexp"
	"strconv"
	"strings"

	"golang.org/x/net/html"
)

type wireframeHTML struct {
	id, revision string
	screens      map[string]map[string]string
}

var wireframeID = regexp.MustCompile(`^[a-zA-Z0-9_.-]{1,128}$`)
var invalidWireframeID = errors.New("wireframe IDs must contain 1–128 ASCII letters, digits, dots, underscores, or hyphens")

func parseWireframeHTML(content string) (*wireframeHTML, error) {
	if len(content) > 1<<20 {
		return nil, errors.New("wireframe exceeds the 1 MiB limit")
	}
	root, err := html.Parse(strings.NewReader(content))
	if err != nil {
		return nil, err
	}
	doc := &wireframeHTML{screens: map[string]map[string]string{}, revision: fmt.Sprintf("%x", sha256.Sum256([]byte(content)))}
	meta := map[string][]map[string]string{}
	nodes := 0
	var walk func(*html.Node, int, string) error
	walk = func(n *html.Node, depth int, screen string) error {
		nodes++
		if nodes > 2000 || depth > 64 {
			return errors.New("wireframe exceeds 2000 DOM nodes or 64 nesting levels")
		}
		if n.Type == html.ElementNode {
			switch strings.ToLower(n.Data) {
			case "script", "iframe", "frame", "frameset", "object", "embed", "base", "link", "template":
				return fmt.Errorf("HTML wireframes do not support <%s> elements", n.Data)
			}
			attrs := map[string]string{}
			for _, a := range n.Attr {
				key := strings.ToLower(a.Key)
				if strings.HasPrefix(key, "on") || key == "srcdoc" || key == "http-equiv" {
					return fmt.Errorf("HTML wireframes do not support %s attributes", a.Key)
				}
				if _, exists := attrs[key]; !exists {
					attrs[key] = a.Val
				}
			}
			if n.Data == "meta" && n.Parent != nil && n.Parent.Data == "head" {
				meta[attrs["name"]] = append(meta[attrs["name"]], attrs)
			}
			if id, ok := attrs["data-wireframe-screen"]; ok {
				if screen != "" {
					return errors.New("wireframe screens cannot be nested")
				}
				if !wireframeID.MatchString(id) {
					return invalidWireframeID
				}
				if doc.screens[id] != nil {
					return fmt.Errorf("duplicate wireframe screen ID: %s", id)
				}
				if len(doc.screens) >= 64 {
					return errors.New("wireframe exceeds 64 screens")
				}
				for _, attr := range []string{"data-wireframe-width", "data-wireframe-height"} {
					if v, ok := attrs[attr]; ok {
						size, err := strconv.ParseFloat(v, 32)
						if err != nil {
							return fmt.Errorf("invalid %s: %s", attr, v)
						}
						if math.IsNaN(size) || size <= 0 || size > 16384 {
							return fmt.Errorf("%s must be finite and between 0 and 16384 pixels", attr)
						}
					}
				}
				screen = id
				name, ok := attrs["aria-label"]
				if !ok {
					name = id
				}
				doc.screens[id] = map[string]string{"": firstCharacters(name, 160)}
			}
			if id, ok := attrs["data-wireframe-id"]; ok {
				if !wireframeID.MatchString(id) {
					return invalidWireframeID
				}
				if screen == "" {
					return fmt.Errorf("anchor %s must be inside a named wireframe screen", id)
				}
				if _, dup := doc.screens[screen][id]; dup {
					return fmt.Errorf("duplicate anchor ID %s in screen %s", id, screen)
				}
				label, ok := attrs["aria-label"]
				if !ok {
					var text strings.Builder
					for child := range n.Descendants() {
						if child.Type == html.TextNode {
							text.WriteString(child.Data)
						}
					}
					label = text.String()
				}
				doc.screens[screen][id] = firstCharacters(strings.Join(strings.Fields(label), " "), 160)
			}
		}
		for child := range n.ChildNodes() {
			if err := walk(child, depth+1, screen); err != nil {
				return err
			}
		}
		return nil
	}
	if err := walk(root, 0, ""); err != nil {
		return nil, err
	}
	for _, name := range []string{"goddard-wireframe-version", "goddard-wireframe-id"} {
		if len(meta[name]) != 1 {
			return nil, fmt.Errorf("expected exactly one %s meta element in head", name)
		}
		value, ok := meta[name][0]["content"]
		if !ok {
			return nil, fmt.Errorf("missing content for %s", name)
		}
		if name == "goddard-wireframe-version" {
			if value != "1" {
				return nil, fmt.Errorf("unsupported HTML wireframe version: %s", value)
			}
		} else {
			if !wireframeID.MatchString(value) {
				return nil, invalidWireframeID
			}
			doc.id = value
		}
	}
	if len(doc.screens) == 0 {
		return nil, errors.New("HTML wireframes require at least one named screen")
	}
	return doc, nil
}

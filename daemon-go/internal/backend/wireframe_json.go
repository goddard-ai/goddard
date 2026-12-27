package backend

import (
	"encoding/json"
	"errors"
	"fmt"
	"slices"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

func validateWireframeJSON(content string) error {
	raw := []byte(content)
	if !wirejson.ValidSurrogates(raw) {
		return errors.New("malformed wireframe document: invalid Unicode")
	}
	var document struct {
		Version json.RawMessage `json:"version"`
		Name    *string         `json:"name"`
		Screens json.RawMessage `json:"screens"`
	}
	if err := json.Unmarshal(raw, &document); err != nil {
		return fmt.Errorf("malformed wireframe document: %w", err)
	}
	if len(document.Version) == 0 || string(document.Version) == "null" {
		return errors.New("malformed wireframe document: missing required `version`")
	}
	var version uint64
	if json.Unmarshal(document.Version, &version) != nil {
		return errors.New("malformed wireframe document: `version` must be a positive integer")
	}
	if version != 1 {
		return fmt.Errorf("unsupported wireframe version %d — this build reads version 1", version)
	}
	if document.Name == nil {
		return errors.New("malformed wireframe document: missing required name")
	}
	var screens []struct {
		Name          *string
		Width, Height *float32
		Root          json.RawMessage
	}
	if document.Screens != nil && (json.Unmarshal(document.Screens, &screens) != nil || screens == nil) {
		return errors.New("malformed wireframe document: invalid screens")
	}
	count := 0
	for _, screen := range screens {
		if screen.Name == nil || screen.Width == nil || screen.Height == nil {
			return errors.New("malformed wireframe document: missing screen name or dimensions")
		}
		if *screen.Width <= 0 || *screen.Height <= 0 {
			return fmt.Errorf("wireframe screen \"%s\" has invalid dimensions %v×%v", *screen.Name, *screen.Width, *screen.Height)
		}
		if err := validateWireNode(screen.Root, 0, &count); err != nil {
			return fmt.Errorf("malformed wireframe document: %w", err)
		}
		if count > 2000 {
			return fmt.Errorf("wireframe document has %d nodes, over the 2000-node limit", count)
		}
	}
	return nil
}

func validateWireNode(raw json.RawMessage, depth int, count *int) error {
	if depth > 64 {
		return errors.New("recursion limit exceeded")
	}
	var node map[string]json.RawMessage
	if json.Unmarshal(raw, &node) != nil {
		return errors.New("invalid node")
	}
	*count++
	var kind string
	if json.Unmarshal(node["type"], &kind) != nil {
		return errors.New("missing node type")
	}
	choice := func(key string, allowed ...string) bool {
		v, exists := node[key]
		if !exists {
			return true
		}
		var s string
		return json.Unmarshal(v, &s) == nil && slices.Contains(allowed, s)
	}
	number := func(v json.RawMessage) bool { var x *float32; return json.Unmarshal(v, &x) == nil && x != nil }
	text := func(key string) bool {
		v, ok := node[key]
		var str string
		return !ok || json.Unmarshal(v, &str) == nil
	}
	if !text("annotations") {
		return errors.New("invalid annotations")
	}
	if kind == "divider" {
		return nil
	}
	for _, k := range []string{"width", "height"} {
		if !choice(k, "fill", "hug") && !number(node[k]) {
			return fmt.Errorf("invalid %s", k)
		}
	}
	if kind == "text" {
		if node["text"] == nil || string(node["text"]) == "null" || !text("text") || !choice("role", "title", "body", "caption", "label") || !choice("tone", "primary", "secondary", "tertiary", "accent") || !choice("align", "start", "center", "end") {
			return errors.New("invalid wireframe text")
		}
		return nil
	}
	if kind != "frame" && kind != "rect" {
		return errors.New("unknown wireframe node type")
	}
	for _, k := range []string{"fill", "stroke"} {
		if string(node[k]) != "null" && !choice(k, "surface", "inset", "overlay", "ink", "accent") {
			return fmt.Errorf("invalid %s", k)
		}
	}
	if v := node["cornerRadius"]; v != nil && !number(v) {
		return errors.New("invalid cornerRadius")
	}
	if kind == "rect" {
		if !text("label") {
			return errors.New("invalid rectangle label")
		}
		return nil
	}
	if !choice("direction", "row", "column") || !choice("align", "start", "center", "end", "stretch") || !choice("justify", "start", "center", "end", "space_between") {
		return errors.New("invalid frame layout")
	}
	if v := node["gap"]; v != nil && !number(v) {
		return errors.New("invalid frame gap")
	}
	if v := node["padding"]; v != nil && !number(v) {
		var axes map[string]json.RawMessage
		if json.Unmarshal(v, &axes) != nil || axes == nil || axes["x"] != nil && !number(axes["x"]) || axes["y"] != nil && !number(axes["y"]) {
			return errors.New("invalid frame padding")
		}
	}
	if v := node["children"]; v != nil {
		var children []json.RawMessage
		if json.Unmarshal(v, &children) != nil || children == nil {
			return errors.New("invalid frame children")
		}
		for _, child := range children {
			if err := validateWireNode(child, depth+1, count); err != nil {
				return err
			}
		}
	}
	return nil
}

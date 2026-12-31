package providerbridge

import (
	"encoding/binary"
	"encoding/json"
	"errors"
	"io"
	"maps"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// The host writes a single length-prefixed frame before ACP initialization.
// Consume exactly the frame so no buffered ACP messages are lost.
func bridgeMCP(args []string, stdin io.Reader) (storage.MCPLaunch, []string, error) {
	var m storage.MCPLaunch
	if len(args) == 0 || args[0] != "--mcp-stdin" {
		return m, args, nil
	}
	invalid := errors.New("invalid bridge MCP configuration")
	var size uint32
	if binary.Read(stdin, binary.BigEndian, &size) != nil || size == 0 || size > 1<<20 {
		return m, nil, invalid
	}
	data := make([]byte, size)
	if _, err := io.ReadFull(stdin, data); err != nil || json.Unmarshal(data, &m) != nil || !m.Configured() {
		return storage.MCPLaunch{}, nil, invalid
	}
	for id, endpoint := range m.HTTP {
		port, err := strconv.ParseUint(strings.TrimSuffix(strings.TrimPrefix(endpoint, "http://127.0.0.1:"), "/mcp/"+id), 10, 16)
		if err != nil || port == 0 || endpoint != "http://127.0.0.1:"+strconv.FormatUint(port, 10)+"/mcp/"+id || id == "" || strings.ContainsAny(id, "/?#%") || m.ProxyToken == "" || strings.ContainsAny(m.ProxyToken, "\r\n") {
			return storage.MCPLaunch{}, nil, invalid
		}
	}
	return m, args[1:], nil
}

func (c *streamSession) registerOpenCodeMCP(cwd string) {
	m := c.oc.mcp
	for _, id := range slices.Sorted(maps.Keys(m.HTTP)) {
		path := "/api/experimental/mcp/goddard_" + url.PathEscape(id) + "?" + url.Values{"location[directory]": {cwd}}.Encode()
		config := object{"type": "remote", "enabled": true, "url": m.HTTP[id], "headers": object{"Authorization": "Bearer " + m.ProxyToken}}
		// Each registration is best effort and scoped to the session directory.
		_, _ = c.openCodeRequest(http.MethodPut, path, object{"config": config})
	}
	c.oc.mcp = storage.MCPLaunch{}
}

// JSON is a YAML subset. Encoding the overlay as data also keeps commands,
// arguments and environment values from introducing new plugin entries.
func deepSeekPatch(m storage.MCPLaunch) (string, func(), error) {
	var rows []object
	add := func(id string, config object) {
		name := "goddard_" + id
		config["serverName"] = name
		rows = append(rows, object{"id": name, "name": "@deepseek-ai/dsh-mcp-client", "config": config})
	}
	for _, id := range slices.Sorted(maps.Keys(m.HTTP)) {
		add(id, object{"transport": "streamable-http", "url": m.HTTP[id], "headers": object{"Authorization": "Bearer " + m.ProxyToken}})
	}
	for _, s := range m.Stdio {
		env := s.Env
		if env == nil {
			env = map[string]string{}
		}
		add(s.ID, object{"transport": "stdio", "command": s.Command, "args": append([]string{}, s.Args...), "env": env})
	}
	raw, err := json.Marshal(rows)
	if err != nil {
		return "", nil, err
	}
	dir, err := os.MkdirTemp("", "goddard-dsh-mcp-*")
	if err != nil {
		return "", nil, err
	}
	cleanup := func() { _ = os.RemoveAll(dir) }
	path := filepath.Join(dir, "patch.yaml")
	if err = os.WriteFile(path, raw, 0600); err != nil {
		cleanup()
		return "", nil, err
	}
	return path, cleanup, nil
}

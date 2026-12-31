module github.com/goddard-ai/goddard/daemon-go

go 1.24.0

require github.com/gorilla/websocket v1.5.3

require github.com/mattn/go-sqlite3 v1.14.55

require (
	github.com/creack/pty v1.1.24
	github.com/goddard-ai/goddard/db/migrations v0.0.0
	github.com/pelletier/go-toml/v2 v2.4.3
	go.yaml.in/yaml/v3 v3.0.6
)

require (
	github.com/alexaandru/go-sitter-forest/swift v1.9.5
	github.com/tree-sitter/go-tree-sitter v0.25.0
	github.com/tree-sitter/tree-sitter-go v0.25.0
	github.com/tree-sitter/tree-sitter-javascript v0.25.0
	github.com/tree-sitter/tree-sitter-python v0.25.0
	github.com/tree-sitter/tree-sitter-rust v0.24.2
	github.com/tree-sitter/tree-sitter-typescript v0.23.2
	golang.org/x/net v0.48.0
	golang.org/x/sys v0.39.0
)

require github.com/mattn/go-pointer v0.0.1 // indirect

replace github.com/goddard-ai/goddard/db/migrations => ../db/migrations

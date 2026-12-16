package storage

import "testing"

func TestStableCommandOutputNormalization(t *testing.T) {
	for _, tc := range []struct{ name, input, want string }{
		{"streams", `{"stdout":" out ","stderr":" err "}`, "out\nerr"},
		{"nested", `{"type":"toolResult","content":[{"type":"image","data":"abc"},{"type":"text","text":" hello "},{"other":2}]}`, "hello\n\n{\n  \"other\": 2\n}"},
		{"structured", `{"structuredContent":{"z":1,"a":"<x>"},"stdout":"ignored"}`, "{\n  \"z\": 1,\n  \"a\": \"<x>\"\n}"},
		{"wrapped string", `{"output":"{\"stdout\":\"yes\"}","isError":false}`, "yes"},
		{"images only", `{"content":[{"type":"file","mimeType":"image/png"}]}`, ""},
		{"ordinary json", `{"type":"custom","output":"leave"}`, `{"type":"custom","output":"leave"}`},
		{"plain", "  plain text  ", "plain text"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if got := normalizeStableCommandOutput(tc.input); got != tc.want {
				t.Fatalf("got %q, want %q", got, tc.want)
			}
		})
	}
}

package backend

import (
	"encoding/binary"
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/whistle"
)

func TestWhistleCommandAuthority(t *testing.T) {
	root := t.TempDir()
	b := &DictationBackend{Model: whistle.New(root, root)}
	for _, kind := range []string{"downloadWhistleModel", "getWhistleStatus", "transcribe"} {
		command, _ := json.Marshal(map[string]string{"type": kind})
		if _, err := b.Handle(t.Context(), transport.Request{Command: command}, "agent"); err == nil {
			t.Fatal("agent authority accepted")
		}
	}
	for _, pcm := range []string{"[null]", "[32768]", "[-32769]", "[0.5]", "null"} {
		command := json.RawMessage(`{"type":"transcribe","pcm":` + pcm + `}`)
		if _, err := b.Handle(t.Context(), transport.Request{Command: command}, ""); err == nil || err.Error() != "invalid Whistle audio samples" {
			t.Fatal(pcm, err)
		}
	}
}

func TestWhistleAgainstRust(t *testing.T) {
	root := t.TempDir()
	model := whistle.New(root, root)
	if available, _ := model.Status(); !available {
		t.Skip("requires native Needle")
	}
	goClient, rustClient := worktreeOracleClientsIn(t, &DictationBackend{Model: model}, root)
	request := nativeRequester(t)
	compare := func(id int, cmd map[string]any) map[string]any {
		t.Helper()
		got, want := request(goClient, id, cmd), request(rustClient, id, cmd)
		if !reflect.DeepEqual(got, want) {
			t.Fatal("transcription response differs from Rust")
		}
		return got
	}
	compare(6300, map[string]any{"type": "getWhistleStatus"})
	path := os.Getenv("GODDARD_TEST_WHISTLE_MODEL")
	if path == "" {
		t.Skip("supply the pinned test model")
	}
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	if err = os.MkdirAll(filepath.Join(root, "whistle"), 0700); err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(filepath.Join(root, "whistle", "whistle.cact"), data, 0600); err != nil {
		t.Fatal(err)
	}
	if _, ok := model.Status(); !ok {
		t.Fatal("invalid test model")
	}
	compare(6301, map[string]any{"type": "getWhistleStatus"})
	compare(6302, map[string]any{"type": "transcribe", "pcm": make([]int16, 16000), "language": "en", "keywords": "Goddard"})

	if fixture := os.Getenv("GODDARD_TEST_WHISTLE_PCM"); fixture != "" {
		data, err := os.ReadFile(fixture)
		if err != nil {
			t.Fatal(err)
		}
		pcm := make([]int16, len(data)/2)
		if _, err := binary.Decode(data, binary.LittleEndian, pcm); err != nil {
			t.Fatal(err)
		}
		result := compare(6303, map[string]any{"type": "transcribe", "pcm": pcm, "language": "en"})
		if result["text"] == "" || len(result["words"].([]any)) == 0 {
			t.Fatal("speech yielded no words")
		}
	}
}

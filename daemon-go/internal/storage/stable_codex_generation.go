package storage

import (
	"encoding/base64"
	"encoding/json"
	"io"
	"os"
	"path/filepath"
)

func codexGenerationActivity(raw json.RawMessage, complete bool) (map[string]any, error) {
	item, err := strictFields(raw, "id", "result", "savedPath", "cwd", "path", "status", "success", "error", "exitCode")
	if err != nil {
		return nil, err
	}
	source, _ := saveStringPointer(item, "id")
	var detail *string
	for _, key := range []string{"cwd", "path", "status"} {
		if detail, _ = saveStringPointer(item, key); detail != nil {
			break
		}
	}
	var exit int64
	_ = json.Unmarshal(item["exitCode"], &exit)
	failed := jsonString(item["status"]) == "failed" || string(item["success"]) == "false" || saveNonNull(item["error"]) || exit != 0
	activity := map[string]any{"source_id": source, "kind": "tool", "title": "Image Generation", "tool_name": "image_gen", "detail": detail, "complete": complete, "failed": failed}
	data := jsonString(item["result"])
	if path := jsonString(item["savedPath"]); data == "" && path != "" {
		data = codexSavedGeneration(path)
	}
	if data != "" {
		activity["image_urls"] = []string{"data:image/png;base64," + data}
	}
	return activity, nil
}

// Only read attachments in the provider's generation directory. A savedPath
// from a replayed notification must not expose arbitrary daemon files.
func codexSavedGeneration(path string) string {
	const limit = 32 << 20
	home := os.Getenv("CODEX_HOME")
	if home == "" {
		user, err := os.UserHomeDir()
		if err != nil {
			return ""
		}
		home = filepath.Join(user, ".codex")
	}
	dir := filepath.Join(home, "generated_images")
	relative, err := filepath.Rel(dir, path)
	if err != nil || !filepath.IsAbs(dir) || !filepath.IsLocal(relative) {
		return ""
	}
	root, err := os.OpenRoot(dir)
	if err != nil {
		return ""
	}
	defer root.Close()
	info, err := root.Lstat(relative)
	if err != nil || !info.Mode().IsRegular() || info.Size() == 0 || info.Size() > limit {
		return ""
	}
	file, err := root.OpenFile(relative, os.O_RDONLY|generationReadFlags, 0)
	if err != nil {
		return ""
	}
	defer file.Close()
	opened, err := file.Stat()
	if err != nil || !os.SameFile(info, opened) {
		return ""
	}
	data, err := io.ReadAll(io.LimitReader(file, limit+1))
	if err != nil || len(data) == 0 || len(data) > limit {
		return ""
	}
	return base64.StdEncoding.EncodeToString(data)
}

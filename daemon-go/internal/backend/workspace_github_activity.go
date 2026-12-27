package backend

import (
	"context"
	"encoding/json"
	"strings"
)

const releaseFields = "tagName,name,isDraft,isPrerelease,publishedAt"
const runFields = "databaseId,name,displayTitle,status,conclusion,headBranch,createdAt,attempt"

type ghAsset struct {
	Name *string `json:"name"`
	Size *uint64 `json:"size"`
}
type ghRelease struct {
	Tag        *string   `json:"tagName"`
	Name       *string   `json:"name"`
	Draft      *bool     `json:"isDraft"`
	Prerelease *bool     `json:"isPrerelease"`
	Published  *string   `json:"publishedAt"`
	Body       *string   `json:"body"`
	Assets     []ghAsset `json:"assets"`
}

func (r *ghRelease) UnmarshalJSON(data []byte) error {
	type raw ghRelease
	r.Assets = []ghAsset{}
	if json.Unmarshal(data, (*raw)(r)) != nil || r.Name == nil || r.Tag == nil || r.Draft == nil || r.Prerelease == nil || r.Assets == nil {
		return missingGHField(data, "tagName", "name", "isDraft", "isPrerelease")
	}
	for _, a := range r.Assets {
		if a.Name == nil || a.Size == nil {
			return ghParseError("release")
		}
	}
	return nil
}

type ghStep struct {
	Name       *string `json:"name"`
	Status     *string `json:"status"`
	Conclusion *string `json:"conclusion"`
}
type ghJob struct {
	ghStep
	Steps []ghStep `json:"steps"`
}
type ghRun struct {
	ID         *uint64 `json:"databaseId"`
	Name       *string `json:"name"`
	Title      *string `json:"displayTitle"`
	Status     *string `json:"status"`
	Conclusion *string `json:"conclusion"`
	Head       *string `json:"headBranch"`
	Created    *string `json:"createdAt"`
	Attempt    *uint64 `json:"attempt"`
	Jobs       []ghJob `json:"jobs"`
	Log        *string `json:"failedLog"`
}

func (r *ghRun) UnmarshalJSON(data []byte) error {
	type raw ghRun
	r.Jobs = []ghJob{}
	if json.Unmarshal(data, (*raw)(r)) != nil || r.ID == nil || r.Name == nil || r.Title == nil || r.Status == nil || r.Attempt == nil || r.Jobs == nil {
		return missingGHField(data, "databaseId", "name", "displayTitle", "status", "attempt")
	}
	for i, job := range r.Jobs {
		if job.Name == nil || job.Status == nil {
			return ghParseError("run")
		}
		if job.Steps == nil {
			r.Jobs[i].Steps = []ghStep{}
		}
		for _, step := range job.Steps {
			if step.Name == nil || step.Status == nil {
				return ghParseError("run")
			}
		}
	}
	return nil
}

// Logs are unbounded. Retain only the final 256 KiB while the CLI streams.
type ghLogTail struct {
	data    []byte
	clipped bool
}

func (w *ghLogTail) Write(p []byte) (int, error) {
	const limit = 256 << 10
	n := len(p)
	if len(w.data)+n > limit {
		w.clipped = true
		if n >= limit {
			w.data = append(w.data[:0], p[n-limit:]...)
			return n, nil
		}
		w.data = w.data[len(w.data)+n-limit:]
	}
	w.data = append(w.data, p...)
	return n, nil
}
func (c ghClient) workflowRun(ctx context.Context, id string) (json.RawMessage, error) {
	var run *ghRun
	if _, err := c.read(ctx, &run, "run", "view", id, "--json", runFields+",jobs"); err != nil {
		return nil, err
	}
	if run != nil && run.Conclusion != nil && *run.Conclusion == "failure" {
		var log ghLogTail
		if _, err := c.run(ctx, &log, "run", "view", id, "--log-failed"); err == nil {
			text := strings.ToValidUTF8(string(log.data), "�")
			if log.clipped {
				text = "… earlier failed-log output omitted in Goddard\n" + text
			}
			if strings.TrimSpace(text) != "" {
				run.Log = &text
			}
		}
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	return workspaceResult(map[string]any{"type": "gitHubWorkflowRun", "detail": run})
}

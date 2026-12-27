package storage

import "encoding/json"

const maxAutomationTerminalRuns = 50

// trimAutomationRuns never drops an active run or the newest scheduled
// occurrence, which is the durable boundary against schedule replay.
func trimAutomationRuns(rows []json.RawMessage, automationID string) ([]json.RawMessage, error) {
	runs := make([]StoredAutomationRun, len(rows))
	watermark := -1
	for i, raw := range rows {
		run := &runs[i]
		if err := json.Unmarshal(raw, run); err != nil {
			return nil, err
		}
		if run.AutomationID == automationID && run.Trigger == "scheduled" &&
			(watermark < 0 || run.ScheduledFor > runs[watermark].ScheduledFor) {
			watermark = i
		}
	}
	budget := maxAutomationTerminalRuns
	if watermark >= 0 {
		budget--
	}
	kept := make([]json.RawMessage, 0, len(rows))
	for i, row := range rows {
		run := runs[i]
		if run.AutomationID != automationID || i == watermark || !terminalAutomationRun(run.Status) {
			kept = append(kept, row)
		} else if budget > 0 {
			kept = append(kept, row)
			budget--
		}
	}
	return kept, nil
}

func terminalAutomationRun(status string) bool {
	switch status {
	case "completed", "failed", "skippedPrecheck", "skippedMissed", "skippedUnavailable":
		return true
	default:
		return false
	}
}

// Terminal reports whether the run can no longer dispatch work.
func (r StoredAutomationRun) Terminal() bool { return terminalAutomationRun(r.Status) }

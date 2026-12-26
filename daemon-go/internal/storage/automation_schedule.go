package storage

import (
	"encoding/json"
	"errors"
	"strings"
	"time"
)

func nextAutomationRun(raw json.RawMessage, timezone string, after time.Time) (time.Time, error) {
	var schedule struct {
		Kind, Expression        string
		Hour, Minute, DayOfWeek *int
	}
	if err := json.Unmarshal(raw, &schedule); err != nil {
		return time.Time{}, err
	}
	zone := time.Local
	if name := strings.TrimSpace(timezone); name != "" {
		var err error
		zone, err = time.LoadLocation(name)
		if err != nil {
			return time.Time{}, err
		}
	}
	if schedule.Kind == "cron" {
		cron, err := compileAutomationCron(schedule.Expression)
		if err != nil {
			return time.Time{}, err
		}
		return cron.next(zone, after)
	}
	valid := func(field *int, max int) bool { return field != nil && *field >= 0 && *field < max }
	if !valid(schedule.Minute, 60) ||
		(schedule.Kind != "hourly" && !valid(schedule.Hour, 24)) ||
		(schedule.Kind == "weekly" && !valid(schedule.DayOfWeek, 7)) {
		return time.Time{}, errors.New("automation schedule fields are out of range")
	}
	switch schedule.Kind {
	case "hourly", "daily", "weekdays", "weekly":
	default:
		return time.Time{}, errors.New("unknown automation schedule")
	}
	// Iterate actual instants so nonexistent wall-clock times are skipped and
	// both offsets of a repeated local time remain eligible.
	for instant, limit := after.Truncate(time.Minute).Add(time.Minute), after.Add(8*24*time.Hour); !instant.After(limit); instant = instant.Add(time.Minute) {
		local := instant.In(zone)
		if local.Minute() != *schedule.Minute || (schedule.Kind != "hourly" && local.Hour() != *schedule.Hour) {
			continue
		}
		day := local.Weekday()
		if schedule.Kind == "weekdays" && (day == time.Saturday || day == time.Sunday) {
			continue
		}
		if schedule.Kind == "weekly" && day != time.Weekday(*schedule.DayOfWeek) {
			continue
		}
		return instant, nil
	}
	return time.Time{}, errors.New("no upcoming automation occurrence")
}

package storage

import (
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"time"
)

func compileAutomationSchedule(raw json.RawMessage, timezone string) (automationCron, *time.Location, error) {
	var schedule struct {
		Kind, Expression        string
		Hour, Minute, DayOfWeek *int
	}
	if err := json.Unmarshal(raw, &schedule); err != nil {
		return automationCron{}, nil, err
	}
	zone := time.Local
	if name := strings.TrimSpace(timezone); name != "" {
		var err error
		zone, err = time.LoadLocation(name)
		if err != nil {
			return automationCron{}, nil, err
		}
	}
	if schedule.Kind != "cron" {
		valid := func(field *int, max int) bool { return field != nil && *field >= 0 && *field < max }
		if !valid(schedule.Minute, 60) ||
			(schedule.Kind != "hourly" && !valid(schedule.Hour, 24)) ||
			(schedule.Kind == "weekly" && !valid(schedule.DayOfWeek, 7)) {
			return automationCron{}, nil, errors.New("automation schedule fields are out of range")
		}
		switch schedule.Kind {
		case "hourly":
			schedule.Expression = fmt.Sprintf("0 %d * * * *", *schedule.Minute)
		case "daily":
			schedule.Expression = fmt.Sprintf("0 %d %d * * *", *schedule.Minute, *schedule.Hour)
		case "weekdays":
			schedule.Expression = fmt.Sprintf("0 %d %d * * 2-6", *schedule.Minute, *schedule.Hour)
		case "weekly":
			schedule.Expression = fmt.Sprintf("0 %d %d * * %d", *schedule.Minute, *schedule.Hour, *schedule.DayOfWeek+1)
		default:
			return automationCron{}, nil, errors.New("unknown automation schedule")
		}
	}
	cron, err := compileAutomationCron(schedule.Expression)
	return cron, zone, err
}

func nextAutomationRun(raw json.RawMessage, timezone string, after time.Time) (time.Time, error) {
	cron, zone, err := compileAutomationSchedule(raw, timezone)
	if err != nil {
		return time.Time{}, err
	}
	return cron.next(zone, after)
}

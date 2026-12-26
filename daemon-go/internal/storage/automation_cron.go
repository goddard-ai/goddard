package storage

import (
	"errors"
	"fmt"
	"slices"
	"strconv"
	"strings"
	"time"
)

type automationCron struct {
	second, minute, hour, day, month, weekday, year []int
}

func compileAutomationCron(expression string) (automationCron, error) {
	var schedule automationCron
	fields := strings.Fields(expression)
	if len(fields) == 5 {
		fields = append([]string{"0"}, fields...)
	}
	if len(fields) == 6 {
		fields = append(fields, "*")
	}
	if len(fields) != 7 {
		return schedule, errors.New("cron expressions take five to seven fields")
	}
	units := []struct {
		target   *[]int
		min, max int
		names    string
		optional bool
	}{
		{&schedule.second, 0, 59, "", false},
		{&schedule.minute, 0, 59, "", false},
		{&schedule.hour, 0, 23, "", false},
		{&schedule.day, 1, 31, "", true},
		{&schedule.month, 1, 12, "january february march april may june july august september october november december", false},
		{&schedule.weekday, 1, 7, "sunday monday tuesday wednesday thursday friday saturday", true},
		{&schedule.year, 1970, 2100, "", false},
	}
	for i, unit := range units {
		values, err := cronField(fields[i], unit.min, unit.max, unit.names, unit.optional)
		if err != nil {
			return schedule, fmt.Errorf("invalid cron field %d: %w", i+1, err)
		}
		*unit.target = values
	}
	return schedule, nil
}

func cronField(field string, minValue, maxValue int, names string, optional bool) ([]int, error) {
	parse := func(text string) (int, error) {
		if value, err := strconv.Atoi(text); err == nil {
			if value >= minValue && value <= maxValue && !strings.HasPrefix(text, "+") {
				return value, nil
			}
			return 0, errors.New("value out of range")
		}
		text = strings.ToLower(text)
		for i, name := range strings.Fields(names) {
			if text == name || text == name[:3] || (name == "tuesday" && text == "tues") {
				return i + minValue, nil
			}
		}
		return 0, errors.New("unknown value")
	}
	seen := make([]bool, maxValue-minValue+1)
	for _, item := range strings.Split(field, ",") {
		base, stepText, stepped := strings.Cut(item, "/")
		step := 1
		if stepped {
			var err error
			step, err = strconv.Atoi(stepText)
			if err != nil || step <= 0 || step > maxValue || strings.HasPrefix(stepText, "+") {
				return nil, errors.New("invalid step")
			}
		}
		first, last := minValue, maxValue
		if base != "*" && !(optional && base == "?") {
			start, end, ranged := strings.Cut(base, "-")
			_, numericStart := strconv.Atoi(start)
			_, numericEnd := strconv.Atoi(end)
			if (ranged && (numericStart == nil) != (numericEnd == nil)) || (!ranged && stepped && numericStart != nil) {
				return nil, errors.New("invalid named cron step or range")
			}
			var err error
			first, err = parse(start)
			if err != nil {
				return nil, err
			}
			if ranged {
				last, err = parse(end)
				if err != nil || first > last {
					return nil, errors.New("invalid range")
				}
			} else if !stepped {
				last = first
			}
		}
		for value := first; value <= last; value += step {
			seen[value-minValue] = true
		}
	}
	values := make([]int, 0, len(seen))
	for i, present := range seen {
		if present {
			values = append(values, i+minValue)
		}
	}
	return values, nil
}

// next searches calendar dates before clock fields. Each applicable zone
// interval maps the date's requested wall-clock times to actual instants.
func (schedule automationCron) next(zone *time.Location, after time.Time) (time.Time, error) {
	y, m, d := after.In(zone).Date()
	day := time.Date(y, m, d, 0, 0, 0, 0, time.UTC)
	for ; day.Year() <= 2100; day = day.AddDate(0, 0, 1) {
		if !slices.Contains(schedule.year, day.Year()) || !slices.Contains(schedule.month, int(day.Month())) ||
			!slices.Contains(schedule.day, day.Day()) || !slices.Contains(schedule.weekday, int(day.Weekday())+1) {
			continue
		}
		limit := day.Add(48 * time.Hour)
		for interval := day.Add(-24 * time.Hour); interval.Before(limit); {
			local := interval.In(zone)
			_, offset := local.Zone()
			_, end := local.ZoneBounds()
			origin := day.Add(-time.Duration(offset) * time.Second)
			for _, hour := range schedule.hour {
				for _, minute := range schedule.minute {
					for _, second := range schedule.second {
						candidate := origin.Add(time.Duration(hour*3600+minute*60+second) * time.Second)
						if candidate.After(after) && !candidate.Before(interval) && (end.IsZero() || candidate.Before(end)) {
							return candidate, nil
						}
					}
				}
			}
			if end.IsZero() {
				break
			}
			interval = end
		}
	}
	return time.Time{}, errors.New("no upcoming automation occurrence")
}

// latest returns the most recent matching instant, including the boundary.
// Searching days in reverse collapses missed occurrences without iterating
// every second the daemon was offline.
func (schedule automationCron) latest(zone *time.Location, before time.Time) (time.Time, bool) {
	y, m, d := before.In(zone).Date()
	day := time.Date(y, m, d, 0, 0, 0, 0, time.UTC)
	for ; day.Year() >= 1970; day = day.AddDate(0, 0, -1) {
		if !slices.Contains(schedule.year, day.Year()) || !slices.Contains(schedule.month, int(day.Month())) ||
			!slices.Contains(schedule.day, day.Day()) || !slices.Contains(schedule.weekday, int(day.Weekday())+1) {
			continue
		}
		var latest time.Time
		for interval, limit := day.Add(-24*time.Hour), day.Add(48*time.Hour); interval.Before(limit); {
			local := interval.In(zone)
			_, offset := local.Zone()
			_, end := local.ZoneBounds()
			origin := day.Add(-time.Duration(offset) * time.Second)
			// The first hit in each interval is its latest matching instant.
		search:
			for _, hour := range slices.Backward(schedule.hour) {
				for _, minute := range slices.Backward(schedule.minute) {
					for _, second := range slices.Backward(schedule.second) {
						candidate := origin.Add(time.Duration(hour*3600+minute*60+second) * time.Second)
						if !candidate.After(before) && !candidate.Before(interval) && (end.IsZero() || candidate.Before(end)) {
							if candidate.After(latest) {
								latest = candidate
							}
							break search
						}
					}
				}
			}
			if end.IsZero() {
				break
			}
			interval = end
		}
		if !latest.IsZero() {
			return latest, true
		}
	}
	return time.Time{}, false
}

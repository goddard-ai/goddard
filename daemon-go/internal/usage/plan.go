package usage

import "fmt"

func OpenAIPlanLabel(tier any) any {
	var plan any
	if value, ok := tier.(string); ok {
		switch value {
		case "free", "free_workspace", "guest":
			plan = "Free"
		case "go":
			plan = "Go"
		case "plus":
			plan = "Plus"
		case "pro":
			plan = "Pro (20x)"
		case "prolite", "pro_lite":
			plan = "Pro (5x)"
		case "team":
			plan = "Team"
		case "business", "self_serve_business_usage_based":
			plan = "Business"
		case "enterprise", "ent26", "enterprise_cbp_usage_based":
			plan = "Enterprise"
		case "edu", "education", "k12":
			plan = "Edu"
		}
	}
	return plan
}

func WindowLabel(minutes int64, valid bool) (string, map[string]any) {
	if !valid || minutes <= 0 {
		return "Usage limit", map[string]any{"key": "usage.usage_limit"}
	}
	if minutes == 7*24*60 {
		return "Weekly limit", map[string]any{"key": "usage.weekly_limit"}
	}
	unit, key, suffix := int64(60), "usage.hour_limit", "-hour limit"
	if minutes >= 24*60 {
		unit, key, suffix = 24*60, "usage.day_limit", "-day limit"
	}
	count := minutes / unit
	if minutes%unit != 0 {
		count++
	}
	value := fmt.Sprint(count)
	return value + suffix, map[string]any{"key": key, "args": map[string]string{"count": value}}
}

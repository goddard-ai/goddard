package usage

import (
	"encoding/json"
	"strconv"
	"strings"
)

func GrokBilling(body object) (object, error) {
	config := nested(body, "config")
	if config == nil {
		config = body
	}
	tier, ok := body["subscription_tier"]
	if !ok {
		tier = config["subscription_tier"]
	}
	var label any
	if name, ok := tier.(string); ok && strings.TrimSpace(name) != "" {
		label = strings.TrimSpace(name)
	}
	percent, hasPercent := config["creditUsagePercent"].(float64)
	if !hasPercent {
		if limit, ok := nested(config, "monthlyLimit")["val"].(float64); ok && limit > 0 {
			used, _ := nested(config, "usage", "totalUsed")["val"].(float64)
			percent, hasPercent = used*100/limit, true
		}
	}
	rows := []object{}
	if hasPercent {
		period := nested(config, "currentPeriod")
		key := "monthly_limit"
		switch kind := str(period, "type"); {
		case strings.Contains(kind, "WEEKLY"):
			key = "weekly_limit"
		case strings.Contains(kind, "DAILY"):
			key = "daily_limit"
		}
		end, ok := config["billingPeriodEnd"]
		if !ok {
			end, ok = period["end"]
		}
		if !ok {
			end = nested(config, "billingCycle")["billingPeriodEnd"]
		}
		reset, _ := end.(string)
		rows = appendPlanWindow(rows, json.Number(strconv.FormatFloat(percent, 'g', -1, 64)), reset, key, nil)
	}
	if label == nil && len(rows) == 0 {
		return nil, planError("grok_no_billing_data")
	}
	return object{"planLabel": label, "windows": rows}, nil
}

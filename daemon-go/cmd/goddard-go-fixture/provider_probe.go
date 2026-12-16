package main

// These are the English strings from locales/app.yml used by the isolated
// fixture's provider catalog. The production daemon still needs its locale
// catalog and runtime language selection wired into provider discovery.
var fixtureProviderTranslations = map[string]string{
	"model_option.low": "Low", "model_option.medium": "Medium", "model_option.high": "High", "model_option.extra_high": "Extra High", "model_option.max": "Max", "model_option.ultra": "Ultra", "model_option.ultracode": "Ultracode", "model_option.context_200k": "200K", "model_option.context_1m": "1M", "model_option.auto": "Auto", "model_option.fast": "Fast", "model_option.amp_fast_description": "Use Amp's faster serving tier at a higher usage rate", "model_option.fast_description": "Faster responses at a higher usage rate",
	"agent_preset.standard": "Standard mode", "agent_preset.code": "Code mode", "agent_preset.minimal": "Minimal mode", "agent_preset.creator": "Creator mode",
	"agent_preset.standard_description": "Full coding agent with file editing, shell, file and web search, skills, planning, goals, subagents, and workflows.",
	"agent_preset.code_description":     "All Standard mode capabilities, with tools exposed through the Code Mode SDK so the model can combine multi-step operations in one TypeScript program.",
	"agent_preset.minimal_description":  "Two-tool coding agent with persistent bash and str_replace_editor.",
	"agent_preset.creator_description":  "Built for creating custom agent presets, with all Standard mode capabilities plus runtime inspection, plugin experiments, and preset-authoring guidance.",
}

func fixtureProviderTranslation(key string) string {
	if value, ok := fixtureProviderTranslations[key]; ok {
		return value
	}
	return key
}

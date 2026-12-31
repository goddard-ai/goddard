package boss

type PlanRequest struct {
	Title, PlanFile, Prompt          string
	Provider, Model, ReasoningEffort *string
}

package boss

type PlanRequest struct {
	Title, PlanFile, Prompt          string
	Provider, Model, ReasoningEffort *string
}

// EmployeeLaunch identifies the route actually bound for the first prompt.
type EmployeeLaunch struct {
	Runtime, Workspace, Brief string
	Provisioned               bool
}

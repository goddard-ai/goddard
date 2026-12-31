package boss

type DeliverableOperation struct {
	Kind, ID, Path   string
	Name             *string
	Reference, Value bool
}

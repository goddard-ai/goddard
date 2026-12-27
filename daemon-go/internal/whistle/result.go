package whistle

type Word struct {
	Word        string  `json:"word"`
	Start       float32 `json:"start"`
	End         float32 `json:"end"`
	Probability float32 `json:"probability"`
}
type Result struct {
	Text     string `json:"text"`
	Language string `json:"language"`
	Words    []Word `json:"words"`
}

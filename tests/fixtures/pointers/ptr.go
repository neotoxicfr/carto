package p

func onA() {}
func onB() {}
func onC() {}

func Wire() []func() {
	f := onA
	var g = onB
	return []func(){f, g, onC}
}

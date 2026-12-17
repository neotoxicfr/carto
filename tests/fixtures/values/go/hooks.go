package hooks

func onStart(list []int, log func(string)) func() int {
	total := 0
	for _, v := range list {
		total += v
	}
	log("start")
	return func() int {
		return total * 2
	}
}

func onStop(list []int, log func(string)) func() int {
	total := 0
	for _, v := range list {
		total += v
	}
	log("stop")
	return func() int {
		if total > 10 {
			for i := 0; i < total; i++ {
				total -= i
			}
		}
		return total
	}
}

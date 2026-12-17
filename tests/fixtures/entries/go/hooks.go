package main

import "C"

//export goCallback
func goCallback() int {
	return 1
}

func Unused() int {
	return 2
}

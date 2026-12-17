package main

import (
	"fmt"

	"example.com/demo/alpha"
	b "example.com/demo/beta"
)

func main() {
	alpha.Render()
	b.Render()
	fmt.Println()
}

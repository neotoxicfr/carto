package shape

type Shape interface {
	Area() float64
}

type Sq struct{}

func (s Sq) Area() float64 { return 1 }

func (s Sq) Unused() int { return 2 }

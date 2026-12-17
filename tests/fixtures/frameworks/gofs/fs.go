package gofs

type noOpFs struct{}

func (fs *noOpFs) Chown(name string) error { return nil }
func (fs *noOpFs) unusedHelper() {}

type Public struct{}

func (p Public) UnusedExported() {}

func New() any { return &noOpFs{} }

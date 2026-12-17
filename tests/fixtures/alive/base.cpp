struct Base {
  virtual void step() = 0;
  virtual ~Base() {}
};

struct Impl : Base {
  void step() { }
  void idle() { }
};

int main() {
  Impl i;
  return 0;
}

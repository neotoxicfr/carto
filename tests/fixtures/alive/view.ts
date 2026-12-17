interface Widget {
  draw(): void;
}

class Box implements Widget {
  constructor() {}
  draw(): void {}
  render(): string {
    return "";
  }
  spare(): number {
    return 1;
  }
}

new Box();

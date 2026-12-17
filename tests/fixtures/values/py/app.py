import threading


class Job:
    def step(self):
        return 1

    def go(self):
        return self.step()


def loop():
    pass


threading.Thread(target=loop).start()

def handle_get():
    pass


def handle_put():
    pass


def handle_del():
    pass


def routes():
    put = handle_put
    return {"del": handle_del, "put": put, "get": [handle_get]}

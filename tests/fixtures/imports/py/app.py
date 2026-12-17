import json
from pkg import beta
from pkg.alpha import compute_total


def run():
    compute_total()
    beta.compute_total()
    json.dumps({})

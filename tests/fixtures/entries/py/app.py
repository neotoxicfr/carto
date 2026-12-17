import registry


@registry.command
def run_report():
    return build_rows()


def build_rows():
    return fetch_rows()


def fetch_rows():
    return [1, 2]


def stage_fetch():
    return orphan_helper()


def orphan_helper():
    return 3


def lonely_a():
    return lonely_b()


def lonely_b():
    return 6


def forgotten():
    return lonely_a()


def cycle_a():
    return cycle_b()


def cycle_b():
    return cycle_a()


def told_about():
    return 5


def run_by_name():
    return 7


def fetch():
    return 8

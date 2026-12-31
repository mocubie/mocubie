"""The GUI fixture only renders a form. It never needs a Python runtime."""


def main(ctx):
    raise RuntimeError("The GUI fixture does not run jobs.")

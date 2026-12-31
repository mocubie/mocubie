"""The test host supplies the result without starting a job."""


def main(ctx):
    raise RuntimeError("The GUI fixture does not run jobs.")

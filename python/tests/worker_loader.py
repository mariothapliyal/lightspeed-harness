"""Loads a worker script as a module, without importing the package, so the
worker tests run under an interpreter that has only build123d."""

import importlib.util
import pathlib

WORKERS = pathlib.Path(__file__).resolve().parents[1] / "workers"


def load_worker(name):
    """The module in `python/workers/<name>.py`."""
    spec = importlib.util.spec_from_file_location(name, WORKERS / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module

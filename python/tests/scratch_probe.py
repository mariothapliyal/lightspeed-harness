"""Run in a fresh process: asks for the scratch folder and prints the refusal, then
every path under the data directory that this process opened."""

import os

opened = []
real_open = os.open


def spy(path, *args, **kwargs):
    opened.append(os.fspath(path))
    return real_open(path, *args, **kwargs)


os.open = spy

from lightspeed_agent import Hub, HubError  # noqa: E402

root = os.environ["LSH_ROOT"]
try:
    Hub(root, "t1", "a1").scratch()
    print("not refused")
except HubError as error:
    print(error)
print([path for path in opened if str(path).startswith(root)])

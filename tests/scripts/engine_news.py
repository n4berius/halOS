#!/usr/bin/env python3
"""What scripts/engine-news.py takes for another way of starting an engine's container."""
import importlib.util
from pathlib import Path

script = Path(__file__).parents[2] / "scripts" / "engine-news.py"
spec = importlib.util.spec_from_file_location("engine_news", script)
news = importlib.util.module_from_spec(spec)
spec.loader.exec_module(news)

image = {"Entrypoint": ["/usr/local/bin/entrypoint.sh"], "Cmd": ["all"]}
# Halogen 0.25.0 names "/", where 0.24.2 named no folder.
assert news.starting(image) == news.starting({**image, "WorkingDir": "/"})
assert news.starting(image) == news.starting({**image, "WorkingDir": ""})
# Everything else still has somebody look.
for other in ({"WorkingDir": "/app"}, {"User": "1000"}, {"Entrypoint": ["/bin/sh"]}, {"Cmd": ["api"]},
              {"Volumes": {"/data": {}}}, {"ExposedPorts": {"80/tcp": {}}}):
    assert news.starting(image) != news.starting({**image, **other}), other
print("ok")

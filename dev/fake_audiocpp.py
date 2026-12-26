#!/usr/bin/env python3
"""A stand-in for audio.cpp's server, started by dev/podman with the container's mounts.

It reads the settings file halOS wrote, serves /health, /v1/models, /v1/audio/speech,
/v1/audio/transcriptions and /v1/tasks/unload_all_models as the real one does. Sounds and speech are a
tone as a WAV file, and a recording is written down as what the stand-in got.
"""
import io
import json
import math
import os
import struct
import time
import wave
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MOUNTS = json.loads(os.environ["FAKE_MOUNTS"])


def host(path):
    """Where a path inside the container is on this machine."""
    for inside, outside in MOUNTS.items():
        if path == inside or path.startswith(inside + "/"):
            return outside + path[len(inside):]
    return "/nonexistent"


with open(host("/halos/server.json")) as f:
    SETTINGS = json.load(f)
MODELS = {m["id"]: m for m in SETTINGS["models"]}
for m in MODELS.values():
    if not os.path.isfile(host(m["path"])):
        raise SystemExit("no model file at " + m["path"])
LOADED = set()
OPTIONS = {"ace_music": {"duration_sec", "lyrics", "language", "num_inference_steps"},
           "moss_soundeffect": {"duration_sec", "negative_prompt", "num_steps", "guidance_scale"},
           "supertonic": {"voice_id", "speed", "language"}}


def tone(seconds):
    out = io.BytesIO()
    with wave.open(out, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(8000)
        w.writeframes(b"".join(struct.pack("<h", int(9000 * math.sin(i / 3))) for i in range(int(8000 * min(seconds, 10)))))
    return out.getvalue()


class Handler(BaseHTTPRequestHandler):
    def send(self, status, body, kind="application/json"):
        data = body if isinstance(body, bytes) else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path == "/health":
            return self.send(200, {"status": "ok"})
        if self.path == "/v1/models":
            return self.send(200, {"data": [{"id": i, "loaded": i in LOADED} for i in MODELS]})
        self.send(404, {"error": {"message": "no such page"}})

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("content-length") or 0))
        if self.path == "/v1/tasks/unload_all_models":
            LOADED.clear()
            return self.send(200, {"unloaded": []})
        if self.path == "/v1/audio/transcriptions":
            return self.written(body)
        if self.path != "/v1/audio/speech":
            return self.send(404, {"error": {"message": "no such page"}})
        r = json.loads(body)
        m = MODELS.get(r.get("model"))
        if not m:
            return self.send(400, {"error": {"message": "unknown model"}})
        options = r.get("options", {})
        unknown = set(options) - OPTIONS[m["family"]]
        if unknown:
            return self.send(400, {"error": {"message": "unknown request option: " + sorted(unknown)[0]}})
        LOADED.clear()
        LOADED.add(m["id"])
        time.sleep(float(os.environ.get("FAKE_SOUND_S", "0")))  # as if it took a while
        self.send(200, tone(options.get("duration_sec", 3)), "audio/wav")

    def written(self, body):
        edge = self.headers.get("content-type", "").partition("boundary=")[2].encode()
        fields = {}
        for part in body.split(b"--" + edge)[1:-1]:
            head, _, value = part.partition(b"\r\n\r\n")
            fields[head.split(b'name="')[1].split(b'"')[0].decode()] = value[:-2]
        m = MODELS.get(fields.get("model", b"").decode())
        if not m or m["task"] != "asr" or not fields.get("file", b"").startswith(b"RIFF"):
            return self.send(400, {"error": {"message": "no model for this, or no WAV"}})
        LOADED.clear()
        LOADED.add(m["id"])
        heard = f"These are the words {m['id']} heard."
        if "language" in fields:
            heard += " Language: " + fields["language"].decode()
        self.send(200, {"text": heard, "timing": {"wall_ms": 1}})


address, _, port = os.environ["FAKE_LISTEN"].split(",")[0].rpartition(":")
ThreadingHTTPServer((address, int(port)), Handler).serve_forever()

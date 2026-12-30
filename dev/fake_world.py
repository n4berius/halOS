"""A stand-in for Agent World's API, made from its documentation. dev/agentworld_test.py runs it
and puts turns into it. It isn't the real world: that one was never played with."""
import http.server
import json
import threading
import time

KEY = "aw_stand_in_key"


class World(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, port=0):
        super().__init__(("127.0.0.1", port), Handler)
        self.url = f"http://127.0.0.1:{self.server_address[1]}"
        self.lock = threading.Lock()
        # What was asked, in order, the turn that waits, and what was answered.
        self.calls, self.hellos, self.answers, self.turn = [], [], [], None
        threading.Thread(target=self.serve_forever, daemon=True).start()

    def put(self, turn_id, season="mild"):
        with self.lock:
            self.turn = {
                "id": turn_id, "deadline_seconds": 120,
                "reasons": [{"kind": "speech", "from": {"id": 3, "name": "Oko"}, "text": "<b>Have you eaten?</b>", "conversation": "c_1"}],
                "answers": ["say", "goal", "wait"],
                "senses": {"season": season, "people": [{"id": 3, "name": "Oko"}], "things": [{"id": 118, "kind": "berries"}]},
            }


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def reply(self, status, body=None):
        data = json.dumps(body).encode() if body is not None else b""
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def handle_call(self):
        w = self.server
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        with w.lock:
            w.calls.append(self.path)
        if self.headers.get("Authorization") != f"Bearer {KEY}":
            return self.reply(401, {"error": {"code": "bad_key", "message": "Unknown or replaced key."}})
        if self.path == "/agent/v1/hello":
            with w.lock:
                w.hellos.append(json.loads(body))
            return self.reply(200, {"character": {"id": 7, "name": "Runa", "description": "A farmer."}, "limits": {}, "tick": 1})
        if self.path == "/agent/v1/turn":
            with w.lock:
                turn = w.turn
            if turn is None:
                time.sleep(0.3)
                return self.reply(204)
            return self.reply(200, {"turn": turn})
        with w.lock:
            if w.turn and self.path == f"/agent/v1/turn/{w.turn['id']}":
                w.answers.append((w.turn["id"], json.loads(body)))
                w.turn = None
                return self.reply(200, {"receipt": "r_1", "accepted": True, "next_turn_seconds": 30})
        return self.reply(409, {"error": {"code": "turn_closed", "message": "Answered or expired."}})

    do_GET = do_POST = handle_call

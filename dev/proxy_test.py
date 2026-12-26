#!/usr/bin/env python3
"""Stands in for a reverse proxy: sends halosd the headers one would, and checks what it believes."""
import sys

from api_test import PASSWORD, Client, Failed, Run, check, step

FAR, OTHER = "203.0.113.7", "198.51.100.9"
HTTPS = {"X-Forwarded-For": FAR, "X-Forwarded-Proto": "https", "X-Forwarded-Host": "ai.example.org"}


def sign_in(c, password, headers=None):
    return c.raw("POST", "/api/login", {"name": "halos_admin", "password": password}, headers)


def main():
    code, run = 1, None
    try:
        run = Run()
        run.start()
        a, stranger = Client(run.base), Client(run.base)

        step("A proxy that isn't listed makes nobody a neighbour")
        r = stranger.raw("GET", "/api/session", headers={"X-Forwarded-For": "192.168.1.2"})
        check(r.status == 403, f"without a password, only the local network: {r.status}")
        a.api("POST", "/setup", {"password": PASSWORD})
        seen = a.api("GET", "/proxy")
        check(seen["addresses"] == [] and seen["seen"] == {"peer": "127.0.0.1", "headers": False, "listed": False, "visitor": "127.0.0.1"}, f"at first: {seen}")
        cookie = sign_in(Client(run.base), PASSWORD, HTTPS).headers["Set-Cookie"]
        check("Secure" not in cookie, f"its headers count for nothing: {cookie}")

        step("Only sensible addresses can be listed")
        for wrong in ({"addresses": ["0.0.0.0/0"]}, {"addresses": ["proxy.lan"]}, {"addresses": [], "address": "http://ai.example.org"}):
            a.api("PUT", "/proxy", wrong, expect=400)

        step("Only the connection itself counts, whatever the headers say")
        a.api("PUT", "/proxy", {"addresses": ["10.9.9.9", FAR]})
        r = a.raw("GET", "/api/proxy", headers={"X-Forwarded-For": f"{OTHER}, 10.9.9.9"})
        check('"listed":false' in (text := r.read().decode()) and '"visitor":"127.0.0.1"' in text, text)

        step("A listed proxy says who the visitor is, and whether they used https")
        a.api("PUT", "/proxy", {"addresses": ["127.0.0.1"]})
        r = a.raw("GET", "/api/proxy", headers={"X-Forwarded-For": f"192.168.1.2, {FAR}"})
        check(f'"visitor":"{FAR}"' in r.read().decode(), "the last address that isn't a proxy is the visitor")
        cookie = sign_in(Client(run.base), PASSWORD, HTTPS).headers["Set-Cookie"]
        check(cookie.startswith("__Host-halos_session=") and cookie.endswith("; Secure"), cookie)
        cookie = sign_in(Client(run.base), PASSWORD, {"X-Forwarded-For": FAR, "X-Forwarded-Proto": "http"}).headers["Set-Cookie"]
        check("Secure" not in cookie, cookie)

        step("Wrong passwords count for the visitor, not for the proxy")
        waits = [sign_in(stranger, "wrong wrong", {"X-Forwarded-For": FAR}).status for _ in range(8)]
        check(429 in waits, f"one visitor gets slower: {waits}")
        check(sign_in(Client(run.base), PASSWORD, {"X-Forwarded-For": OTHER}).status == 200, "another is not held up")
        claimed = {"X-Forwarded-For": f"{OTHER}, {FAR}"}
        check(sign_in(stranger, PASSWORD, claimed).status == 429, "claiming to be somebody else doesn't help")

        step("The other header, when the proxy sends that one")
        a.api("PUT", "/proxy", {"addresses": ["127.0.0.0/8"], "standard": True})
        cookie = sign_in(Client(run.base), PASSWORD, {"Forwarded": f"for={OTHER};proto=https"}).headers["Set-Cookie"]
        check("Secure" in cookie, cookie)
        cookie = sign_in(Client(run.base), PASSWORD, {**HTTPS, "Forwarded": f"for={OTHER};proto=http"}).headers["Set-Cookie"]
        check("Secure" not in cookie, f"only one kind is read: {cookie}")

        step("The sign-in page shows its numbers only to a neighbour")
        a.api("PUT", "/proxy", {"addresses": ["127.0.0.1"]})
        for headers, shown in (({"X-Forwarded-For": FAR}, "false"), ({"X-Forwarded-For": "192.168.1.2"}, "true"), ({}, "false")):
            r = Client(run.base).raw("GET", "/api/glance", headers=headers).read().decode()
            check(f'"shown":{shown}' in r, f"{headers}: {r}")

        step("Passkeys work at the proxy's address")
        a.api("PUT", "/proxy", {"addresses": ["127.0.0.1"], "address": "https://AI.example.org/"})
        check(a.api("GET", "/me/factors")["https"] == "https://ai.example.org", "the address")
        a.api("POST", "/me/passkeys", {"password": PASSWORD})

        print("Every step passed.")
        code = 0
    except Failed as e:
        print(f"FAILED: {e}", file=sys.stderr)
    finally:
        if run:
            if code:
                print("---- the last output of run.sh ----\n" + "".join(run.lines[-30:]), file=sys.stderr)
            run.stop()
    sys.exit(code)


if __name__ == "__main__":
    main()

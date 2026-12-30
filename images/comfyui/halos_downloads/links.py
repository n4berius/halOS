"""Which addresses a download may be sent on to. The sites pass downloads to storage hosts of their
own, so any public name will do, but nothing that could be a machine on the home network."""

from urllib.parse import urlsplit

HOME = (".local", ".lan", ".internal", ".home.arpa", ".localhost")


def outside(url):
    link = urlsplit(url)
    host = (link.hostname or "").rstrip(".")
    last = host.rsplit(".", 1)[-1]
    # A bare address ends in a number, however it is written; a name's last part doesn't.
    number = last.isdigit() or last.startswith("0x")
    return link.scheme == "https" and "." in host and ":" not in host and not number and not host.endswith(HOME)

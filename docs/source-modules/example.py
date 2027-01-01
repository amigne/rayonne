#!/usr/bin/env python3
"""A source module for Rayonne, with invented books. Copy it to write your own.

It needs nothing but Python 3. See docs/source-modules.md.

    python3 example.py          # http://127.0.0.1:8090
    PORT=9000 HOST=0.0.0.0 MODULE_KEY=a-long-secret python3 example.py
"""

import hmac
import json
import os
import struct
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

KEY = os.environ.get("MODULE_KEY", "")
MAX_QUESTION = 64 * 1024

SOURCE = {
    "contract": 1,
    "id": "example-catalogue",
    "name": "Example catalogue",
    "types": ["book", "comic"],
    "languages": [],
    "fields": [
        "title", "authors", "summary", "tags", "series",
        "publisher", "published", "language", "isbn", "cover",
    ],
    # Only say so if the terms of the catalogue allow it.
    "may_be_kept": True,
    "seconds_between_requests": 0,
    "attribution": {
        "text": "Invented by the example catalogue",
        "url": "https://catalogue.example.org/licence",
    },
}

BOOKS = [
    {
        "url": "https://catalogue.example.org/books/1",
        "title": "The Lighthouse of Paper",
        "authors": ["Ada Example"],
        "summary": "A keeper folds the letters that the sea brings back.",
        "tags": ["Novel", "Sea"],
        "series": "The Folded Coast",
        "series_number": 1,
        "publisher": "Invented Press",
        "published": "2020-05",
        "language": "eng",
        "isbn": "9780000000019",
        "cover": {"id": "1", "is_exact": True},
    },
    {
        "url": "https://catalogue.example.org/books/2",
        "title": "Le Jardin des horloges",
        "authors": ["Basile Exemple"],
        "summary": "Une horlogère plante des secondes et récolte des saisons.",
        "tags": ["Roman"],
        "publisher": "Éditions Inventées",
        "published": "1998",
        "language": "fra",
        "isbn": "9780000000026",
    },
]


def cover():
    """A PNG image, 300 by 450."""

    def chunk(kind, data):
        crc = zlib.crc32(kind + data)
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", crc)

    width, height = 300, 450
    lines = b"".join(
        b"\0" + bytes(
            part
            for x in range(width)
            for part in ((40, 60 + y // 4, 120 + x // 4) if (x // 30 + y // 30) % 2 else (230, 220, 190))
        )
        for y in range(height)
    )
    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(lines))
        + chunk(b"IEND", b"")
    )


COVERS = {"1": cover()}


def plain(text):
    return "".join(c for c in (text or "").lower() if c.isalnum())


def find(question):
    """The books that answer a question, the best first."""
    isbn = question.get("isbn")
    by_isbn = [book for book in BOOKS if isbn and book["isbn"] == isbn]
    if by_isbn:
        return [{**book, "matched_by": "isbn"} for book in by_isbn]
    title = plain(question.get("title"))
    return [
        {**book, "matched_by": "title"}
        for book in BOOKS
        if title and plain(book["title"]) == title
    ]


class Module(BaseHTTPRequestHandler):
    timeout = 10

    def answer(self, status, body, kind="application/json"):
        if kind == "application/json":
            body = json.dumps(body, ensure_ascii=False).encode()
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def refuse(self, status, code):
        self.answer(status, {"error": {"code": code}})

    def is_allowed(self):
        given = self.headers.get("Authorization", "")
        if not KEY or hmac.compare_digest(given.encode(), f"Bearer {KEY}".encode()):
            return True
        self.refuse(401, "key_refused")
        return False

    def do_GET(self):
        if not self.is_allowed():
            return
        if self.path == "/v1/source":
            self.answer(200, SOURCE)
        elif self.path.startswith("/v1/covers/") and self.path[11:] in COVERS:
            self.answer(200, COVERS[self.path[11:]], "image/png")
        else:
            self.refuse(404, "not_found")

    def do_POST(self):
        if not self.is_allowed():
            return
        if self.path != "/v1/find":
            self.refuse(404, "not_found")
            return
        try:
            length = int(self.headers.get("Content-Length", "0"))
            if not 0 <= length <= MAX_QUESTION:
                raise ValueError
            question = json.loads(self.rfile.read(length))
            results = find(question)
        except (ValueError, AttributeError):
            self.refuse(400, "question_invalid")
            return
        self.answer(200, {"results": results})


if __name__ == "__main__":
    host = os.environ.get("HOST", "127.0.0.1")
    server = ThreadingHTTPServer((host, int(os.environ.get("PORT", "8090"))), Module)
    print(f"http://{host}:{server.server_port}", flush=True)
    server.serve_forever()

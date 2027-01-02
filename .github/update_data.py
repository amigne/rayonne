#!/usr/bin/env python3
"""Fills a server with data, keeps what it says of them, and compares it after an update.

Usage: update_data.py fill|keep|compare PORT FILE. See update-test.sh.
"""

import hashlib
import http.client
import io
import json
import os
import sys
import time
import zipfile

ACTION, PORT, KEPT = sys.argv[1:]
token = None


def ask(method, path, body=None, kind="application/json"):
    """The answer to a request, decoded if it is JSON."""
    data = json.dumps(body) if kind == "application/json" and body is not None else body
    headers = {"Content-Type": kind}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    server = http.client.HTTPConnection("127.0.0.1", int(PORT), timeout=30)
    try:
        server.request(method, f"/api{path}", data, headers)
        answer = server.getresponse()
        content = answer.read()
    finally:
        server.close()
    if answer.status >= 300:
        sys.exit(f"{method} {path}: {answer.status} {content.decode(errors='replace')}")
    return json.loads(content) if answer.headers.get_content_type() == "application/json" else content


def sign_in():
    global token
    for _ in range(120):
        try:
            ask("GET", "/health")
            break
        except (OSError, http.client.HTTPException):
            time.sleep(1)
    who = {"email": os.environ["RAYONNE_ADMIN_EMAIL"], "password": os.environ["RAYONNE_ADMIN_PASSWORD"]}
    token = ask("POST", "/auth/login", who)["token"]


def archive(files):
    content = io.BytesIO()
    with zipfile.ZipFile(content, "w") as made:
        for name, text in files.items():
            made.writestr(name, text)
    return content.getvalue()


def epub(title, date):
    return archive({
        "META-INF/container.xml": '<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container">'
        '<rootfiles><rootfile full-path="a.opf"/></rootfiles></container>',
        "a.opf": '<package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/">'
        f"<dc:title>{title}</dc:title><dc:creator>Ann Writer</dc:creator><dc:date>{date}</dc:date>"
        "<dc:language>en</dc:language></metadata><manifest>"
        '<item id="a" href="a.xhtml" media-type="application/xhtml+xml"/></manifest>'
        '<spine><itemref idref="a"/></spine></package>',
        "a.xhtml": '<html xmlns="http://www.w3.org/1999/xhtml"><head><title>One</title></head>'
        f"<body><h1>One</h1><p>Whales of {title}.</p></body></html>",
    })


def send(library, name, content):
    """Adds a file, and gives the number of its book."""
    limit = "limit-of-the-form"
    head = f'--{limit}\r\nContent-Disposition: form-data; name="file"; filename="{name}"\r\n\r\n'
    form = head.encode() + content + f"\r\n--{limit}--\r\n".encode()
    answer = ask("POST", f"/libraries/{library}/books", form, f"multipart/form-data; boundary={limit}")
    return answer.get("book_id") or answer["id"]


def fill():
    library = ask("POST", "/libraries", {"name": "Updated"})["id"]
    novel = send(library, "novel.epub", epub("A novel", "1971-01-01"))
    essay = send(library, "essay.epub", epub("An essay", "1999-05-06"))
    gone = send(library, "gone.epub", epub("In the trash", "2001"))
    comic = send(library, "comic.cbz", archive({"1.png": "first page", "2.png": "second page"}))
    magazine = send(library, "magazine.epub", epub("Issue of March", "2003-03-01"))

    ask("PATCH", f"/books/{novel}", {
        "title": "The novel", "authors": ["Ann Writer", "Bob Other"], "series": "Saga", "series_index": 2.5,
        "publisher": "House", "tags": ["Sea", "Whales"], "languages": ["eng"], "comments": "<p>About whales</p>",
        "pubdate": "1971-01-01", "date_precision": "day",
    })
    ask("PATCH", f"/books/{essay}", {"pubdate": "1999-05"})
    ask("PATCH", f"/books/{comic}", {"type": "comic", "pubdate": "1980"})
    ask("PATCH", f"/books/{magazine}", {
        "type": "magazine", "series": "The Monthly", "title": "",
        "issue": {"number": "12", "date": "2003-03"},
    })
    place = {"cfi": "epubcfi(/6/2!/4/2)"}
    ask("PUT", f"/books/{novel}/status", {"status": "reading"})
    ask("PUT", f"/books/{novel}/position", {"format": "EPUB", "position": place})
    ask("POST", f"/books/{novel}/annotations",
        {"format": "EPUB", "location": place, "excerpt": "Whales", "note": "Mine", "color": "yellow"})
    ask("PUT", f"/books/{novel}/appreciation", {"criterion": "overall", "rating": 4, "review": "Good"})
    ask("POST", f"/books/{gone}/trash")

    # What the server reads in the files by itself is a part of the data.
    for _ in range(60):
        found = ask("GET", f"/books?q=whales&libraries={library}")
        if found["books"]:
            break
        time.sleep(1)


def seen():
    """What the one who uses the server sees of it."""
    answers = {path: ask("GET", path) for path in ["/me", "/libraries", "/books?sort=title"]}
    for library in answers["/libraries"]["libraries"]:
        path = f"/libraries/{library['id']}"
        answers[f"{path}/members"] = ask("GET", f"{path}/members")
        # How the next ones are asked for is not data, and can change.
        answers[f"{path}/trash"] = ask("GET", f"{path}/trash")["books"]
    books = [book["id"] for book in answers["/books?sort=title"]["books"]]
    if len(books) != 4:
        sys.exit(f"{len(books)} books instead of 4")
    for book in books:
        for path in ["", "/annotations", "/appreciation", "/position?format=EPUB"]:
            answers[f"/books/{book}{path}"] = ask("GET", f"/books/{book}{path}")
        for file in answers[f"/books/{book}"]["formats"]:
            path = f"/books/{book}/formats/{file['format']}"
            answers[path] = hashlib.sha256(ask("GET", path)).hexdigest()
    return answers


def differences(before, after, place):
    """What is no longer there, or no longer the same. A version can say more than the former one."""
    if isinstance(before, dict) and isinstance(after, dict):
        for name, value in before.items():
            yield from differences(value, after.get(name), f"{place} {name}")
    elif isinstance(before, list) and isinstance(after, list) and len(before) == len(after):
        for number, (one, other) in enumerate(zip(before, after)):
            yield from differences(one, other, f"{place} {number}")
    elif before is not None and before != after:
        yield f"{place}: {before!r} became {after!r}"


sign_in()
if ACTION == "fill":
    fill()
elif ACTION == "keep":
    with open(KEPT, "w", encoding="utf-8") as kept:
        json.dump(seen(), kept)
else:
    with open(KEPT, encoding="utf-8") as kept:
        found = list(differences(json.load(kept), seen(), ""))
    if found:
        sys.exit("The update changed the data:\n" + "\n".join(found))

"""Resolve inline images from the same MIME messages that Mailpit receives."""

import base64
import json
import subprocess
from email import message_from_string, policy
from pathlib import Path


def render(item):
    message = message_from_string(item["source"], policy=policy.default)
    html = message.get_body(("html",)).get_content()
    for part in message.walk():
        if part.get_content_maintype() == "image":
            cid = part["Content-ID"].strip("<>")
            data = base64.b64encode(part.get_payload(decode=True)).decode("ascii")
            html = html.replace(f"cid:{cid}", f"data:{part.get_content_type()};base64,{data}")
    return {"code": item["code"], "html": html}


if __name__ == "__main__":
    messages = subprocess.check_output(
        ["cargo", "run", "--locked", "--target-dir", "../../test-results/sync-target",
         "--example", "preview_emails", "--", "--json"],
        cwd=Path(__file__).resolve().parents[1],
        text=True,
    )
    items = map(json.loads, messages.splitlines())
    print(json.dumps({item["name"]: render(item) for item in items}))

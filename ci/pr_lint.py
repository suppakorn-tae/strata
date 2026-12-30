"""Check the pull request title and description from the GitHub event."""

import json
import os
import re
from pathlib import Path

TITLE = re.compile(
    r"(?:build|chore|ci|docs|feat|fix|perf|refactor|revert|style|test)"
    r"\([a-z0-9][a-z0-9._/-]*\)(!)?: \S.*"
)


def errors(title: str, body: str):
    """Yield fixed diagnostics without echoing user input into workflow logs."""
    match = TITLE.fullmatch(title.strip())
    if not match:
        yield "Use a conventional title such as 'fix(daemon): validate the listen address'."

    text = re.sub(r"<!--.*?(?:-->|\Z)", "", body, flags=re.S)
    if match and match[1] and not re.search(r"(?m)^BREAKING CHANGE: [^\S\n]*\S", text):
        yield "Explain the incompatible change in a BREAKING CHANGE: footer."

    sections = re.split(r"(?m)^(#{1,2}[ \t]+[^\n]*)", text)
    filled = set()
    for heading, content in zip(sections[1::2], sections[2::2]):
        if not heading.startswith("##"):
            continue
        name = heading[2:].strip().lower()
        if re.search(r"\w", content):
            filled.add(name)
        elif name not in {"summary", "verification"}:
            yield "Fill in or remove unused headings."
    for name in ("Summary", "Verification"):
        if name.lower() not in filled:
            yield f"Add a nonempty '## {name}' section."


if __name__ == "__main__":
    pr = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())["pull_request"]
    problems = list(errors(pr["title"], pr["body"] or ""))
    for problem in problems:
        print(f"::error::{problem}")
    raise SystemExit(bool(problems))

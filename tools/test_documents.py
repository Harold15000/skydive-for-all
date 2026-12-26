"""Tests of what the documents say that the code can prove, and of what git keeps out:

    python3 tools/test_documents.py
"""

import pathlib
import re
import subprocess
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
CONFIGURATION, LOCAL_API = ROOT / "docs/CONFIGURATION.md", ROOT / "docs/LOCAL-API.md"
#: The app only reads this one: the user writes it, for a test.
OF_THE_USER = {"script.txt"}


def git(*args):
    return subprocess.run(["git", "-C", str(ROOT), *args], capture_output=True, encoding="utf-8")


def tracked(*patterns):
    return [ROOT / name for name in git("ls-files", "-z", *patterns).stdout.split("\0") if name]


def is_ignored(name):
    """A folder is ignored if what goes in it is."""
    return any(git("check-ignore", "-q", "--no-index", at).returncode == 0 for at in (name.rstrip("/"), name.rstrip("/") + "/x"))


def text_of(path):
    return path.read_text(encoding="utf-8")


def code():
    """What the app is made of, without its tests and its comments."""
    for path in tracked("src/*.rs"):
        if not path.stem.startswith("test") and "tests" not in path.parts:
            text = re.split(r"(?m)^#\[cfg\(.*\btest\b.*\)\]\n(?:pub\(crate\) )?mod \w+ \{", text_of(path))[0]
            yield re.sub(r"(?m)^\s*//.*|include_str!\([^)]*\)", "", text)


class DataFolder(unittest.TestCase):
    """What you ask, your keys and what you spend are there."""

    def setUp(self):
        kinds = r'"([\w-]+\.(?:jsonl?|txt|md|dpapi))"|_FILE: &str = "([\w.-]+)"'
        self.written = {a or b for text in code() for a, b in re.findall(kinds, text)} - OF_THE_USER
        self.table = text_of(CONFIGURATION).split("\n## The other files")[1]

    def test_the_guide_explains_every_file_that_the_app_writes(self):
        self.assertIn("conversation.json", self.written)
        self.assertEqual({name for name in self.written if f"`{name}`" not in self.table}, set())

    def test_git_ignores_all_of_them(self):
        # The repository has a folder `phone` too: what the app writes in its own has the names of the others.
        folders = set(re.findall(r"(?m)^\| `([\w-]+/)`", self.table)) - {"phone/"}
        names = self.written | folders | {"skydive-for-all.conf"}
        # What it writes aside before it takes the place of the old one: a power cut can leave it there.
        names |= {"x." + end for text in code() for end in re.findall(r'\.with_extension\("([\w.]+)"\)', text)}
        self.assertEqual({name for name in names if not is_ignored(name)}, set())

    def test_git_ignores_nothing_of_the_repository(self):
        self.assertEqual(git("ls-files", "--cached", "--ignored", "--exclude-standard").stdout, "")


def sections(path):
    """The headings of a document, as the links to them are written."""
    titles = re.findall(r"(?m)^#+ (.+)$", re.sub(r"(?s)```.*?```", "", text_of(path)))
    return {re.sub(r"[^\w\- ]", "", title.lower()).replace(" ", "-") for title in titles}


class Links(unittest.TestCase):
    def test_every_link_leads_somewhere(self):
        broken = []
        for path in tracked("*.md"):
            for link in re.findall(r'(?:\]\(|(?:href|src)=")([^)"\s]+)', text_of(path)):
                name, _, section = link.partition("#")
                to = path.parent / name if name else path
                if "://" not in link and (not to.exists() or section and section not in sections(to)):
                    broken.append(f"{path.relative_to(ROOT)}: {link}")
        self.assertEqual(broken, [])

    def test_every_file_of_the_repository_that_is_named_is_there(self):
        folders = "|".join({path.relative_to(ROOT).parts[0] for path in tracked("*/*")} - {".github"})
        missing = []
        for path in tracked("*.md", "*.rs", "*.swift", "*.py", "*.toml"):
            for name in re.findall(rf"`((?:{folders})/[\w./-]+)`", text_of(path)):
                if not (ROOT / name).exists() and not (path.parent / name).exists() and not is_ignored(name):
                    missing.append(f"{path.relative_to(ROOT)}: {name}")
        self.assertEqual(missing, [])


class LocalApi(unittest.TestCase):
    def test_the_guide_has_every_route_and_no_other(self):
        routes = re.findall(r'\(Method::(\w+), "(/[\w/-]+)"', text_of(ROOT / "src/entry.rs"))
        explained = set(re.findall(r"`(GET|POST|PUT|DELETE) (/[\w/-]+)", text_of(LOCAL_API)))
        self.assertEqual({(method.upper(), path) for method, path in routes}, explained)


if __name__ == "__main__":
    unittest.main()

"""Render docs/index.html for every language, with the scripts' phrases inside.

English is written in the page and in its scripts. The Russian edition takes the
words of the site from locales/ru/site.toml and the words of the CLI, which the
demos repeat, from locales/ru/messages.toml. The page stays static.

    {{Get started}}      a phrase, English text or HTML
    %{root}              a value of the edition
    tr('Queued')         a phrase in a script
    tr(['{n} step', '{n} steps'], { n })
"""

import html
import json
from pathlib import Path
import re
import shutil


SITE = "https://github.com/AlexanderGureev/autopilot"
PHRASE = re.compile(r"\{\{(.+?)\}\}")
VALUE = re.compile(r"%\{(\w+)\}")
STRING = r"'((?:[^'\\\n]|\\.)*)'"
CALL = re.compile(rf"\btr\((?:{STRING}|\[{STRING}, {STRING}\])")
EDITIONS = {
    "en": dict(folder="", root="./", script="latin", locale="en_US", guide="guide.md", document="Autopilot.md",
               readme="README.md", setup=""),
    "ru": dict(folder="ru", root="../", script="cyrillic", locale="ru_RU", guide="guide.ru.md", document="Autopilot.ru.md",
               readme="README.ru.md", setup="AUTOPILOT_LANG=ru "),
}


def text(string):
    return re.sub(r"\\(.)", r"\1", string)


def catalog(path):
    """A phrase takes one line: a JSON string, = and a JSON value, which is TOML as well.

    The tools run on the system Python of macOS, and it has no TOML parser.
    """
    phrases = {}
    decoder = json.JSONDecoder()
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if not line or line.startswith("#"):
            continue
        try:
            phrase, end = decoder.raw_decode(line)
            if not line.startswith(" = ", end) or phrase in phrases:
                raise ValueError("expected one new phrase")
            phrases[phrase] = json.loads(line[end + 3:])
        except ValueError as error:
            raise ValueError(f"{path}:{number}: {error}") from None
    return phrases


class Site:
    def __init__(self, project):
        self.docs = project / "docs"
        self.page = (self.docs / "index.html").read_text(encoding="utf-8")
        self.version = re.search(r'^version = "(.+)"$', (project / "Cargo.toml").read_text(), re.MULTILINE)[1]

        words, cli = (catalog(project / f"locales/ru/{name}.toml") for name in ("site", "messages"))
        self.russian = cli | words

        self.phrases = set()
        for name in re.findall(r'<script defer src="%\{root\}([\w.]+)"', self.page):
            source = (self.docs / name).read_text(encoding="utf-8")
            found = [text(one or many) for one, _, many in CALL.findall(source)]
            if len(found) != len(re.findall(r"\btr\(", source)):
                raise ValueError(f"docs/{name}: tr() takes literal strings")
            self.phrases.update(found)

        used = self.phrases | set(PHRASE.findall(self.page))
        problems = {"no Russian for": used - self.russian.keys(), "unused in site.toml": words.keys() - used,
                    "already in messages.toml": words.keys() & cli.keys()}
        errors = [f"{problem} {phrase!r}" for problem, found in problems.items() for phrase in sorted(found)]
        errors += [f"different values in {phrase!r}" for phrase in used & self.russian.keys()
                   if any(self.values(phrase) != self.values(form) for form in self.forms(phrase))]
        if errors:
            raise ValueError("\n".join(errors))

    def forms(self, phrase):
        found = self.russian[phrase]
        return found if isinstance(found, list) else [found]

    @staticmethod
    def values(phrase):
        return sorted(re.findall(r"%?\{\w+\}", phrase))

    def render(self, language, version=None, url=None, page=None):
        russian = language == "ru"
        page = PHRASE.sub(lambda match: self.russian[match[1]] if russian else match[1], page or self.page)

        # A phrase without a translation stays as it is written.
        phrases = {phrase: self.russian[phrase] for phrase in sorted(self.phrases)} if russian else {}
        data = json.dumps(phrases, ensure_ascii=False).replace("<", "\\u003c")
        edition = EDITIONS[language]
        values = edition | {"language": language, "version": version or self.version, "phrases": data,
                            "site": f"{url.rstrip('/')}/" if url else edition["root"]}
        values |= {name: ' aria-current="true"' if name == language else "" for name in EDITIONS}
        return VALUE.sub(lambda match: values[match[1]], page)

    def guide(self, language):
        """The guide outside the repository: its links lead to GitHub."""
        def link(match):
            relative = match[1]
            target = self.docs.parent / relative.split("#")[0]
            if not target.exists():
                raise FileNotFoundError(target)
            kind = "tree" if target.is_dir() else "blob"
            return f"]({SITE}/{kind}/main/{relative})"

        source = (self.docs / EDITIONS[language]["guide"]).read_text(encoding="utf-8")
        return re.sub(r"\]\(\.\./([^)]+)\)", link, source)

    def check(self):
        """Every file of the site that a page names has to be in docs/."""
        for language, edition in EDITIONS.items():
            rendered = self.render(language)
            root = re.escape(edition["root"])
            named = set(re.findall(rf'(?:href|src|content)="{root}([^"#]*\.\w+)"', rendered))
            missing = sorted(name for name in named if not (self.docs / name).is_file())
            if missing:
                raise FileNotFoundError(f"docs/ has no {', '.join(missing)} for {language}")

            readme = self.docs.parent / edition["readme"]
            if not readme.is_file():
                raise FileNotFoundError(readme)
            page_block = html.unescape(rendered.split('<kbd id="quickstart">')[1].split("</kbd>")[0]).strip()
            match = re.search(r"```sh\n(.*?)\n```", readme.read_text(encoding="utf-8"), re.DOTALL)
            if not match or match[1].strip() != page_block:
                raise ValueError(f"{edition['readme']}: first ```sh block differs from quickstart in {language}")

    def build(self, target, version=None, url=None):
        for language, edition in EDITIONS.items():
            folder = target / edition["folder"]
            folder.mkdir(exist_ok=True)
            (folder / "index.html").write_text(self.render(language, version, url), encoding="utf-8")
            (target / edition["guide"]).write_text(self.guide(language), encoding="utf-8")


def build(project, target, version=None, url=None):
    site = Site(project)
    site.check()
    shutil.copytree(site.docs, target)
    site.build(target, version, url)

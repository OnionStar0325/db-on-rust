"""사용 설명서(docs/manual)를 인터넷 없이 볼 수 있는 zip 으로 묶는다. 릴리스 워크플로가 쓴다.

    python3 scripts/package-manual.py <결과.zip>

- index.html 부터 링크와 그림을 따라가며 파일을 찾는다. 파일 목록을 따로 두지 않는다.
- 찾는 규칙과 zip 안의 구조는 설명서의 "오프라인 문서" 버튼(docs/manual/index.html 의 스크립트)과 같다.
  한쪽을 고치면 다른 쪽도 고친다 (docs/MANUAL_GUIDE.md 3.2).
- 설명서가 가리키는 파일이 없거나 폴더 밖의 그림·스타일을 쓰면 zip 을 만들지 않고 실패한다.
"""
import re
import sys
import zipfile
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urljoin, urlsplit

MANUAL = Path(__file__).resolve().parent.parent / "docs" / "manual"
BASE = "https://manual.invalid/manual/"  # 상대 경로를 풀 때만 쓰는 가짜 주소


def css_urls(source):
    return re.findall(r"""url\(\s*["']?([^"')]+)""", source)


class Refs(HTMLParser):
    """문서가 화면에 쓰는 파일(embeds)과 누르면 여는 링크(links)."""

    def __init__(self, source):
        super().__init__()
        self.embeds, self.links, self.in_style = [], [], False
        self.feed(source)
        self.close()

    def handle_starttag(self, tag, attrs):
        self.in_style = tag == "style"
        # canonical·alternate 는 검색엔진용 주소라 화면에 쓰는 파일이 아니다
        if tag == "link" and dict(attrs).get("rel") in ("canonical", "alternate"):
            return
        for name, value in attrs:
            if value is None:
                continue
            if name in ("src", "poster") or (name == "href" and tag == "link"):
                self.embeds.append(value)
            elif name == "href" and tag == "a":
                self.links.append(value)
            elif name == "style":
                self.embeds += css_urls(value)

    def handle_endtag(self, tag):
        self.in_style = False

    def handle_data(self, data):
        if self.in_style:
            self.embeds += css_urls(data)


def collect():
    """(zip 에 넣을 상대 경로 목록, 오류 목록)"""
    files, errors = [], []
    seen, queue = {"index.html"}, ["index.html"]
    while queue:
        path = queue.pop(0)
        file = MANUAL / path
        if not file.is_file():
            errors.append(f"missing file: docs/manual/{path}")
            continue
        files.append(path)
        if path.endswith(".html"):
            refs = Refs(file.read_text(encoding="utf-8"))
            embeds, links = refs.embeds, refs.links
        elif path.endswith(".css"):
            embeds, links = css_urls(file.read_text(encoding="utf-8")), []
        else:
            continue
        for ref, embedded in [(r, True) for r in embeds] + [(r, False) for r in links]:
            url = urljoin(urljoin(BASE, path), ref.strip())
            if url.startswith(BASE):
                target = unquote(urlsplit(url).path[len(urlsplit(BASE).path):])
                if target not in seen:
                    seen.add(target)
                    queue.append(target)
            # 폴더 밖의 그림·스타일은 오프라인에서 깨진다. 밖으로 가는 링크는 괜찮다
            elif embedded and not url.startswith("data:"):
                errors.append(f"file outside docs/manual: {ref} (in {path})")
    return files, errors


def main():
    if len(sys.argv) != 2:
        sys.exit("usage: package-manual.py <output.zip>")
    out = Path(sys.argv[1])
    files, errors = collect()
    if errors:
        # ::error:: 는 GitHub Actions 실행 화면에 오류로 표시된다
        sys.exit("\n".join(f"::error::Offline manual: {e}" for e in errors))
    out.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as archive:
        for path in files:
            archive.write(MANUAL / path, path)
    print(f"{out}: {len(files)} files, {out.stat().st_size:,} bytes")
    unused = {p.relative_to(MANUAL).as_posix() for p in MANUAL.rglob("*") if p.is_file()} - set(files)
    print("Not used by the manual, left out:", ", ".join(sorted(unused)) or "none")


if __name__ == "__main__":
    main()

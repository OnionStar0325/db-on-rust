"""사용 설명서와 README 의 영상(docs/manual/video)을 녹화한다.

    python scripts/record-manual.py [장면 이름 ...]      # 생략하면 모든 장면

준비: `npm run build` 와 `cargo build -p db-server`, `pip install playwright` + `playwright install chromium`, ffmpeg
- 환경 변수 MANUAL_ORACLE_URL (oracle://계정:비밀번호@호스트:1521/서비스, 비밀번호는 퍼센트 인코딩). 저장소에는 적지 않는다.
- 샘플 데이터가 없으면 먼저 한 번 `python scripts/record-manual.py --seed` (scripts/manual-sample-oracle.sql 을 실행)
- 접속은 임시 서버의 메모리에만 두고 화면에는 접속 이름(CONN_NAME)만 나온다.
- 실시간 녹화 대신 화면을 한 장씩 찍고 장마다 표시 시간을 정한다 (느린 PC 에서도 결과가 같고 글자가 또렷하다).
- 결과: <장면>.mp4 (H.264, 소리 없음), <장면>.png (재생 전에 보이는 대표 화면, poster), README 에 쓰는 장면은 <장면>.gif
- readme-* 장면은 README 에만 쓴다. Oracle 없이 임시 SQLite 파일로 찍고 <장면>.gif 만 남긴다.
"""
import contextlib
import json
import os
import pathlib
import re
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.request

from playwright.sync_api import sync_playwright

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "docs" / "manual" / "video"
EXE = ROOT / "target" / "debug" / ("db-server.exe" if os.name == "nt" else "db-server")
SIZE = {"width": 1440, "height": 860}
SCALE = 1.5
FPS = 25

CONN_NAME = "Shop DB (Oracle)"

# README 영상은 본문 폭에 맞춰 줄어들므로 같은 화면을 125% 로 확대한 상태로 찍는다 (이미지 크기는 다른 영상과 같다)
README_ZOOM = 1.25
README_CONNS = [("Shop DB (Prod)", "production"), ("Shop DB (Staging)", "staging"), ("Shop DB (Dev)", "development")]

# 마우스 포인터와 누른 키 자막 (헤드리스 화면에는 포인터가 없다). 두 언어판이 함께 쓰므로 자막은 키 이름만 쓴다
OVERLAY = """() => {
  const c = document.createElement('div'); c.id = '__cur';
  c.innerHTML = '<svg width="20" height="26" viewBox="0 0 20 26"><path d="M2 2v19l5-4.6 3.2 7.2 3.4-1.5-3.2-7.1H17z" fill="#fff" stroke="#1e1f22" stroke-width="1.5"/></svg>';
  c.style.cssText = 'position:fixed;left:0;top:0;z-index:2147483647;pointer-events:none';
  const r = document.createElement('div'); r.id = '__ring';
  r.style.cssText = 'position:fixed;width:28px;height:28px;margin:-14px 0 0 -14px;border-radius:50%;border:2px solid #336fe6;z-index:2147483646;pointer-events:none;display:none';
  const k = document.createElement('div'); k.id = '__key';
  k.style.cssText = 'position:fixed;left:50%;bottom:44px;transform:translateX(-50%);z-index:2147483647;pointer-events:none;display:none;background:#336fe6;color:#fff;font:600 18px "Segoe UI",sans-serif;padding:6px 16px;border-radius:4px';
  document.body.append(c, r, k);
}"""


class Recorder:
    def __init__(self, page, frames):
        self.page, self.dir, self.frames, self.pos = page, frames, [], (600, 330)
        page.evaluate(OVERLAY)
        page.mouse.move(*self.pos)
        page.wait_for_timeout(200)
        self._cursor(*self.pos)

    def _cursor(self, x, y):
        self.page.evaluate("([x,y]) => { document.getElementById('__cur').style.transform = `translate(${x}px,${y}px)` }", [x, y])
        self.pos = (x, y)

    def shot(self, seconds):
        path = self.dir / f"{len(self.frames):05}.png"
        self.page.screenshot(path=str(path), caret="initial")
        self.frames.append((path, seconds))
        return path

    def live(self, seconds):
        """화면이 스스로 바뀌는 동안(회전 표시 등) 실제 시간에 맞춰 찍는다"""
        end = time.time() + seconds
        while time.time() < end:
            t = time.time()
            self.shot(0)
            self.frames[-1] = (self.frames[-1][0], time.time() - t)

    def move(self, locator, seconds=0.45, at=(0.5, 0.5)):
        box = locator if isinstance(locator, dict) else locator.bounding_box()
        x1, y1 = box["x"] + box["width"] * at[0], box["y"] + box["height"] * at[1]
        x0, y0 = self.pos
        n = max(2, int(seconds * FPS))
        for i in range(1, n + 1):
            t = i / n
            e = t * t * (3 - 2 * t)
            x, y = x0 + (x1 - x0) * e, y0 + (y1 - y0) * e
            self.page.mouse.move(x, y)
            self._cursor(x, y)
            self.shot(1 / FPS)

    def click(self, locator, double=False, at=(0.5, 0.5)):
        self.move(locator, at=at)
        ring = "([x,y,on]) => { const r = document.getElementById('__ring'); r.style.left = x+'px'; r.style.top = y+'px'; r.style.display = on ? 'block' : 'none' }"
        self.page.evaluate(ring, [*self.pos, True])
        self.shot(0.18)
        self.page.mouse.click(*self.pos, click_count=2 if double else 1)
        self.page.evaluate(ring, [*self.pos, False])
        self.page.wait_for_timeout(120)
        self.shot(0.25)

    def caption(self, text):
        """화면 아래 키 자막 (None 이면 지운다)"""
        self.page.evaluate("(t) => { const k = document.getElementById('__key'); k.textContent = t || ''; k.style.display = t ? 'block' : 'none' }", text)

    def key(self, combo, label=None, hold=0.7):
        self.caption(label or combo.replace("Control", "Ctrl").replace("Escape", "Esc"))
        self.page.keyboard.press(combo)
        self.page.wait_for_timeout(150)
        self.shot(hold)
        self.caption(None)

    def type(self, text, seconds=0.09, settle=0):
        """settle: 글자마다 화면이 바뀌기를 기다리는 시간(ms). 영상 길이에는 들어가지 않는다"""
        for ch in text:
            self.page.keyboard.type(ch)
            if settle:
                self.page.wait_for_timeout(settle)
            self.shot(seconds)

    def save_gif(self, name):
        """README 에만 쓰는 장면: GIF 만 남긴다"""
        self.save(name, None, self.dir)
        make_gif(name, width=1440, src=self.dir, colors=256, stats="full")  # 작은 아이콘의 색까지 남긴다

    def save(self, name, poster, out=OUT):
        OUT.mkdir(parents=True, exist_ok=True)
        lst = self.dir / "list.txt"
        rows = [f"file '{p.name}'\nduration {d:.4f}" for p, d in self.frames]
        lst.write_text("\n".join(rows) + f"\nfile '{self.frames[-1][0].name}'\n", encoding="utf-8")
        subprocess.run(
            ["ffmpeg", "-y", "-loglevel", "error", "-f", "concat", "-safe", "0", "-i", str(lst), "-an", "-r", str(FPS),
             "-c:v", "libx264", "-preset", "veryslow", "-crf", "24", "-tune", "animation", "-pix_fmt", "yuv420p",
             "-movflags", "+faststart", str(out / f"{name}.mp4")], check=True)
        if poster:
            shutil.copyfile(poster, out / f"{name}.png")
        total = sum(d for _, d in self.frames)
        print(f"{name}: {total:.1f}s, {len(self.frames)} frames, {(out / f'{name}.mp4').stat().st_size // 1024} KB")


def make_gif(name, width=900, fps=8, src=OUT, colors=96, stats="diff"):
    """README 용 GIF (GitHub 는 README 안의 저장소 영상을 바로 재생하지 않는다)"""
    gif = OUT / f"{name}.gif"
    vf = f"fps={fps},scale={width}:-2:flags=lanczos,split[a][b];[a]palettegen=max_colors={colors}:stats_mode={stats}[p];[b][p]paletteuse=dither=none:diff_mode=rectangle"
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", str(src / f"{name}.mp4"), "-vf", vf, str(gif)], check=True)
    print(f"{gif.name}: {gif.stat().st_size // 1024} KB")


def run_sql(page, sql):
    """녹화 전 준비: 에디터를 이 문장으로 바꾸고 실행한다"""
    page.evaluate("() => document.querySelector('.monaco-editor .native-edit-context, .monaco-editor textarea.inputarea').focus()")
    page.keyboard.press("Control+A")
    page.keyboard.insert_text(sql)
    page.keyboard.press("Escape")
    page.wait_for_timeout(600)
    page.keyboard.press("Control+Enter")
    page.wait_for_selector("td[data-cell]")
    # 테이블과 PK 조회가 끝나야 셀을 고칠 수 있다 (행 추가 버튼이 켜진다)
    page.wait_for_selector("button[title='행 추가']:enabled")
    page.wait_for_timeout(800)


def drag(page, kind, delta):
    """패널 경계를 끈다. kind 0: 에디터와 하단 패널 사이(세로), 1: 오른쪽 패널(가로)"""
    axis = "y" if kind == 0 else "x"
    handles = page.locator(f"div.{'cursor-row-resize' if kind == 0 else 'cursor-col-resize'}.shrink-0")
    box = handles.last.bounding_box()
    x, y = box["x"] + box["width"] / 2, box["y"] + box["height"] / 2
    page.mouse.move(x, y)
    page.mouse.down()
    page.mouse.move(x + (delta if axis == "x" else 0), y + (delta if axis == "y" else 0), steps=5)
    page.mouse.up()


def grid_edit(page, frames, db):
    """6. 결과 그리드: 셀 두 개 수정 -> Apply SQL 미리보기 -> Apply -> 확인 -> 적용"""
    # 다시 찍어도 같은 화면이 나오게 고칠 두 행을 처음 값으로 돌린다
    db("UPDATE orders SET status = 'SHIPPED' WHERE id = 2")
    db("UPDATE orders SET amount = (SELECT SUM(quantity * unit_price) FROM order_items WHERE order_id = 4) WHERE id = 4")
    run_sql(page, "SELECT id, receiver, status, amount, ordered_at\nFROM orders\nORDER BY id;")
    page.get_by_text("Apply SQL", exact=True).first.click()
    drag(page, 0, -60)  # 하단 패널을 크게
    drag(page, 1, -180)  # 오른쪽 패널을 넓혀 UPDATE 문이 다 보이게
    r = Recorder(page, frames)
    cell = lambda row, col: page.locator(f'td[data-cell="{row}_{col}"]')
    r.shot(0.9)
    r.click(cell(1, 2), double=True)
    page.keyboard.press("Control+A")
    r.type("DELIVERED")
    r.key("Enter")
    r.click(cell(3, 3), double=True)
    page.keyboard.press("Control+A")
    r.type("19000")
    r.key("Enter", hold=0.4)
    poster = r.shot(1.6)
    r.click(page.get_by_role("button", name="Apply (2)"))
    r.shot(1.5)
    confirm = page.locator("div.fixed.inset-0 button").last
    r.move(confirm)
    page.mouse.click(*r.pos)
    r.live(2.2)
    page.wait_for_timeout(500)
    r.shot(2.0)
    r.save("grid-edit", poster)
    make_gif("grid-edit")
    rows = db("SELECT id, status, amount FROM orders WHERE id IN (2, 4) ORDER BY id")
    print("DB:", rows)
    assert "DELIVERED" in str(rows[0]) and "19000" in str(rows[1]), rows


def set_sql(page, sql):
    """에디터 내용을 바꾼다 (실행하지 않음). 커서는 끝에 둔다"""
    page.evaluate("() => document.querySelector('.monaco-editor .native-edit-context, .monaco-editor textarea.inputarea').focus()")
    page.keyboard.press("Control+A")
    page.keyboard.press("Delete")
    if sql:  # 붙여넣기로 넣는다 (입력으로 넣으면 줄마다 자동 들여쓰기가 더해진다)
        page.evaluate("(t) => navigator.clipboard.writeText(t)", sql)
        page.keyboard.press("Control+V")
    page.keyboard.press("Escape")
    page.wait_for_timeout(500)


def word(page, line, text, nth=0):
    """에디터 line 번째 줄(1부터)에서 text 가 그려진 위치. Recorder.move/click 에 locator 대신 넘긴다"""
    box = page.evaluate("""([line, text, nth]) => {
      const rows = [...document.querySelectorAll('.monaco-editor .view-line')].sort((a, b) => a.getBoundingClientRect().top - b.getBoundingClientRect().top);
      const row = rows[line - 1], full = row.textContent.replaceAll('\\u00a0', ' ');
      let at = -1;
      for (let i = 0; i <= nth; i++) at = full.indexOf(text, at + 1);
      if (at < 0) return null;
      const walk = document.createTreeWalker(row, NodeFilter.SHOW_TEXT), r = document.createRange();
      let pos = 0, n, started = false;
      while ((n = walk.nextNode())) {
        const end = pos + n.length;
        if (!started && at < end) { r.setStart(n, at - pos); started = true; }
        if (started && at + text.length <= end) { r.setEnd(n, at + text.length - pos); break; }
        pos = end;
      }
      const b = r.getBoundingClientRect();
      return { x: b.x, y: b.y, width: b.width, height: b.height };
    }""", [line, text, nth])
    assert box, f"{text!r} is not on line {line}"
    return box


def warm_up(page):
    """접속하고 스키마 캐시를 읽어 둔다 (자동 완성, 정의 보기가 바로 나오게)"""
    run_sql(page, "SELECT id FROM orders WHERE id = 1;")
    page.wait_for_timeout(2500)


def autocomplete(page, frames, db):
    """5. 자동 완성: 테이블 -> 별칭 뒤 컬럼 -> 실행"""
    warm_up(page)
    set_sql(page, "")
    r = Recorder(page, frames)
    popup = page.locator(".suggest-widget.visible")

    def pick(text, want):
        r.type(text, 0.14, settle=250)
        popup.locator(".monaco-list-row", has_text=want).first.wait_for()
        for _ in range(8):  # 원하는 항목이 골라질 때까지 내려간다
            if want in popup.locator(".monaco-list-row.focused").inner_text():
                break
            page.keyboard.press("ArrowDown")
            page.wait_for_timeout(150)
            r.shot(0.3)
        assert want in popup.locator(".monaco-list-row.focused").inner_text()
        shot = r.shot(1.0)
        r.key("Enter", hold=0.6)
        return shot

    r.shot(0.6)
    r.type("SELECT * FROM ", 0.05)
    pick("orderi", "ORDER_ITEMS")
    r.type(" i JOIN ", 0.05)
    pick("ord", "ORDERS")
    page.keyboard.press("Escape")
    r.type(" o ON o.id = i.order_id WHERE ", 0.05)
    page.keyboard.press("Escape")
    poster = pick("o.st", "STATUS")
    r.type(" = 'PAID'", 0.07)
    page.keyboard.press("Escape")
    r.key("Control+Enter", hold=0.3)
    page.locator("th", has_text="UNIT_PRICE").first.wait_for()
    page.wait_for_timeout(500)
    r.shot(1.8)
    r.save("autocomplete", poster)


def definition(page, frames, db):
    """5. 정의 보기: 별칭 hover -> Ctrl+클릭으로 정의 위치 이동 -> Ctrl+Q 정의 보기"""
    warm_up(page)
    drag(page, 0, 190)  # 에디터를 크게
    set_sql(page, "SELECT c.name, c.grade, s.order_count, s.total_amount\nFROM customers c\nJOIN (\n  SELECT o.customer_id, COUNT(*) AS order_count, SUM(o.amount) AS total_amount\n"
                  "  FROM orders o\n  WHERE o.status <> 'CANCELLED'\n  GROUP BY o.customer_id\n) s ON s.customer_id = c.id\nORDER BY s.total_amount DESC;")
    r = Recorder(page, frames)
    r.shot(0.8)
    r.move(word(page, 9, "s.", 0), at=(0.2, 0.5))
    hover = page.locator(".monaco-hover:visible").first
    hover.wait_for()
    page.wait_for_timeout(300)
    r.shot(2.0)
    page.keyboard.down("Control")
    r.caption("Ctrl+Click")
    page.wait_for_timeout(200)
    r.click(word(page, 9, "s.", 0), at=(0.2, 0.5))
    page.keyboard.up("Control")
    r.shot(1.3)
    r.caption(None)
    r.click(word(page, 5, "orders"))
    r.key("Control+Q", hold=0.2)
    page.get_by_text("PK_ORDERS").first.wait_for()
    page.wait_for_timeout(400)
    poster = r.shot(3.0)
    r.key("Escape", hold=0.8)
    r.save("definition", poster)


def query_compare(page, frames, db):
    """5. 쿼리 비교: 복사해 둔 쿼리와 비교 -> 차이 이동 -> 한 곳만 가져와 에디터에 적용"""
    warm_up(page)
    set_sql(page, "-- Order list\nSELECT id, receiver, amount\nFROM orders\nWHERE status = 'PAID'\nORDER BY id;")
    page.evaluate("(t) => navigator.clipboard.writeText(t)", "-- Paid orders\nSELECT id, receiver, amount\nFROM orders\nWHERE status IN ('PAID', 'SHIPPED')\nORDER BY id;")
    r = Recorder(page, frames)
    r.shot(1.0)
    r.key("Control+A", hold=0.6)
    r.key("Control+Alt+D", hold=0.2)
    box = page.locator("[data-query-compare]")
    box.locator(".view-line", has_text="SHIPPED").first.wait_for()
    page.wait_for_timeout(900)
    r.shot(1.8)
    r.key("F7", hold=1.2)
    poster = r.shot(0.6)
    r.key("Alt+ArrowLeft", "Alt+←", hold=1.5)
    r.click(box.get_by_role("button", name="에디터에 적용"))
    page.wait_for_timeout(400)
    r.shot(1.8)
    text = page.locator(".monaco-editor .view-lines").first.inner_text().replace("\u00a0", " ")
    assert "IN ('PAID', 'SHIPPED')" in text and "Order list" in text, text
    r.save("query-compare", poster)


def multi_results(page, frames, db):
    """6. 여러 결과 그리드: 문장마다 Ctrl+\\ 로 새 결과 -> 결과 탭 전환"""
    warm_up(page)
    page.mouse.click(SIZE["width"] - 21, 19)  # 오른쪽 패널을 접어 결과 탭 세 개가 다 보이게
    set_sql(page, "SELECT * FROM customers WHERE grade = 'GOLD';\n\nSELECT * FROM products WHERE stock < 50;\n\nSELECT * FROM v_customer_sales ORDER BY total_amount DESC;")
    r = Recorder(page, frames)
    r.shot(0.6)
    header = lambda name: page.locator("th", has_text=name).first
    r.click(word(page, 1, "customers"))
    r.key("Control+Enter", hold=0.2)
    header("JOINED_AT").wait_for()
    page.wait_for_timeout(300)
    r.shot(1.1)
    for line, name, col in ((3, "products", "STOCK"), (5, "v_customer_sales", "TOTAL_AMOUNT")):
        r.click(word(page, line, name))
        r.key("Control+\\", hold=0.2)
        header(col).wait_for()
        page.wait_for_timeout(300)
        poster = r.shot(1.2)
    for tab, col in (("Result 1", "JOINED_AT"), ("Result 2", "STOCK")):
        r.click(page.locator(f"[data-result-no='{tab[-1]}']"))
        header(col).wait_for()
        r.shot(1.2)
    r.save("multi-results", poster)


def live_template(page, frames, db):
    """11. Live Templates: ij + Tab -> 자리마다 입력하고 Tab -> 실행"""
    warm_up(page)
    set_sql(page, "SELECT o.id, c.name, c.grade, o.status, o.amount\nFROM orders o\n\nWHERE o.status = 'PAID'\nORDER BY o.id;")
    page.keyboard.press("Control+Home")
    page.keyboard.press("ArrowDown")
    page.keyboard.press("ArrowDown")
    r = Recorder(page, frames)
    popup = page.locator(".suggest-widget.visible")

    def tab(hold):
        # 추천 창이 떠 있으면 Tab 이 추천을 고르므로 먼저 닫는다 (창이 없을 때 Esc 는 템플릿 입력을 끝낸다)
        page.wait_for_timeout(500)
        if popup.count():
            page.keyboard.press("Escape")
            page.wait_for_timeout(150)
        r.key("Tab", hold=hold)

    r.shot(0.8)
    r.type("ij", 0.2, settle=400)
    popup.locator(".monaco-list-row.focused", has_text="INNER JOIN").wait_for()
    r.shot(1.2)
    r.key("Tab", hold=1.4)  # 추천 창에서 고른 템플릿을 펼친다
    for i, (text, hold) in enumerate((("customers", 0.5), ("c", 0.7), ("id", 0.5), ("o", 0.5), ("customer_id", 0.6))):
        r.type(text, 0.08)
        if i == 1:
            poster = r.shot(0.9)  # 별칭 두 곳이 함께 바뀐다
        tab(hold)
    line = page.locator(".monaco-editor .view-lines").first.inner_text().replace("\u00a0", " ")
    assert "INNER JOIN customers c ON c.id = o.customer_id" in line, line
    r.key("Control+Enter", hold=0.3)
    page.locator("th", has_text="GRADE").first.wait_for()
    page.wait_for_timeout(500)
    r.shot(1.8)
    r.save("live-template", poster)


def ready(page, sql, wait_for, bottom=0):
    """README 장면 준비: 쿼리를 실행해 두고, bottom 만큼 하단 패널 경계를 옮긴다"""
    run_sql(page, sql)
    page.locator("th", has_text=wait_for).first.wait_for()
    if bottom:
        drag(page, 0, bottom)
    page.wait_for_timeout(600)


def readme_autocomplete(page, frames, db):
    """README 1. 자동 완성으로 조인 쿼리를 쓰고 실행 -> * 를 컬럼으로 바꿔 다시 실행"""
    warm_up(page)
    page.get_by_title("패널 닫기").click()
    set_sql(page, "")
    r = Recorder(page, frames)
    popup = page.locator(".suggest-widget.visible")

    def pick(text, want):
        r.type(text, 0.12, settle=250)
        popup.locator(".monaco-list-row", has_text=want).first.wait_for()
        for _ in range(8):
            if want in popup.locator(".monaco-list-row.focused").inner_text():
                break
            page.keyboard.press("ArrowDown")
            page.wait_for_timeout(150)
            r.shot(0.25)
        assert want in popup.locator(".monaco-list-row.focused").inner_text()
        r.shot(0.8)
        r.key("Enter", hold=0.35)

    def plain(text):
        r.type(text, 0.045)
        page.wait_for_timeout(300)
        if popup.count():
            page.keyboard.press("Escape")
            page.wait_for_timeout(100)

    def run(col):
        r.key("Control+Enter", hold=0.3)
        page.locator("th", has_text=col).first.wait_for()
        page.wait_for_timeout(500)

    r.shot(0.5)
    plain("SELECT * FROM ")
    pick("ord", "orders")
    plain(" o")
    page.keyboard.press("Enter")
    plain("JOIN ")
    pick("cus", "customers")
    plain(" c ON c.id = ")
    pick("o.cus", "customer_id")
    page.keyboard.press("Enter")
    plain("WHERE ")
    pick("o.st", "status")
    plain(" = 'PAID';")
    run("customer_id")
    r.shot(1.2)
    r.click(word(page, 1, "*"), double=True)
    pick("c.na", "name")
    plain(", ")
    pick("c.gr", "grade")
    plain(", ")
    pick("o.am", "amount")
    run("grade")
    r.shot(2.2)
    text = page.locator(".monaco-editor .view-lines").first.inner_text().replace("\u00a0", " ")
    assert "SELECT c.name, c.grade, o.amount FROM orders o" in text and "ON c.id = o.customer_id" in text, text
    r.save_gif("readme-autocomplete")


def readme_goto_column(page, frames, db):
    """README 2-1. 컬럼 바로가기: Ctrl+O -> 이름 일부로 찾아 멀리 있는 컬럼으로 이동 (두 번)"""
    ready(page, "SELECT * FROM shipments ORDER BY id;", "tracking_no", bottom=-120)
    page.get_by_title("패널 닫기").click()
    r = Recorder(page, frames)
    r.shot(0.8)
    r.click(page.locator('td[data-cell="2_1"]'))
    r.shot(0.4)
    for text, want, hold in (("deliv", "delivered_at", 1.8), ("destcity", "dest_city", 1.8)):
        r.key("Control+O", hold=0.7)
        box = page.get_by_placeholder("이동할 컬럼 이름 또는 번호...")
        r.type(text, 0.14, settle=80)
        r.shot(0.7)
        while want not in page.locator("[data-idx].bg-jb-accent\\/25").inner_text():
            r.key("ArrowDown", "↓", hold=0.45)
        r.shot(0.4)
        r.key("Enter", hold=0.5)
        box.wait_for(state="detached")
        page.wait_for_timeout(300)
        r.shot(hold)
    r.save_gif("readme-goto-column")


def readme_json_search(page, frames, db):
    """README 2-2. JSON View: 행을 고르고 검색 -> 찾은 줄을 눌러 그 컬럼으로 이동"""
    ready(page, "SELECT * FROM shipments ORDER BY id;", "tracking_no", bottom=-60)
    drag(page, 1, -120)
    r = Recorder(page, frames)
    r.shot(0.6)
    r.click(page.locator('td[data-cell="1_1"]'))
    r.shot(1.4)
    find = page.get_by_placeholder("키워드 또는")
    r.click(find)
    r.type("city", 0.16, settle=60)
    r.shot(1.6)
    r.click(page.locator("aside [data-hl], aside div.cursor-pointer", has_text='"dest_city"').first)
    page.wait_for_timeout(400)
    r.shot(1.8)
    r.click(find)
    r.key("Control+A", hold=0.3)
    r.type("/_at$/", 0.16, settle=60)
    r.shot(1.4)
    r.click(page.locator("aside div.cursor-pointer", has_text='"delivered_at"').first)
    page.wait_for_timeout(400)
    r.shot(2.0)
    r.save_gif("readme-json-search")


def readme_row_compare(page, frames, db):
    """README 4. 행 비교: 행 번호로 세 행 선택 -> Ctrl+Shift+D -> 다른 컬럼만 -> JSON"""
    ready(page, "SELECT * FROM shipments WHERE order_id = 1042 ORDER BY id;", "tracking_no", bottom=-60)
    r = Recorder(page, frames)
    r.shot(0.8)
    number = lambda i: page.locator(f'tbody tr[data-row="{i}"] td').first
    r.click(number(0))
    page.keyboard.down("Control")
    r.caption("Ctrl+Click")
    r.click(number(1))
    r.click(number(2))
    page.keyboard.up("Control")
    r.shot(0.5)
    r.caption(None)
    r.key("Control+Shift+D", hold=0.4)
    box = page.locator("[aria-labelledby=row-compare-title]")
    box.wait_for()
    page.wait_for_timeout(400)
    r.shot(2.2)
    r.click(box.get_by_text("다른 컬럼만"))
    r.shot(2.4)
    r.click(box.get_by_role("tab", name="JSON"))
    r.shot(2.4)
    r.save_gif("readme-row-compare")


def readme_multi_db(page, frames, db):
    """README 5. 멀티 탭: 대상 세 개 선택 -> 함께 실행 -> 한 그리드 -> 차이"""
    page.get_by_title("패널 닫기").click()
    drag(page, 0, -100)
    r = Recorder(page, frames)
    r.shot(0.5)
    r.click(page.get_by_title("탭 종류 선택해서 추가"))
    r.click(page.get_by_text("멀티 탭 (여러 DB 동시 실행)"))
    page.get_by_text("멀티 탭 대상 DB 선택").wait_for()
    r.shot(0.6)
    for name, _ in README_CONNS:
        row = page.locator("div.fixed label", has_text=name)
        if not row.locator("input").is_checked():
            r.click(row.locator("input"))
    r.click(page.get_by_role("button", name="대상 3개 적용"))
    page.wait_for_timeout(500)
    page.evaluate("() => document.querySelector('.monaco-editor .native-edit-context, .monaco-editor textarea.inputarea').focus()")
    page.keyboard.press("Control+A")
    r.type("SELECT id, name, price, stock FROM products", 0.035)
    page.keyboard.press("Escape")
    r.shot(0.3)
    r.key("Control+Enter", hold=0.3)
    page.locator("th", has_text="CONNECTION").first.wait_for()
    page.wait_for_timeout(600)
    r.shot(1.4)
    r.click(page.locator("th", has_text="id").first, at=(0.25, 0.5))  # 같은 상품끼리 모은다
    r.shot(1.8)
    r.click(page.get_by_role("button", name="차이", exact=True))
    page.locator("[data-status]").first.wait_for()
    page.wait_for_timeout(500)
    r.shot(1.6)
    r.move(page.locator("[data-status=diff]").nth(2), at=(0.7, 0.5))
    r.shot(3.0)
    r.save_gif("readme-multi-db")


SCENES = {
    "grid-edit": grid_edit,
    "autocomplete": autocomplete,
    "definition": definition,
    "query-compare": query_compare,
    "multi-results": multi_results,
    "live-template": live_template,
    "readme-autocomplete": readme_autocomplete,
    "readme-goto-column": readme_goto_column,
    "readme-json-search": readme_json_search,
    "readme-row-compare": readme_row_compare,
    "readme-multi-db": readme_multi_db,
}


def sample_sqlite(path, level):
    """README 장면용 샘플 DB. 값은 모두 행 번호로 계산하고, 환경마다 products 몇 줄만 다르게 한다"""
    given = ("Minji", "Junho", "Sora", "Daniel", "Hana", "Woojin", "Emma", "Lucas")
    family = ("Kim", "Lee", "Park", "Choi", "Jung", "Han", "Yoon")
    cities = ("Seoul", "Busan", "Incheon", "Daegu", "Jeju")
    person = lambda n: f"{given[n % 8]} {family[n % 7]}"
    con = sqlite3.connect(path)
    con.executescript("""
      CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT NOT NULL, city TEXT, grade TEXT NOT NULL, joined_at TEXT NOT NULL);
      CREATE TABLE products (id INTEGER PRIMARY KEY, name TEXT NOT NULL, price INTEGER NOT NULL, stock INTEGER NOT NULL);
      CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER NOT NULL REFERENCES customers (id), status TEXT NOT NULL, amount INTEGER NOT NULL, ordered_at TEXT NOT NULL);
      CREATE TABLE shipments (
        id INTEGER PRIMARY KEY, order_id INTEGER NOT NULL, tracking_no TEXT, carrier TEXT, service TEXT, status TEXT, box_type TEXT, weight_g INTEGER,
        fee INTEGER, insured INTEGER, origin_hub TEXT, origin_city TEXT, transit_hub TEXT, dest_hub TEXT, dest_city TEXT, receiver TEXT,
        created_at TEXT, picked_up_at TEXT, departed_at TEXT, arrived_at TEXT, delivery_note TEXT, delivery_try INTEGER, delivered_at TEXT, signed_by TEXT, options TEXT);
    """)
    con.executemany("INSERT INTO customers VALUES (?,?,?,?,?,?)", [
        (n, person(n), person(n).lower().replace(" ", ".") + f"{n}@example.com", cities[n % 5], ("GOLD", "SILVER", "SILVER", "BASIC", "BASIC", "BASIC")[n % 6], f"2026-0{n % 9 + 1}-15")
        for n in range(1, 51)])
    con.executemany("INSERT INTO orders VALUES (?,?,?,?,?)", [
        (n, n * 17 % 50 + 1, ("PENDING", "PAID", "SHIPPED", "DELIVERED", "PAID")[n % 5], 9000 + n * 37 % 60 * 1000, f"2026-09-{n % 28 + 1:02}") for n in range(1, 201)])
    items = ("Keyboard", "Mouse", "Desk Lamp", "Notebook", "Backpack", "Mug")
    products = {n: [f"{('Compact', 'Classic', 'Pro', 'Light')[n % 4]} {items[n % 6]}", 5000 + n * 37 % 60 * 1000, n * 53 % 200] for n in range(1, 13)}
    if level == "staging":
        products[3][1] += 2000
        products[8][2] = 0
    if level == "development":
        products[3][1] += 2000
        products[5][0] += " (new)"
        del products[10]
        products[13] = ["Sample Item", 1000, 5]
    con.executemany("INSERT INTO products VALUES (?,?,?,?)", [(n, *v) for n, v in products.items()])

    def shipment(n):
        # 1042 번 주문은 네 상자로 나눠 보냈다 (행 비교 장면)
        order, k = (1042, n % 4) if 5 <= n <= 8 else (1036 + n if n < 5 else 1038 + n, n)
        split = order == 1042
        a, b = (0, 1) if split else (n % 5, (n + 2) % 5)
        done = k != 3 if split else n % 3 != 0
        day = 10 if split else n % 18 + 1
        options = {"cold_chain": n % 4 == 0, "gift": {"wrap": n % 2 == 0, "message": "Happy birthday!" if n % 2 == 0 else None},
                   "pickup": {"city": cities[a], "door": f"B{n % 7 + 1}"}, "tags": ["fragile", "express"] if n % 3 == 0 else ["standard"]}
        return (n, order, f"TRK-{202609000 + n * 7}", "Hanbit Express" if split else ("Hanbit Express", "Blue Parcel")[n % 2], ("EXPRESS" if split and k == 3 else "STANDARD"),
                "DELIVERED" if done else "IN_TRANSIT", "M" if split and k != 2 else "SML"[n % 3], 1200 if split and k != 2 else 400 + n * 130, 3500 if not (split and k == 3) else 6000, n % 2 if not split else 0,
                f"{cities[a][:3].upper()}-1", cities[a], "DJN-2", f"{cities[b][:3].upper()}-4", cities[b], person(17 if split else n),
                f"2026-09-{day:02} 09:10", f"2026-09-{day:02} 14:30", f"2026-09-{day:02} 21:05", f"2026-09-{day + 1:02} 06:40",
                "Leave at the door" if split or n % 2 else "Call on arrival", 1 if done else 0, f"2026-09-{day + 1:02} 15:{20 + n:02}" if done else None,
                person(17 if split else n) if done else None, json.dumps(options))
    con.executemany(f"INSERT INTO shipments VALUES ({','.join('?' * 25)})", [shipment(n) for n in range(1, 31)])
    con.commit()
    con.close()


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def call(base, method, path, body=None):
    req = urllib.request.Request(base + path, method=method, data=None if body is None else json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=60) as res:
        text = res.read().decode()
    return json.loads(text) if text else None


@contextlib.contextmanager
def app(tmp, scene=""):
    """임시 서버를 띄우고 샘플 DB 접속만 남긴다. (주소, SQL 실행 함수)를 돌려준다"""
    if scene.startswith("readme-"):
        conns = []
        for name, level in README_CONNS if scene == "readme-multi-db" else [("Shop DB", "development")]:
            file = pathlib.Path(tmp) / f"shop-{level}.db"
            sample_sqlite(file, level)
            conns.append((name, level, f"sqlite://{file.as_posix()}"))
    else:
        url = os.environ.get("MANUAL_ORACLE_URL")
        if not url:
            sys.exit("MANUAL_ORACLE_URL is not set")
        conns = [(CONN_NAME, "development", url)]
    data = pathlib.Path(tmp) / "data"
    data.mkdir()
    base = f"http://127.0.0.1:{free_port()}"
    # --persist 를 쓰지 않으므로 접속 정보가 파일이나 자격 증명 저장소에 남지 않는다
    server = subprocess.Popen([str(EXE), "--port", base.rsplit(":", 1)[1], "--data-dir", str(data)], cwd=ROOT, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(60):
            try:
                urllib.request.urlopen(f"{base}/api/health", timeout=1)
                break
            except OSError:
                time.sleep(0.25)
        for c in call(base, "GET", "/api/connections"):
            call(base, "DELETE", f"/api/connections/{c['id']}")
        for name, level, url in conns:
            call(base, "POST", "/api/connections", {"name": name, "level": level, "connection_url": url, "save_password": False})

        def db(sql):
            res = call(base, "POST", "/api/query/execute", {"targets": [{"id": "manual", "kind": "oracle", "connection_url": url, "sql": sql}]})["outcomes"][0]
            if res.get("error"):
                raise RuntimeError(f"{res['error']}\n{sql}")
            return [r["values"] for r in (res.get("data") or {}).get("rows", [])]

        yield base, db
    finally:
        server.terminate()
        server.wait()


def seed():
    text = (ROOT / "scripts" / "manual-sample-oracle.sql").read_text(encoding="utf-8")
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp, app(tmp) as (_, db):
        for sql in re.split(r"^/\s*$", text, flags=re.M):
            sql = re.sub(r"\A(\s*--.*\n)+", "", sql).strip()
            if sql:
                db(sql)
                print("ok:", sql.splitlines()[0])
        for t in ("customers", "products", "orders", "order_items", "v_customer_sales"):
            print(t, db(f"SELECT COUNT(*) FROM {t}"))


def record(name):
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp, app(tmp, name) as (base, db), sync_playwright() as pw:
        frames = pathlib.Path(tmp) / "frames"
        frames.mkdir()
        browser = pw.chromium.launch()
        zoom = README_ZOOM if name.startswith("readme-") else 1
        size = {k: round(v / zoom) for k, v in SIZE.items()}
        context = browser.new_context(viewport=size, device_scale_factor=SCALE * zoom, locale="ko-KR", permissions=["clipboard-read", "clipboard-write"])
        page = context.new_page()
        page.set_default_timeout(12_000)
        page.goto(base)
        page.wait_for_selector(".monaco-editor .view-lines")
        page.wait_for_timeout(1500)
        try:
            SCENES[name](page, frames, db)
        except Exception:
            page.screenshot(path=str(pathlib.Path(tempfile.gettempdir()) / f"record-{name}-error.png"))
            raise
        browser.close()


if __name__ == "__main__":
    if sys.argv[1:] == ["--seed"]:
        seed()
    else:
        for scene in sys.argv[1:] or SCENES:
            record(scene)

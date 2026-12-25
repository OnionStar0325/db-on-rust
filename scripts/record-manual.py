"""사용 설명서 영상(docs/manual/video)을 녹화한다.

    python scripts/record-manual.py [장면 이름 ...]      # 생략하면 모든 장면

준비: `npm run build` 와 `cargo build -p db-server`, `pip install playwright` + `playwright install chromium`, ffmpeg
- 환경 변수 MANUAL_ORACLE_URL (oracle://계정:비밀번호@호스트:1521/서비스, 비밀번호는 퍼센트 인코딩). 저장소에는 적지 않는다.
- 샘플 데이터가 없으면 먼저 한 번 `python scripts/record-manual.py --seed` (scripts/manual-sample-oracle.sql 을 실행)
- 접속은 임시 서버의 메모리에만 두고 화면에는 접속 이름(CONN_NAME)만 나온다.
- 실시간 녹화 대신 화면을 한 장씩 찍고 장마다 표시 시간을 정한다 (느린 PC 에서도 결과가 같고 글자가 또렷하다).
- 결과: <장면>.mp4 (H.264, 소리 없음), <장면>.png (재생 전에 보이는 대표 화면, poster), README 에 쓰는 장면은 <장면>.gif
"""
import contextlib
import json
import os
import pathlib
import re
import shutil
import socket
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

    def save(self, name, poster):
        OUT.mkdir(parents=True, exist_ok=True)
        lst = self.dir / "list.txt"
        rows = [f"file '{p.name}'\nduration {d:.4f}" for p, d in self.frames]
        lst.write_text("\n".join(rows) + f"\nfile '{self.frames[-1][0].name}'\n", encoding="utf-8")
        subprocess.run(
            ["ffmpeg", "-y", "-loglevel", "error", "-f", "concat", "-safe", "0", "-i", str(lst), "-an", "-r", str(FPS),
             "-c:v", "libx264", "-preset", "veryslow", "-crf", "24", "-tune", "animation", "-pix_fmt", "yuv420p",
             "-movflags", "+faststart", str(OUT / f"{name}.mp4")], check=True)
        shutil.copyfile(poster, OUT / f"{name}.png")
        total = sum(d for _, d in self.frames)
        print(f"{name}: {total:.1f}s, {len(self.frames)} frames, {(OUT / f'{name}.mp4').stat().st_size // 1024} KB")


def make_gif(name, width=900, fps=8):
    """README 용 GIF (GitHub 는 README 안의 저장소 영상을 바로 재생하지 않는다)"""
    gif = OUT / f"{name}.gif"
    vf = f"fps={fps},scale={width}:-2:flags=lanczos,split[a][b];[a]palettegen=max_colors=96:stats_mode=diff[p];[b][p]paletteuse=dither=none:diff_mode=rectangle"
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", str(OUT / f"{name}.mp4"), "-vf", vf, str(gif)], check=True)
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


SCENES = {
    "grid-edit": grid_edit,
    "autocomplete": autocomplete,
    "definition": definition,
    "query-compare": query_compare,
    "multi-results": multi_results,
    "live-template": live_template,
}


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
def app(tmp):
    """임시 서버를 띄우고 샘플 DB 접속 하나만 남긴다. (주소, SQL 실행 함수)를 돌려준다"""
    url = os.environ.get("MANUAL_ORACLE_URL")
    if not url:
        sys.exit("MANUAL_ORACLE_URL is not set")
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
        call(base, "POST", "/api/connections", {"name": CONN_NAME, "level": "development", "connection_url": url, "save_password": False})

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
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp, app(tmp) as (base, db), sync_playwright() as pw:
        frames = pathlib.Path(tmp) / "frames"
        frames.mkdir()
        browser = pw.chromium.launch()
        context = browser.new_context(viewport=SIZE, device_scale_factor=SCALE, locale="ko-KR", permissions=["clipboard-read", "clipboard-write"])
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

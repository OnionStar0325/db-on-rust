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
        box = locator.bounding_box()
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

    def key(self, combo, label=None, hold=0.7):
        show = "(t) => { const k = document.getElementById('__key'); k.textContent = t || ''; k.style.display = t ? 'block' : 'none' }"
        self.page.evaluate(show, label or combo.replace("Control", "Ctrl"))
        self.page.keyboard.press(combo)
        self.page.wait_for_timeout(150)
        self.shot(hold)
        self.page.evaluate(show, None)

    def type(self, text, seconds=0.09):
        for ch in text:
            self.page.keyboard.type(ch)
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


SCENES = {"grid-edit": grid_edit}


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
        page = browser.new_page(viewport=SIZE, device_scale_factor=SCALE, locale="ko-KR")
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

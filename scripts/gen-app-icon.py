"""애플리케이션 아이콘을 만든다: 보라 배경 + 흰 레이어(DB) + 오른쪽 아래 주황 기어 안의 입체 R(Rust).

결과 (모두 아래 도형 정의 하나에서 만든다):
  frontend/src/assets/app-icon.svg        웹 UI 파비콘
  crates/db-desktop/assets/app-icon.ico   실행 파일 리소스 (16~256px)
  crates/db-desktop/assets/app-icon.png   256px (Windows 이외의 창 아이콘)

사용: python scripts/gen-app-icon.py   (Pillow 필요)
"""
import math
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "crates" / "db-desktop" / "assets"
SVG_OUT = ROOT / "frontend" / "src" / "assets" / "app-icon.svg"

SS = 16  # 64 단위 좌표 -> 1024px 로 그린 뒤 축소 (안티앨리어싱)
N = 64 * SS

# ----------------------------------------------------------------------------- 도형 정의 (64x64 좌표)

BG_TOP, BG_BOTTOM = "#8b5cf6", "#4c1d95"
LAYERS_SHIFT = (-3.0, -3.0)  # 기어에 자리를 내주려고 레이어를 왼쪽 위로

GEAR_C, GEAR_K = (44.5, 44.5), 0.72  # 기어 중심, 배율
GEAR_TEETH, GEAR_R0, GEAR_R1, GEAR_R2 = 32, 11.4, 13.6, 16.0  # 톱니 수, 안쪽 구멍, 링 바깥, 톱니 끝
GEAR_TOP, GEAR_BOTTOM, GEAR_SIDE = "#ff7a2e", "#d63c00", "#7c2410"
GEAR_HOLE = "#3b0f78"  # 기어 안쪽 원과 리벳 구멍
GEAR_EXTRUDE = (4, 0.45, 0.45)  # 단계, dx, dy (기어 좌표)
RIVETS, RIVET_AT, RIVET_R, RIVET_HOLE_R = 5, 11.2, 2.3, 0.95

R_OFFSET, R_K = (-7.2, -8.0), 0.5  # 기어 좌표 안에서 R 위치/배율
R_TOP, R_BOTTOM, R_SIDE = "#fff7ed", "#fed7aa", "#9a3412"
R_EXTRUDE = (5, 0.55, 0.55)  # 단계, dx, dy (R 좌표)

SHADOW = (0.0, 1.1, 1.1, "#14052e", 0.65)  # dx, dy, 흐림(표준편차), 색, 불투명도 (기어 좌표)

# R 글자 (27x30): 바깥 윤곽 + 안쪽 구멍. 'C' 는 3차 베지어
R_PATH = "M0 0H15C22 0 26 4 26 9.5C26 14 23.5 17 19.5 18.2L27 30H19.5L12.8 19H7.5V30H0Z" \
         "M7.5 6V13.2H14.5C17.2 13.2 18.6 11.8 18.6 9.6C18.6 7.4 17.2 6 14.5 6Z"
R_OUTER = [("M", 0, 0), ("L", 15, 0), ("C", 22, 0, 26, 4, 26, 9.5), ("C", 26, 14, 23.5, 17, 19.5, 18.2),
           ("L", 27, 30), ("L", 19.5, 30), ("L", 12.8, 19), ("L", 7.5, 19), ("L", 7.5, 30), ("L", 0, 30)]
R_INNER = [("M", 7.5, 6), ("L", 7.5, 13.2), ("L", 14.5, 13.2), ("C", 17.2, 13.2, 18.6, 11.8, 18.6, 9.6),
           ("C", 18.6, 7.4, 17.2, 6, 14.5, 6)]


def gear_outline() -> list[tuple[float, float]]:
    """Rust 로고 스타일의 사다리꼴 톱니 윤곽 (기어 좌표, 중심 0,0)"""
    pts = []
    w1, w2 = math.pi / GEAR_TEETH * 0.78, math.pi / GEAR_TEETH * 0.42
    for i in range(GEAR_TEETH):
        a = 2 * math.pi * i / GEAR_TEETH
        for r, t in ((GEAR_R1, a - w1), (GEAR_R2, a - w2), (GEAR_R2, a + w2), (GEAR_R1, a + w1)):
            pts.append((r * math.sin(t), -r * math.cos(t)))
    return pts


def rivet_centers() -> list[tuple[float, float]]:
    return [(RIVET_AT * math.sin(2 * math.pi * i / RIVETS), -RIVET_AT * math.cos(2 * math.pi * i / RIVETS))
            for i in range(RIVETS)]


def flatten(cmds) -> list[tuple[float, float]]:
    pts: list[tuple[float, float]] = []
    for c in cmds:
        if c[0] in "ML":
            pts.append((c[1], c[2]))
        else:
            (x0, y0), (x1, y1, x2, y2, x3, y3) = pts[-1], c[1:]
            for k in range(1, 25):
                t = k / 24
                u = 1 - t
                pts.append((u**3 * x0 + 3 * u * u * t * x1 + 3 * u * t * t * x2 + t**3 * x3,
                            u**3 * y0 + 3 * u * u * t * y1 + 3 * u * t * t * y2 + t**3 * y3))
    return pts


# ----------------------------------------------------------------------------- SVG

def svg() -> str:
    f = lambda v: f"{v:.3f}".rstrip("0").rstrip(".")
    teeth = "M" + "L".join(f"{f(x)} {f(y)}" for x, y in gear_outline()) + "Z"
    r0 = f(GEAR_R0)
    gear = f"{teeth}M0 -{r0}A{r0} {r0} 0 1 0 0 {r0}A{r0} {r0} 0 1 0 0 -{r0}Z"

    def extrude(d, color, steps, dx, dy):
        return "".join(f'<path d="{d}" fill-rule="evenodd" fill="{color}" transform="translate({f(i * dx)} {f(i * dy)})"/>'
                       for i in range(steps, 0, -1))

    rivets = "".join(f'<circle cx="{f(x)}" cy="{f(y)}" r="{RIVET_R}" fill="url(#gf)"/>'
                     f'<circle cx="{f(x)}" cy="{f(y)}" r="{RIVET_HOLE_R}" fill="{GEAR_HOLE}"/>' for x, y in rivet_centers())
    sdx, sdy, sstd, scol, sop = SHADOW
    return f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
  <!-- scripts/gen-app-icon.py 로 생성 -->
  <defs>
    <linearGradient id="g" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="{BG_TOP}"/>
      <stop offset="1" stop-color="{BG_BOTTOM}"/>
    </linearGradient>
    <linearGradient id="gf" gradientUnits="userSpaceOnUse" x1="0" y1="-{f(GEAR_R2)}" x2="0" y2="{f(GEAR_R2)}">
      <stop offset="0" stop-color="{GEAR_TOP}"/>
      <stop offset="1" stop-color="{GEAR_BOTTOM}"/>
    </linearGradient>
    <linearGradient id="rf" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="0" y2="30">
      <stop offset="0" stop-color="{R_TOP}"/>
      <stop offset="1" stop-color="{R_BOTTOM}"/>
    </linearGradient>
    <filter id="s" x="-40%" y="-40%" width="180%" height="180%">
      <feDropShadow dx="{sdx}" dy="{sdy}" stdDeviation="{sstd}" flood-color="{scol}" flood-opacity="{sop}"/>
    </filter>
  </defs>
  <rect x="2" y="2" width="60" height="60" rx="14" fill="url(#g)"/>
  <g transform="translate({f(LAYERS_SHIFT[0])} {f(LAYERS_SHIFT[1])})">
    <path d="M32 13l19 9.5L32 32 13 22.5z" fill="#ffffff"/>
    <g fill="none" stroke="#ffffff" stroke-width="3.5" stroke-linecap="round" stroke-linejoin="round">
      <path d="M13 32l19 9.5L51 32"/>
      <path d="M13 41.5L32 51l19-9.5"/>
    </g>
  </g>
  <g transform="translate({f(GEAR_C[0])} {f(GEAR_C[1])}) scale({GEAR_K})" filter="url(#s)">
    <circle r="{f(GEAR_R0 + 0.2)}" fill="{GEAR_HOLE}"/>
    {extrude(gear, GEAR_SIDE, *GEAR_EXTRUDE)}
    <path d="{gear}" fill-rule="evenodd" fill="url(#gf)"/>
    {rivets}
    <g transform="translate({f(R_OFFSET[0])} {f(R_OFFSET[1])}) scale({R_K})">
      {extrude(R_PATH, R_SIDE, *R_EXTRUDE)}
      <path d="{R_PATH}" fill-rule="evenodd" fill="url(#rf)"/>
    </g>
  </g>
</svg>
"""


# ----------------------------------------------------------------------------- 래스터

def rgb(h: str) -> tuple[int, int, int]:
    return tuple(int(h[i:i + 2], 16) for i in (1, 3, 5))


def solid(color: str, alpha: float = 1.0) -> Image.Image:
    return Image.new("RGBA", (N, N), rgb(color) + (round(255 * alpha),))


def vgrad(top: str, bottom: str, y0: float, y1: float) -> Image.Image:
    """64 좌표 y0..y1 사이의 세로 그라디언트 (바깥은 끝 색)"""
    a, b = rgb(top), rgb(bottom)
    col = Image.new("RGBA", (1, N))
    for y in range(N):
        t = min(1.0, max(0.0, (y / SS - y0) / (y1 - y0)))
        col.putpixel((0, y), tuple(round(p + (q - p) * t) for p, q in zip(a, b)) + (255,))
    return col.resize((N, N))


def poly_mask(rings, tf, dx=0.0, dy=0.0) -> Image.Image:
    """even-odd: 첫 윤곽을 채우고 나머지 윤곽은 뺀다. tf: 로컬 -> 64 좌표"""
    m = Image.new("L", (N, N), 0)
    d = ImageDraw.Draw(m)
    for i, ring in enumerate(rings):
        d.polygon([(tf(x + dx, y + dy)[0] * SS, tf(x + dx, y + dy)[1] * SS) for x, y in ring], fill=0 if i else 255)
    return m


def circle_mask(cx, cy, r) -> Image.Image:
    m = Image.new("L", (N, N), 0)
    ImageDraw.Draw(m).ellipse([(cx - r) * SS, (cy - r) * SS, (cx + r) * SS, (cy + r) * SS], fill=255)
    return m


def extrude_mask(rings, tf, steps, dx, dy) -> Image.Image:
    m = Image.new("L", (N, N), 0)
    for i in range(1, steps + 1):
        m = ImageChops.lighter(m, poly_mask(rings, tf, i * dx, i * dy))
    return m


def stroke(d: ImageDraw.ImageDraw, pts: list[tuple[float, float]], w: float) -> None:
    """둥근 끝/이음 선 (stroke-linecap/linejoin: round)"""
    white = (255, 255, 255, 255)
    d.line([(x * SS, y * SS) for x, y in pts], fill=white, width=round(w * SS), joint="curve")
    r = w * SS / 2
    for x, y in pts:
        d.ellipse([x * SS - r, y * SS - r, x * SS + r, y * SS + r], fill=white)


def render() -> Image.Image:
    # 대각선 그라디언트 배경
    a, b = rgb(BG_TOP), rgb(BG_BOTTOM)
    grad = Image.new("RGBA", (N, N))
    gp = grad.load()
    for y in range(N):
        for x in range(N):
            t = (x + y) / (2 * (N - 1))
            gp[x, y] = tuple(round(p + (q - p) * t) for p, q in zip(a, b)) + (255,)
    mask = Image.new("L", (N, N), 0)
    ImageDraw.Draw(mask).rounded_rectangle([2 * SS, 2 * SS, 62 * SS, 62 * SS], radius=14 * SS, fill=255)
    img = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    img.paste(grad, (0, 0), mask)

    # 레이어 (DB)
    lx, ly = LAYERS_SHIFT
    sh = lambda pts: [(x + lx, y + ly) for x, y in pts]
    d = ImageDraw.Draw(img)
    d.polygon([((x + lx) * SS, (y + ly) * SS) for x, y in [(32, 13), (51, 22.5), (32, 32), (13, 22.5)]], fill=(255, 255, 255, 255))
    stroke(d, sh([(13, 32), (32, 41.5), (51, 32)]), 3.5)
    stroke(d, sh([(13, 41.5), (32, 51), (51, 41.5)]), 3.5)

    # 기어 + R (별도 레이어에 그린 뒤 그림자와 함께 합성)
    gx, gy = GEAR_C
    g2w = lambda x, y: (gx + GEAR_K * x, gy + GEAR_K * y)
    r2w = lambda x, y: g2w(R_OFFSET[0] + R_K * x, R_OFFSET[1] + R_K * y)
    gear_rings = [gear_outline(), [(GEAR_R0 * math.sin(t), -GEAR_R0 * math.cos(t))
                                   for t in (2 * math.pi * k / 180 for k in range(180))]]
    r_rings = [flatten(R_OUTER), flatten(R_INNER)]
    gear_grad = vgrad(GEAR_TOP, GEAR_BOTTOM, gy - GEAR_K * GEAR_R2, gy + GEAR_K * GEAR_R2)

    layer = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    layer.paste(solid(GEAR_HOLE), (0, 0), circle_mask(gx, gy, GEAR_K * (GEAR_R0 + 0.2)))
    layer.paste(solid(GEAR_SIDE), (0, 0), extrude_mask(gear_rings, g2w, *GEAR_EXTRUDE))
    layer.paste(gear_grad, (0, 0), poly_mask(gear_rings, g2w))
    for x, y in rivet_centers():
        cx, cy = g2w(x, y)
        layer.paste(gear_grad, (0, 0), circle_mask(cx, cy, GEAR_K * RIVET_R))
        layer.paste(solid(GEAR_HOLE), (0, 0), circle_mask(cx, cy, GEAR_K * RIVET_HOLE_R))
    layer.paste(solid(R_SIDE), (0, 0), extrude_mask(r_rings, r2w, *R_EXTRUDE))
    layer.paste(vgrad(R_TOP, R_BOTTOM, r2w(0, 0)[1], r2w(0, 30)[1]), (0, 0), poly_mask(r_rings, r2w))

    sdx, sdy, sstd, scol, sop = SHADOW
    alpha = layer.getchannel("A").point(lambda v: round(v * sop))
    alpha = ImageChops.offset(alpha, round(sdx * GEAR_K * SS), round(sdy * GEAR_K * SS))
    alpha = alpha.filter(ImageFilter.GaussianBlur(sstd * GEAR_K * SS))
    shadow = solid(scol)
    shadow.putalpha(alpha)
    img.alpha_composite(shadow)
    img.alpha_composite(layer)
    return img


def main() -> None:
    SVG_OUT.write_text(svg(), encoding="utf-8")
    OUT.mkdir(parents=True, exist_ok=True)
    big = render()
    big.resize((256, 256), Image.LANCZOS).save(OUT / "app-icon.png")
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    big.resize((256, 256), Image.LANCZOS).save(OUT / "app-icon.ico", sizes=[(s, s) for s in sizes])
    print(f"OK -> {SVG_OUT}, {OUT}")


if __name__ == "__main__":
    main()

"""애플리케이션 아이콘(frontend/src/assets/app-icon.svg 와 같은 도형)을 래스터로 만든다.

결과:
  crates/db-desktop/assets/app-icon.ico   실행 파일 리소스 (16~256px)
  crates/db-desktop/assets/app-icon.png   256px (Windows 이외의 창 아이콘)

사용: python scripts/gen-app-icon.py   (Pillow 필요)
"""
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "crates" / "db-desktop" / "assets"

SS = 16  # 64 단위 좌표 -> 1024px 로 그린 뒤 축소 (안티앨리어싱)
N = 64 * SS
TOP, BOTTOM = (0x8B, 0x5C, 0xF6), (0x4C, 0x1D, 0x95)
WHITE = (255, 255, 255, 255)


def p(x: float, y: float) -> tuple[float, float]:
    return (x * SS, y * SS)


def stroke(d: ImageDraw.ImageDraw, pts: list[tuple[float, float]], w: float) -> None:
    """둥근 끝/이음 선 (stroke-linecap/linejoin: round)"""
    d.line([p(*q) for q in pts], fill=WHITE, width=round(w * SS), joint="curve")
    r = w * SS / 2
    for q in pts:
        x, y = p(*q)
        d.ellipse([x - r, y - r, x + r, y + r], fill=WHITE)


def render() -> Image.Image:
    # 대각선 그라디언트 배경
    grad = Image.new("RGBA", (N, N))
    gp = grad.load()
    for y in range(N):
        for x in range(N):
            t = (x + y) / (2 * (N - 1))
            gp[x, y] = tuple(round(a + (b - a) * t) for a, b in zip(TOP, BOTTOM)) + (255,)

    mask = Image.new("L", (N, N), 0)
    ImageDraw.Draw(mask).rounded_rectangle([p(2, 2), p(62, 62)], radius=14 * SS, fill=255)
    img = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    img.paste(grad, (0, 0), mask)

    d = ImageDraw.Draw(img)
    d.polygon([p(32, 13), p(51, 22.5), p(32, 32), p(13, 22.5)], fill=WHITE)
    stroke(d, [(13, 32), (32, 41.5), (51, 32)], 3.5)
    stroke(d, [(13, 41.5), (32, 51), (51, 41.5)], 3.5)
    return img


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    big = render()
    big.resize((256, 256), Image.LANCZOS).save(OUT / "app-icon.png")
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    big.resize((256, 256), Image.LANCZOS).save(OUT / "app-icon.ico", sizes=[(s, s) for s in sizes])
    print(f"OK -> {OUT}")


if __name__ == "__main__":
    main()

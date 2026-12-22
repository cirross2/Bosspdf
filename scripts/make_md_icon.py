"""assets/pdf_doc_icon.ico에서 빨간 이름표 글자만 MD로 바꿔 assets/md_doc_icon.ico를 만든다.
PDF 아이콘을 바꾸면 다시 실행한다: python scripts/make_md_icon.py (Pillow 필요)"""
import io
import struct
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ASSETS = Path(__file__).resolve().parent.parent / "assets"
RED = (190, 4, 18, 255)
WHITE = (255, 255, 255, 255)
# 작은 크기는 글꼴로 그리면 뭉개져서 점으로 찍는다
SMALL = ["#...#.###.", "##.##.#..#", "#.#.#.#..#", "#...#.#..#", "#...#.###."]


def badge_box(im):
    """아래쪽 절반에서 빨간 이름표가 차지하는 칸 (깃펜은 위쪽이라 빠진다)"""
    top = im.height * 13 // 20
    px = im.load()
    red = [(x, y) for y in range(top, im.height) for x in range(im.width)
           if px[x, y][3] > 200 and px[x, y][0] > 130 and px[x, y][1] < 90]
    xs, ys = [p[0] for p in red], [p[1] for p in red]
    return min(xs), min(ys), max(xs) + 1, max(ys) + 1


def to_md(im):
    x0, y0, x1, y1 = badge_box(im)
    if im.width <= 32:
        w, h = len(SMALL[0]), len(SMALL)
        # 글자가 들어갈 만큼만 이름표를 넓힌다 (아래 끝은 그대로)
        y0 = min(y0, y1 - h - 2)
        if x1 - x0 < w + 2:
            x0 = (x0 + x1 - w - 2) // 2
            x1 = x0 + w + 2
        ImageDraw.Draw(im).rectangle((x0, y0, x1 - 1, y1 - 1), fill=RED)
        ox, oy = x0 + (x1 - x0 - w) // 2, y0 + (y1 - y0 - h) // 2
        for y, row in enumerate(SMALL):
            for x, c in enumerate(row):
                if c == "#":
                    im.putpixel((ox + x, oy + y), WHITE)
        return im
    k = 8
    bw, bh = (x1 - x0) * k, (y1 - y0) * k
    badge = Image.new("RGBA", (bw, bh))
    d = ImageDraw.Draw(badge)
    d.rounded_rectangle((0, 0, bw - 1, bh - 1), radius=bh * 0.13, fill=RED)
    d.text((bw / 2, bh / 2), "MD", font=ImageFont.truetype("segoeuib.ttf", int(bh * 0.86)), fill=WHITE, anchor="mm")
    im.alpha_composite(badge.resize((x1 - x0, y1 - y0), Image.LANCZOS), (x0, y0))
    return im


def main():
    ico = Image.open(ASSETS / "pdf_doc_icon.ico")
    frames = []
    for size in sorted(ico.info["sizes"]):
        ico.size = size
        buf = io.BytesIO()
        to_md(ico.convert("RGBA")).save(buf, "PNG")
        frames.append((size[0], buf.getvalue()))
    # Pillow의 ICO 저장은 크기마다 다른 그림을 넣기 까다로워 직접 묶는다
    out, offset = struct.pack("<HHH", 0, 1, len(frames)), 6 + 16 * len(frames)
    for size, data in frames:
        out += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    (ASSETS / "md_doc_icon.ico").write_bytes(out + b"".join(d for _, d in frames))


main()

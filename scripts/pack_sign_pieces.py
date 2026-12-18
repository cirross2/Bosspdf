# 보스가 아이패드로 그린 음절 조각(E:\코딩\BossSignature\pieces\<음절>_1.json)을 BossPDF에 넣을 한 파일로 묶는다.
# 조각을 다시 그렸으면 이걸 돌린 뒤 빌드한다:  python scripts\pack_sign_pieces.py [조각 폴더]
# 결과 assets/sign_pieces.json = {"음절": [maxW, [[x, y, 필압, x, y, 필압, ...], ...획]]} (시각·자리 정보는 버린다)
import json, pathlib, sys

src = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else r"E:\코딩\BossSignature\pieces")
out = pathlib.Path(__file__).resolve().parent.parent / "assets" / "sign_pieces.json"
pack = {}
for f in sorted(src.glob("*_1.json")):
    v = json.loads(f.read_text(encoding="utf-8"))
    strokes = [[n for p in s for n in (round(p[0], 1), round(p[1], 1), round(p[2], 2) if len(p) > 2 else 0.5)] for s in v["strokes"] if s]
    if strokes:
        pack[v.get("s") or f.name.split("_")[0]] = [v.get("maxW", 16), strokes]
out.write_text(json.dumps(pack, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")
print(f"{len(pack)}자 -> {out} ({out.stat().st_size:,} bytes)")

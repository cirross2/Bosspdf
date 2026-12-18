//! 손글씨 조각 사인: 보스가 아이패드로 그린 음절 조각(assets/sign_pieces.json, scripts/pack_sign_pieces.py로 묶음)을
//! 이름 글자대로 겹쳐 사인 그림을 만든다. BossSignature Studio(src/our_pieces.rs)와 같은 배치 방식이다:
//! 조각마다 몸통 상자(점들의 12~88%)로 높이를 맞추고 왼쪽부터 늘어놓은 뒤, 글자마다 간격·높낮이·크기와 전체 기울기를 준다.

use crate::sign::SigImage;
use resvg::tiny_skia::{LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};
use std::collections::HashMap;
use std::sync::OnceLock;

struct Piece {
    max_w: f32,
    strokes: Vec<Vec<(f32, f32, f32)>>,
}

fn pieces() -> &'static HashMap<String, Piece> {
    static P: OnceLock<HashMap<String, Piece>> = OnceLock::new();
    P.get_or_init(|| {
        let v: serde_json::Value = serde_json::from_str(include_str!("../assets/sign_pieces.json")).unwrap_or_default();
        let Some(map) = v.as_object() else { return HashMap::new() };
        map.iter()
            .filter_map(|(k, e)| {
                let max_w = e.get(0)?.as_f64()? as f32;
                let strokes = e.get(1)?.as_array()?.iter().filter_map(|s| {
                    let n: Vec<f32> = s.as_array()?.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect();
                    Some(n.chunks_exact(3).map(|c| (c[0], c[1], c[2])).collect::<Vec<_>>())
                });
                Some((k.clone(), Piece { max_w, strokes: strokes.filter(|s| !s.is_empty()).collect() }))
            })
            .filter(|(_, p)| !p.strokes.is_empty())
            .collect()
    })
}

/// 글자 몸통 상자: 점들의 12~88% 자리 (길게 뻗은 꼬리·밑줄에 끌려가지 않게)
fn core(p: &Piece) -> (f32, f32, f32, f32) {
    let mut xs: Vec<f32> = p.strokes.iter().flatten().map(|q| q.0).collect();
    let mut ys: Vec<f32> = p.strokes.iter().flatten().map(|q| q.1).collect();
    xs.sort_by(f32::total_cmp);
    ys.sort_by(f32::total_cmp);
    let at = |v: &Vec<f32>, f: f32| v[((v.len() - 1) as f32 * f) as usize];
    (at(&xs, 0.12), at(&ys, 0.12), at(&xs, 0.88), at(&ys, 0.88))
}

/// 글자 하나의 배치: gap = 앞 글자와 사이 px(음수면 겹침), dy = 높낮이 px(아래가 +), size = 크기 배수
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Letter {
    pub gap: f32,
    pub dy: f32,
    pub size: f32,
}

/// 스튜디오와 같은 기본값: 겹침 -20, 성 크기 1, 나머지 0.8
pub fn default_letters(n: usize) -> Vec<Letter> {
    (0..n).map(|i| Letter { gap: -20.0, dy: 0.0, size: if i == 0 { 1.0 } else { 0.8 } }).collect()
}

/// 이름에서 한글 음절만 뽑는다. 두세 글자가 아니거나 안 그린 음절이 있으면 알림 문구
pub fn syllables(name: &str) -> Result<Vec<String>, String> {
    let cs: Vec<String> = name.chars().filter(|c| ('가'..='힣').contains(c)).map(String::from).collect();
    if !(2..=3).contains(&cs.len()) {
        return Err("두 글자나 세 글자 한글 이름만 됩니다".into());
    }
    if let Some(s) = cs.iter().find(|s| !pieces().contains_key(*s)) {
        return Err(format!("'{s}' 조각은 아직 그리지 않았습니다"));
    }
    Ok(cs)
}

/// 이름 → 사인 그림 (투명 배경, 잉크 둘레만, 긴 변이 max_side 픽셀 이하·최대 3배)
pub fn compose(name: &str, letters: &[Letter], tilt_deg: f32, ink: (u8, u8, u8), max_side: f32) -> Result<SigImage, String> {
    let cs = syllables(name)?;
    const H: f32 = 240.0; // 크기 1일 때 글자 몸통 높이
    let (sn, cn) = tilt_deg.to_radians().sin_cos();
    let mut lines: Vec<Vec<(f32, f32, f32)>> = Vec::new();
    let mut cursor = 0.0;
    for (i, syl) in cs.iter().enumerate() {
        let p = &pieces()[syl];
        let l = letters.get(i).copied().unwrap_or(Letter { gap: -20.0, dy: 0.0, size: 0.8 });
        let (x0, y0, x1, y1) = core(p);
        let sc = H * l.size.clamp(0.2, 3.0) / (y1 - y0).max(40.0);
        if i > 0 {
            cursor += l.gap;
        }
        let (ox, oy) = (cursor - x0 * sc, 300.0 + l.dy - (y0 + y1) / 2.0 * sc);
        cursor += (x1 - x0) * sc;
        for s in &p.strokes {
            lines.push(
                s.iter()
                    .map(|&(x, y, pr)| {
                        let (x, y) = (ox + x * sc, oy + y * sc);
                        (x * cn - (y - 300.0) * sn, 300.0 + x * sn + (y - 300.0) * cn, (1.5 + (p.max_w - 1.5) * pr.clamp(0.0, 1.0).powf(1.5)) * sc.sqrt())
                    })
                    .collect(),
            );
        }
    }
    let (x0, y0, x1, y1) = lines.iter().flatten().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |b, p| {
        (b.0.min(p.0 - p.2), b.1.min(p.1 - p.2), b.2.max(p.0 + p.2), b.3.max(p.1 + p.2))
    });
    if x1 < x0 {
        return Err("그릴 획이 없습니다".into());
    }
    let pad = 4.0;
    let scale = (max_side / (x1 - x0 + 2.0 * pad).max(y1 - y0 + 2.0 * pad)).min(3.0);
    let (w, h) = (((x1 - x0 + 2.0 * pad) * scale).ceil() as u32 + 1, ((y1 - y0 + 2.0 * pad) * scale).ceil() as u32 + 1);
    let mut pix = Pixmap::new(w, h).ok_or("그림 만들기 실패")?;
    let mut paint = Paint::default();
    paint.set_color_rgba8(ink.0, ink.1, ink.2, 255);
    paint.anti_alias = true;
    let tf = Transform::from_row(scale, 0.0, 0.0, scale, (pad - x0) * scale, (pad - y0) * scale);
    for s in &lines {
        for w in s.windows(2) {
            let mut pb = PathBuilder::new();
            pb.move_to(w[0].0, w[0].1);
            pb.line_to(w[1].0, w[1].1);
            let Some(path) = pb.finish() else { continue };
            let st = Stroke { width: (w[0].2 + w[1].2) / 2.0, line_cap: LineCap::Round, ..Default::default() };
            pix.stroke_path(&path, &paint, &st, tf, None);
        }
    }
    // tiny-skia는 미리 곱한 알파: 잉크가 한 색이라 색은 잉크 색 그대로 두고 알파만 쓴다
    let mut rgba = pix.take();
    for px in rgba.chunks_exact_mut(4) {
        if px[3] != 0 {
            px[..3].copy_from_slice(&[ink.0, ink.1, ink.2]);
        }
    }
    Ok(SigImage { w, h, rgba })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composes_names_from_packed_pieces() {
        assert_eq!(pieces().len(), 394, "assets/sign_pieces.json의 음절 수");
        let l = default_letters(3);
        let img = compose("백도윤", &l, 0.0, (20, 30, 90), 800.0).unwrap();
        assert!(img.w.max(img.h) <= 800 + 1 && img.rgba.chunks_exact(4).any(|p| p[3] == 255));
        assert_eq!(img.rgba[3], 0, "배경 투명");
        // 간격을 벌리면 넓어진다(같은 배율이 되도록 크게 잡는다)
        let wide: Vec<Letter> = l.iter().map(|x| Letter { gap: 120.0, ..*x }).collect();
        assert!(compose("백도윤", &wide, 0.0, (0, 0, 0), 1e5).unwrap().w > compose("백도윤", &l, 0.0, (0, 0, 0), 1e5).unwrap().w);
        assert!(compose("이연", &default_letters(2), 0.0, (0, 0, 0), 600.0).is_ok());
        assert!(syllables("남궁민수").is_err() && syllables("홍").is_err());
    }
}

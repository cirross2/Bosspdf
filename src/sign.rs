//! 서명·도장 그림(PNG·SVG) 불러오기와 놓을 자리 계산.
//! 자리는 페이지 왼쪽 위 기준 pt(아래로 +y)로, 그림 가운데·크기·회전(시계 방향 도)·기울기(가로로 미는 각, 도)로 나타낸다.

/// 불러온 그림 (가장자리의 투명한 여백은 잘라 둔다, 곧은 알파 RGBA)
#[derive(Clone, Default)]
pub struct SigImage {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// 그림을 놓은 자리
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
    pub rot: f32,
    pub skew: f32,
}

/// 불러온 그림의 긴 변 최대 픽셀(너무 큰 그림은 줄여서 PDF를 가볍게 한다)
const MAX_SIDE: u32 = 2000;
pub const SKEW_MAX: f32 = 60.0;

/// 파일을 읽어 그림으로 만든다. SVG는 resvg로 그린다.
pub fn load(path: &std::path::Path) -> Result<SigImage, String> {
    let data = std::fs::read(path).map_err(|e| format!("파일을 읽을 수 없습니다: {e}"))?;
    let is_svg = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz"));
    let img = if is_svg { load_svg(&data)? } else { load_raster(&data)? };
    Ok(clean(img))
}

pub fn is_supported(path: &std::path::Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "svg" | "svgz"))
}

fn load_raster(data: &[u8]) -> Result<SigImage, String> {
    let mut img = image::load_from_memory(data).map_err(|e| format!("그림을 읽을 수 없습니다: {e}"))?.to_rgba8();
    if img.width().max(img.height()) > MAX_SIDE {
        let k = MAX_SIDE as f32 / img.width().max(img.height()) as f32;
        let (w, h) = (((img.width() as f32 * k).round() as u32).max(1), ((img.height() as f32 * k).round() as u32).max(1));
        img = image::imageops::resize(&img, w, h, image::imageops::FilterType::Lanczos3);
    }
    Ok(SigImage { w: img.width(), h: img.height(), rgba: img.into_raw() })
}

fn load_svg(data: &[u8]) -> Result<SigImage, String> {
    let mut opt = resvg::usvg::Options::default();
    opt.fontdb_mut().load_system_fonts();
    let tree = resvg::usvg::Tree::from_data(data, &opt).map_err(|e| format!("SVG를 읽을 수 없습니다: {e}"))?;
    let size = tree.size();
    // 긴 변이 MAX_SIDE 픽셀이 되게 그린다(서명은 보통 작게 그려져 있어 크게 키워도 선명하다)
    let k = MAX_SIDE as f32 / size.width().max(size.height()).max(1.0);
    let (w, h) = (((size.width() * k).ceil() as u32).max(1), ((size.height() * k).ceil() as u32).max(1));
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h).ok_or("SVG 크기가 잘못되었습니다")?;
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(k, k), &mut pixmap.as_mut());
    // tiny-skia는 미리 곱한 알파이므로 곧은 알파로 되돌린다
    let mut rgba = pixmap.take();
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    Ok(SigImage { w, h, rgba })
}

/// 투명한 곳이 하나도 없는 그림(흰 종이에 쓴 서명 사진 등)은 흰 바탕을 투명하게 하고, 가장자리의 빈 여백을 잘라 낸다.
fn clean(mut img: SigImage) -> SigImage {
    if img.rgba.chunks_exact(4).all(|p| p[3] == 255) {
        for p in img.rgba.chunks_exact_mut(4) {
            // 가장 어두운 채널이 밝을수록 투명하게 (215 이하는 그대로, 250 이상은 완전히 투명)
            let m = p[0].min(p[1]).min(p[2]) as f32;
            let keep = ((250.0 - m) / 35.0).clamp(0.0, 1.0);
            p[3] = (keep * 255.0).round() as u8;
        }
    }
    let (w, h) = (img.w as usize, img.h as usize);
    let solid = |x: usize, y: usize| img.rgba[(y * w + x) * 4 + 3] > 8;
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0usize, 0usize);
    for y in 0..h {
        for x in 0..w {
            if solid(x, y) {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x0 >= x1 || (x0 == 0 && y0 == 0 && x1 == w && y1 == h) {
        return img; // 다 비었거나 자를 것이 없다
    }
    let (nw, nh) = (x1 - x0, y1 - y0);
    let mut out = Vec::with_capacity(nw * nh * 4);
    for y in y0..y1 {
        out.extend_from_slice(&img.rgba[(y * w + x0) * 4..(y * w + x1) * 4]);
    }
    SigImage { w: nw as u32, h: nh as u32, rgba: out }
}

impl Place {
    /// 그림 안의 점(s, t: 0~1, t=0이 그림 위쪽)이 페이지의 어디에 오는지
    pub fn map(&self, s: f32, t: f32) -> (f32, f32) {
        let (u, v) = ((s - 0.5) * self.w, (t - 0.5) * self.h);
        let u = u + v * self.skew.to_radians().tan();
        let (sin, cos) = self.rot.to_radians().sin_cos();
        (u * cos - v * sin + self.cx, u * sin + v * cos + self.cy)
    }

    /// 페이지의 점이 그림 안의 어디인지 (map의 거꾸로)
    pub fn unmap(&self, x: f32, y: f32) -> (f32, f32) {
        let (dx, dy) = (x - self.cx, y - self.cy);
        let (sin, cos) = self.rot.to_radians().sin_cos();
        let (u, v) = (dx * cos + dy * sin, -dx * sin + dy * cos);
        let u = u - v * self.skew.to_radians().tan();
        (u / self.w.max(1e-3) + 0.5, v / self.h.max(1e-3) + 0.5)
    }

    /// 네 모서리를 감싸는 사각형 [x0, y0, x1, y1]
    pub fn bounds(&self) -> [f32; 4] {
        let pts = [self.map(0.0, 0.0), self.map(1.0, 0.0), self.map(0.0, 1.0), self.map(1.0, 1.0)];
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for (x, y) in pts {
            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        }
        b
    }

    pub fn contains(&self, x: f32, y: f32, margin_pt: f32) -> bool {
        let (s, t) = self.unmap(x, y);
        let (ms, mt) = (margin_pt / self.w.max(1.0), margin_pt / self.h.max(1.0));
        s >= -ms && s <= 1.0 + ms && t >= -mt && t <= 1.0 + mt
    }

    /// PDF 그림 공간(왼쪽 아래 (0,0), 오른쪽 위 (1,1))을 이 자리로 옮기는 행렬 [a b c d e f] (페이지 좌표 기준)
    pub fn image_matrix(&self) -> [f32; 6] {
        let o = self.map(0.0, 1.0);
        let s = self.map(1.0, 1.0);
        let t = self.map(0.0, 0.0);
        [s.0 - o.0, s.1 - o.1, t.0 - o.0, t.1 - o.1, o.0, o.1]
    }
}

/// 화면 미리보기: zoom(px/pt) 배율로, 자리를 감싸는 사각형만 한 그림을 그린다(바깥은 투명).
/// 돌려주는 값: (가로, 세로, RGBA 곧은 알파)
pub fn preview(img: &SigImage, place: &Place, zoom: f32) -> (u32, u32, Vec<u8>) {
    let b = place.bounds();
    // 너무 크게 확대해도 미리보기는 2400픽셀을 넘지 않게(손잡이로 끄는 동안 느려지지 않게)
    let zoom = zoom.min(2400.0 / (b[2] - b[0]).max(b[3] - b[1]).max(1.0));
    let (w, h) = ((((b[2] - b[0]) * zoom).ceil() as u32).max(1), (((b[3] - b[1]) * zoom).ceil() as u32).max(1));
    let mut out = vec![0u8; (w * h * 4) as usize];
    let (iw, ih) = (img.w as f32, img.h as f32);
    for py in 0..h {
        for px in 0..w {
            let x = b[0] + (px as f32 + 0.5) / zoom;
            let y = b[1] + (py as f32 + 0.5) / zoom;
            let (s, t) = place.unmap(x, y);
            if !(0.0..1.0).contains(&s) || !(0.0..1.0).contains(&t) {
                continue;
            }
            let c = sample(img, s * iw - 0.5, t * ih - 0.5);
            let i = ((py * w + px) * 4) as usize;
            out[i..i + 4].copy_from_slice(&c);
        }
    }
    (w, h, out)
}

/// 두 줄 사이 보간(알파를 곱해서 섞어 가장자리에 검은 테가 생기지 않게)
fn sample(img: &SigImage, fx: f32, fy: f32) -> [u8; 4] {
    let (w, h) = (img.w as i32, img.h as i32);
    let (x0, y0) = (fx.floor() as i32, fy.floor() as i32);
    let (ax, ay) = (fx - x0 as f32, fy - y0 as f32);
    let mut acc = [0f32; 4];
    for (dx, dy, k) in [(0, 0, (1.0 - ax) * (1.0 - ay)), (1, 0, ax * (1.0 - ay)), (0, 1, (1.0 - ax) * ay), (1, 1, ax * ay)] {
        let (x, y) = ((x0 + dx).clamp(0, w - 1), (y0 + dy).clamp(0, h - 1));
        let p = &img.rgba[((y * w + x) * 4) as usize..][..4];
        let a = p[3] as f32 * k;
        acc[0] += p[0] as f32 * a;
        acc[1] += p[1] as f32 * a;
        acc[2] += p[2] as f32 * a;
        acc[3] += a;
    }
    if acc[3] <= 0.0 {
        return [0; 4];
    }
    [(acc[0] / acc[3]) as u8, (acc[1] / acc[3]) as u8, (acc[2] / acc[3]) as u8, acc[3].round().min(255.0) as u8]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_and_unmap_agree() {
        let p = Place { cx: 100.0, cy: 200.0, w: 80.0, h: 30.0, rot: 25.0, skew: -15.0 };
        for (s, t) in [(0.0, 0.0), (1.0, 0.0), (0.3, 0.8), (1.0, 1.0)] {
            let (x, y) = p.map(s, t);
            let (s2, t2) = p.unmap(x, y);
            assert!((s - s2).abs() < 1e-4 && (t - t2).abs() < 1e-4, "{s},{t} -> {s2},{t2}");
        }
        // 돌리지 않으면 감싸는 사각형은 그대로
        let q = Place { rot: 0.0, skew: 0.0, ..p };
        assert_eq!(q.bounds(), [60.0, 185.0, 140.0, 215.0]);
        assert!(q.contains(100.0, 200.0, 0.0) && !q.contains(200.0, 200.0, 2.0));
    }

    #[test]
    fn white_background_becomes_transparent_and_trimmed() {
        // 4x3 흰 바탕 가운데 검은 점 하나
        let mut rgba = vec![255u8; 4 * 3 * 4];
        let i = (1 * 4 + 2) * 4;
        rgba[i..i + 3].copy_from_slice(&[0, 0, 0]);
        let img = clean(SigImage { w: 4, h: 3, rgba });
        assert_eq!((img.w, img.h), (1, 1));
        assert_eq!(img.rgba, vec![0, 0, 0, 255]);
    }
}

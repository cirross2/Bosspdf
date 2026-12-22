//! MD(마크다운) 파일 열기: MD → HTML(pulldown-cmark) → MuPDF가 A4 쪽으로 배치 → 메모리 속 PDF.
//! 그 뒤로는 보통 PDF와 똑같이 보기·마크업·이미지로 내보내기·인쇄·PDF로 저장을 쓴다. 원래 .md 파일은 건드리지 않는다.

use mupdf::pdf::PdfDocument;
use mupdf::Document;
use std::path::Path;

pub fn is_markdown(path: &str) -> bool {
    Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown"))
}

/// 화면·인쇄용 모양 (MuPDF HTML이 읽는 CSS만)
const CSS: &str = r#"
@page { margin: 48pt 54pt; }
body { font-family: "Malgun Gothic", sans-serif; font-size: 10.5pt; line-height: 1.55; color: #1d1d1f; margin: 0; }
h1 { font-size: 20pt; margin: 0 0 10pt 0; padding-bottom: 4pt; border-bottom: 1pt solid #d2d2d7; }
h2 { font-size: 15pt; margin: 16pt 0 8pt 0; padding-bottom: 3pt; border-bottom: 0.5pt solid #e5e5ea; }
h3 { font-size: 12.5pt; margin: 14pt 0 6pt 0; }
h4, h5, h6 { font-size: 11pt; margin: 12pt 0 4pt 0; }
p, ul, ol, table, pre, blockquote { margin: 0 0 8pt 0; }
code { font-family: monospace; font-size: 9.5pt; background-color: #f2f2f7; }
pre { font-family: monospace; font-size: 9pt; background-color: #f5f5f7; padding: 8pt; border: 0.5pt solid #e5e5ea; white-space: pre-wrap; }
pre code { background-color: transparent; }
blockquote { margin-left: 0; padding-left: 10pt; border-left: 3pt solid #d2d2d7; color: #515154; }
table { border-collapse: collapse; }
th, td { border: 0.5pt solid #c7c7cc; padding: 3pt 6pt; }
th { background-color: #f2f2f7; }
img { max-width: 100%; }
hr { border: 0; border-top: 0.5pt solid #d2d2d7; }
a { color: #0066cc; }
"#;

/// MD 글을 HTML 문서로. base는 MD 파일이 있는 폴더(그림의 상대 경로를 찾는 곳)
pub fn to_html(text: &str, base: Option<&Path>) -> String {
    use pulldown_cmark::{html, Event, Options, Parser, Tag};
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    // 내 PC에 있는 그림은 data: 주소로 넣는다(메모리에서 여는 HTML이라 MuPDF가 상대 경로를 못 찾는다)
    let events = Parser::new_ext(text, opts).map(|e| match e {
        Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
            let inlined = base.and_then(|b| inline_image(b, &dest_url)).map(Into::into).unwrap_or(dest_url);
            Event::Start(Tag::Image { link_type, dest_url: inlined, title, id })
        }
        // MuPDF는 HTML 체크 칸(input)을 그리지 않으므로 글자로 바꾼다
        Event::TaskListMarker(done) => Event::Text(if done { "■ " } else { "□ " }.into()),
        e => e,
    });
    let mut body = String::new();
    html::push_html(&mut body, events);
    format!("<!DOCTYPE html><html><head><meta charset=\"utf-8\"><style>{CSS}</style></head><body>{body}</body></html>")
}

fn inline_image(base: &Path, src: &str) -> Option<String> {
    if src.contains("://") || src.starts_with("data:") {
        return None; // shortcut: 인터넷 그림은 받지 않는다(빈 자리로 나옴), 필요해지면 내려받기 추가
    }
    let path = base.join(src.split(['?', '#']).next()?.replace("%20", " "));
    let mime = match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        _ => return None,
    };
    let data = std::fs::read(path).ok()?;
    Some(format!("data:{mime};base64,{}", base64(&data)))
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// MD 파일을 A4 쪽의 PDF 문서로 만든다
pub fn open_as_pdf(path: &str) -> Result<PdfDocument, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("파일을 읽을 수 없습니다: {e}"))?;
    let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).into_owned();
    let html = to_html(&text, Path::new(path).parent());
    let mut doc = Document::from_bytes(html.as_bytes(), "html").map_err(|e| format!("MD 문서를 읽을 수 없습니다: {e}"))?;
    doc.layout(595.0, 842.0, 11.0).map_err(|e| e.to_string())?;
    doc.convert_to_pdf(0, -1, 0).map_err(|e| format!("MD 문서를 쪽으로 만들 수 없습니다: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_known_values() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn markdown_becomes_searchable_pdf_pages() {
        crate::fonts::install();
        let dir = std::env::temp_dir().join("bosspdf_md_test");
        std::fs::create_dir_all(&dir).unwrap();
        let md = dir.join("시험.md");
        let mut text = String::from("# 보험 안내\n\n| 항목 | 금액 |\n|---|---|\n| 보험료 | 12,000원 |\n\n```\ncode block\n```\n\n- [x] 끝\n");
        for i in 0..80 {
            text.push_str(&format!("\n{i}번째 문단입니다. 긴 문서가 여러 쪽으로 나뉘는지 봅니다.\n"));
        }
        std::fs::write(&md, text).unwrap();
        let doc = open_as_pdf(md.to_str().unwrap()).unwrap();
        assert!(is_markdown(md.to_str().unwrap()) && !is_markdown("a.pdf"));
        let pages = doc.page_count().unwrap();
        assert!(pages >= 2, "쪽 수 {pages}");
        if let Ok(o) = std::env::var("BOSSPDF_MD_DUMP") { doc.save(&o).unwrap(); }
        let page = doc.load_page(0).unwrap();
        let first = page.to_text_page(mupdf::TextPageFlags::empty()).unwrap().to_text().unwrap();
        assert!(first.contains("보험 안내") && first.contains("12,000원") && first.contains("■ 끝"), "1쪽 글: {first}");
    }
}

//! 개발용 자동 점검: `bosspdf.exe 문서.pdf --selftest <폴더> [--search 단어]`
//! 문서를 열고 → 가운데 페이지로 이동 → 검색 → 확대 → 편집(형광펜·가리기·텍스트·손글씨)
//! → 실행 취소 → 다른 이름으로 저장을 차례로 수행하면서 단계마다 창 화면을 PNG로 저장하고
//! 소요 시간을 report.txt에 남긴 뒤 종료한다.
//! 편집은 창에 마우스·키보드 이벤트를 직접 넣어서, 실제 입력과 같은 경로로 시험한다.
//! 원본 문서는 건드리지 않고 <폴더>/edited.pdf로만 저장한다.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mupdf::{Colorspace, ImageFormat, Pixmap};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model, SharedString, Timer, TimerMode};

use crate::App;

const RAIL_W: f32 = 46.0;
const SIDEBAR_W: f32 = 168.0;

struct Run {
    app: Rc<App>,
    dir: String,
    query: String,
    started: Instant,
    step: u32,
    step_started: Instant,
    settle_ticks: u32,
    report: Vec<String>,
    /// MD 시험: 원본 .md 내용 요약값(덮어쓰지 않았는지 보려고)
    md_hash: u64,
}

pub fn start(app: Rc<App>, dir: String, query: String) -> Timer {
    let _ = std::fs::create_dir_all(&dir);
    let run = RefCell::new(Run {
        app,
        dir,
        query,
        started: Instant::now(),
        step: 0,
        step_started: Instant::now(),
        settle_ticks: 0,
        report: Vec::new(),
        md_hash: 0,
    });
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(50), move || tick(&mut run.borrow_mut()));
    timer
}

/// 화면이 안정됐는지: 문서가 열려 있고, 요청한 페이지가 모두 그려졌고, 검색·편집·저장이 끝났는지
fn settled(run: &Run) -> bool {
    let st = run.app.st.borrow();
    !st.sizes.is_empty()
        && st.pending_renders == 0
        && !st.search_running
        && !st.rows.is_empty()
        && st.pending_edits == 0
        && !st.saving
        && run.app.pending_tasks.get() == 0
}

fn snapshot(run: &Run, name: &str) -> String {
    let Some(ui) = run.app.ui() else { return "창 없음".into() };
    let buf = match ui.window().take_snapshot() {
        Ok(b) => b,
        Err(e) => return format!("스냅샷 실패: {e}"),
    };
    let (w, h) = (buf.width() as i32, buf.height() as i32);
    let saved = (|| -> Result<(), mupdf::Error> {
        let mut pixmap = Pixmap::new_with_w_h(&Colorspace::device_rgb(), w, h, true)?;
        let stride = pixmap.stride() as usize;
        let src = buf.as_bytes();
        let dst = pixmap.samples_mut();
        for row in 0..h as usize {
            let line = &src[row * w as usize * 4..(row + 1) * w as usize * 4];
            dst[row * stride..row * stride + line.len()].copy_from_slice(line);
        }
        pixmap.save_as(&format!("{}/{}.png", run.dir, name), ImageFormat::PNG)
    })();
    match saved {
        Ok(()) => format!("{name}.png ({w}x{h})"),
        Err(e) => format!("저장 실패: {e}"),
    }
}

/// 페이지 안의 비율 위치(fx, fy)를 창 좌표로 바꾼다
fn page_point(app: &App, page: usize, fx: f32, fy: f32) -> Option<LogicalPosition> {
    let ui = app.ui()?;
    let row = (0..app.pages_model.row_count()).filter_map(|i| app.pages_model.row_data(i)).find(|r| r.index == page as i32)?;
    let left = RAIL_W + if ui.get_sidebar_visible() { SIDEBAR_W } else { 0.0 };
    Some(LogicalPosition::new(
        left + row.x + ui.get_scroll_x() + row.w * fx,
        row.y + ui.get_scroll_y() + row.h * fy,
    ))
}

fn mouse_drag(app: &App, points: &[LogicalPosition]) {
    let Some(ui) = app.ui() else { return };
    let (Some(&first), Some(&last)) = (points.first(), points.last()) else { return };
    let window = ui.window();
    window.dispatch_event(WindowEvent::PointerMoved { position: first });
    window.dispatch_event(WindowEvent::PointerPressed { position: first, button: PointerEventButton::Left });
    for &position in &points[1..] {
        window.dispatch_event(WindowEvent::PointerMoved { position });
    }
    window.dispatch_event(WindowEvent::PointerReleased { position: last, button: PointerEventButton::Left });
}

fn type_text(app: &App, text: &str) {
    let Some(ui) = app.ui() else { return };
    let window = ui.window();
    for ch in text.chars() {
        let text: SharedString = ch.to_string().into();
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
    }
    let enter: SharedString = Key::Return.into();
    window.dispatch_event(WindowEvent::KeyPressed { text: enter.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text: enter });
}

fn tick(run: &mut Run) {
    if run.step == 0 && run.app.ui().map(|ui| ui.get_ask_password()).unwrap_or(false) {
        run.settle_ticks += 1;
        if run.settle_ticks >= 6 {
            let shot = snapshot(run, "0_password");
            run.report.push(format!("비밀번호 입력 창 표시됨 (화면: {shot})"));
            finish(run);
        }
        return;
    }
    // 안정 상태가 몇 틱 이어져야 다음 단계로 (화면에 실제로 그려질 시간을 준다)
    if settled(run) {
        run.settle_ticks += 1;
    } else {
        run.settle_ticks = 0;
        if run.step_started.elapsed() > Duration::from_secs(60) {
            run.report.push(format!("단계 {} 시간 초과", run.step));
            finish(run);
        }
        return;
    }
    if run.settle_ticks < 4 {
        return;
    }
    let step_ms = run.step_started.elapsed().as_millis().saturating_sub(200);
    let app = run.app.clone();
    let Some(ui) = app.ui() else {
        finish(run);
        return;
    };
    match run.step {
        0 => {
            let (pages, zoom) = {
                let st = app.st.borrow();
                (st.sizes.len(), st.zoom)
            };
            run.report.push(format!("열기: {pages}쪽 (자동 점검 시작 후 {}ms)", run.started.elapsed().as_millis().saturating_sub(200)));
            run.report.push(format!("시작 과정: {}", crate::trace::dump()));
            run.report.push(format!("배율: {:.0}%", zoom / crate::PX_PER_PT * 100.0));
            let shot = snapshot(run, "1_open");
            run.report.push(format!("화면: {shot}"));

            // 환경 변수로 고르는 짧은 시험들
            if std::env::var_os("BOSSPDF_UPDATE_CHECK").is_some() {
                let sample = r#"{"tag_name":"v9.9.9","body":"시험용","assets":[{"name":"notes.txt","size":1,"browser_download_url":"x"},{"name":"BossPDF_Setup_v9.9.9.exe","size":123,"browser_download_url":"https://github.com/cirross2/Bosspdf/releases/download/v9.9.9/BossPDF_Setup_v9.9.9.exe"}]}"#;
                run.report.push(format!("업데이트 해석(가짜 v9.9.9): {:?}", crate::updater::parse_release(sample, crate::updater::VERSION).map(|i| i.map(|i| (i.version, i.file_name, i.size)))));
                run.report.push(format!("업데이트 해석(같은 버전): {:?}", crate::updater::parse_release(&sample.replace("9.9.9", crate::updater::VERSION), crate::updater::VERSION).map(|i| i.is_some())));
                run.report.push(format!("버전 비교: 2.0.0>1.0.6 {}, 1.0.6>2.0.0 {}, 2.0.10>2.0.9 {}", crate::updater::is_newer("v2.0.0", "1.0.6"), crate::updater::is_newer("1.0.6", "2.0.0"), crate::updater::is_newer("2.0.10", "2.0.9")));
                run.report.push(format!("실제 서버 확인(현재 v{}): {:?}", crate::updater::VERSION, crate::updater::check().map(|i| i.map(|i| (i.version, i.file_name)))));
                // 내려받기 시험: 아주 낮은 버전인 척하고 지금 올라와 있는 설치 파일을 받아 본다 (실행은 하지 않음)
                if std::env::var_os("BOSSPDF_UPDATE_DOWNLOAD").is_some() {
                    let downloaded = crate::updater::check_against("0.0.1").and_then(|info| match info {
                        Some(info) => crate::updater::download(&info).map(|path| (info.version, info.size, path)),
                        None => Err("받을 릴리스가 없습니다".to_string()),
                    });
                    run.report.push(format!("내려받기: {downloaded:?}"));
                }
                ui.set_info_open(true);
                run.step = 90;
                run.step_started = Instant::now();
                run.settle_ticks = 0;
                return;
            }
            if let Some(out) = std::env::var_os("BOSSPDF_UNLOCK_TO") {
                run.report.push(format!("암호 문서 여부: {}", ui.get_doc_encrypted()));
                app.save_unlocked_to(out.to_string_lossy().into_owned());
                run.step = 91;
                run.step_started = Instant::now();
                run.settle_ticks = 0;
                return;
            }
            if std::env::var_os("BOSSPDF_MD_TEST").is_some() {
                app.set_zoom(None);
                app.goto_page(0);
                run.step = 150;
                run.step_started = Instant::now();
                run.settle_ticks = 0;
                return;
            }
            if std::env::var_os("BOSSPDF_CHECK_TEST").is_some() {
                app.set_zoom(None);
                app.goto_page(0);
                run.step = 140;
                run.step_started = Instant::now();
                run.settle_ticks = 0;
                return;
            }
            if std::env::var_os("BOSSPDF_SHAPE_TEST").is_some() {
                app.set_zoom(None);
                app.goto_page(0);
                run.step = 70;
                run.step_started = Instant::now();
                run.settle_ticks = 0;
                return;
            }
            if let Some(out) = std::env::var_os("BOSSPDF_BAKE_TO") {
                run.report.push(format!("마크업 있음 {}, 저장 단추 켜짐(그려 넣기 끔) {}", ui.get_has_markup(), ui.get_dirty()));
                ui.set_bake_markup(true);
                app.save(Some(out.to_string_lossy().into_owned()));
                run.step = 120;
                run.step_started = Instant::now();
                run.settle_ticks = 0;
                return;
            }
            if std::env::var_os("BOSSPDF_MAKE_TEST").is_some() {
                app.set_zoom(None);
                app.goto_page(0);
                run.step = 130;
                run.step_started = Instant::now();
                run.settle_ticks = 0;
                return;
            }
            if std::env::var_os("BOSSPDF_SIGN_TEST").is_some() {
                app.set_zoom(None);
                app.goto_page(0);
                run.step = 100;
                run.step_started = Instant::now();
                run.settle_ticks = 0;
                return;
            }
            if std::env::var_os("BOSSPDF_TEXTBOX_TEST").is_some() {
                app.set_zoom(None);
                app.goto_page(0);
                run.step = 60;
                run.step_started = Instant::now();
                run.settle_ticks = 0;
                return;
            }
            app.goto_page(pages / 2);
        }
        // ---- 글 상자 시험(BOSSPDF_TEXTBOX_TEST): 넣기 → 크기 바꾸기 → 다시 눌러 옮기고 고치기 → 저장 → Esc로 취소
        60 => {
            ui.set_tool(1);
            if let Some(p) = page_point(&app, 0, 0.15, 0.55) {
                mouse_drag(&app, &[p, p]);
            }
            run.report.push(format!("글 상자: 누르면 상자가 뜸 {} (글 상자 {})", ui.get_text_page() == 0, ui.get_text_boxed()));
        }
        61 => {
            // 크기 손잡이(오른쪽 아래 모서리)를 끌어 폭을 줄인다
            let (x, y, w, h) = (ui.get_text_x(), ui.get_text_y(), ui.get_text_w(), ui.get_text_h());
            let line = ui.get_text_pt() * app.st.borrow().zoom * 1.2;
            let (hx, hy) = (x - 8.0 + w + 16.0 - 4.0, y - 8.0 + h.max(line) + 16.0 - 4.0);
            if let Some(origin) = page_point(&app, 0, 0.0, 0.0) {
                let a = LogicalPosition::new(origin.x + hx, origin.y + hy);
                let b = LogicalPosition::new(a.x - 90.0, a.y + 30.0);
                mouse_drag(&app, &[a, LogicalPosition::new(a.x - 45.0, a.y + 15.0), b]);
            }
            run.report.push(format!("크기 바꾸기: 폭 {w:.0}→{:.0}, 최소 높이 {h:.0}→{:.0}", ui.get_text_w(), ui.get_text_h()));
            let shot = snapshot(run, "tb1_box");
            run.report.push(format!("화면: {shot}"));
            type_text(&app, "글 상자 시험 한글과 English 섞인 긴 문장이 상자 폭에서 줄이 바뀝니다");
        }
        62 => {
            let shot = snapshot(run, "tb2_added");
            run.report.push(format!("넣은 뒤 화면: {shot}, 입력창 닫힘 {}", ui.get_text_page() == -1));
            // 넣은 글 위를 다시 누른다 → 그 글 상자를 고치는 입력창
            if let Some(p) = page_point(&app, 0, 0.16, 0.56) {
                mouse_drag(&app, &[p, p]);
            }
        }
        63 => {
            run.report.push(format!(
                "다시 누름: 내용 \"{}\", 위치 ({:.0}, {:.0}) 폭 {:.0}, 고치는 중 {:?}",
                ui.get_text_initial(),
                ui.get_text_x(),
                ui.get_text_y(),
                ui.get_text_w(),
                app.st.borrow().text_object
            ));
            let shot = snapshot(run, "tb3_reopened");
            run.report.push(format!("화면(원래 글은 빠지고 상자만): {shot}"));
            run.report.push(format!("잰 글 높이 {:.0}px, 최소 높이 {:.0}px, 글자 {:.0}px", ui.get_text_measured(), ui.get_text_h(), ui.get_text_pt() * app.st.borrow().zoom));
            // 옮기기 손잡이를 끌어 오른쪽 아래로 옮긴다
            let (x, y) = (ui.get_text_x(), ui.get_text_y());
            if let Some(origin) = page_point(&app, 0, 0.0, 0.0) {
                let a = LogicalPosition::new(origin.x + x + 20.0, origin.y + y - 8.0 - 7.0);
                mouse_drag(&app, &[a, LogicalPosition::new(a.x + 30.0, a.y + 40.0), LogicalPosition::new(a.x + 60.0, a.y + 80.0)]);
            }
            run.report.push(format!("옮기기: ({x:.0}, {y:.0}) → ({:.0}, {:.0})", ui.get_text_x(), ui.get_text_y()));
            // 내용 끝에 덧붙여 넣는다
            let window = ui.window();
            let end: SharedString = Key::End.into();
            let ctrl: SharedString = Key::Control.into();
            window.dispatch_event(WindowEvent::KeyPressed { text: ctrl.clone() });
            window.dispatch_event(WindowEvent::KeyPressed { text: end.clone() });
            window.dispatch_event(WindowEvent::KeyReleased { text: end });
            window.dispatch_event(WindowEvent::KeyReleased { text: ctrl });
            type_text(&app, " (고침)");
        }
        64 => {
            ui.set_tool(0);
            let shot = snapshot(run, "tb4_edited");
            run.report.push(format!("고친 뒤 화면: {shot}"));
            app.save(Some(format!("{}/textbox.pdf", run.dir)));
        }
        65 => {
            run.report.push(text_objects_in(&format!("{}/textbox.pdf", run.dir)));
            // Esc 시험: 다시 눌러 고치는 입력창을 띄웠다가 Esc로 버리면 원래대로 남아야 한다
            ui.set_tool(1);
            let objects = mupdf::pdf::PdfDocument::open(&format!("{}/textbox.pdf", run.dir)).map(|d| crate::engine::text_objects(&d, 0)).unwrap_or_default();
            let zoom = app.st.borrow().zoom;
            if let (Some(o), Some(origin)) = (objects.first(), page_point(&app, 0, 0.0, 0.0)) {
                let p = LogicalPosition::new(origin.x + (o.rect[0] + 6.0) * zoom, origin.y + (o.rect[1] + 6.0) * zoom);
                mouse_drag(&app, &[p, p]);
            }
        }
        66 => {
            run.report.push(format!("Esc 시험: 다시 연 내용 \"{}\"", ui.get_text_initial()));
            let window = ui.window();
            let esc: SharedString = Key::Escape.into();
            window.dispatch_event(WindowEvent::KeyPressed { text: esc.clone() });
            window.dispatch_event(WindowEvent::KeyReleased { text: esc });
        }
        67 => {
            ui.set_tool(0);
            app.save(Some(format!("{}/textbox_esc.pdf", run.dir)));
        }
        68 => {
            run.report.push(format!("Esc 뒤 저장본: {}", text_objects_in(&format!("{}/textbox_esc.pdf", run.dir))));
            let shot = snapshot(run, "tb5_after_esc");
            run.report.push(format!("화면: {shot}"));
            finish(run);
            return;
        }
        // ---- MD 문서(BOSSPDF_MD_TEST=1, .md 파일로 시작): 쪽 확인 → 체크 표시 → .md 위 저장 거절 → PDF로 저장 → 쪽 그림 내보내기
        150 => {
            let path = app.st.borrow().path.clone();
            run.report.push(format!("MD 열기: {} 쪽 {}개", path.rsplit(['/', '\\']).next().unwrap_or(""), app.st.borrow().sizes.len()));
            let md_before = std::fs::read(&path).unwrap_or_default();
            run.md_hash = md_before.len() as u64 + md_before.iter().map(|&b| b as u64).sum::<u64>();
            let shot = snapshot(run, "md1_open");
            run.report.push(format!("화면: {shot}"));
            ui.set_tool(6);
            ui.set_shape_kind(3);
            ui.set_line_on(true);
            ui.set_line_color(slint::Color::from_rgb_u8(255, 59, 48));
            if let Some(p) = page_point(&app, 0, 0.5, 0.2) {
                mouse_drag(&app, &[p, p]);
            }
        }
        151 => {
            ui.set_tool(0);
            let path = app.st.borrow().path.clone();
            app.save(Some(path)); // .md 위에 저장 → 엔진이 거절해야 한다
        }
        152 => {
            let path = app.st.borrow().path.clone();
            let now = std::fs::read(&path).unwrap_or_default();
            let hash = now.len() as u64 + now.iter().map(|&b| b as u64).sum::<u64>();
            run.report.push(format!(".md 위 저장 시도: 원본 그대로 {}, 저장됨 {:?}", hash == run.md_hash, app.st.borrow().last_saved));
            app.save(Some(format!("{}/from_md.pdf", run.dir)));
        }
        153 => {
            let out = format!("{}/from_md.pdf", run.dir);
            let saved = mupdf::pdf::PdfDocument::open(&out).ok();
            let pages = saved.as_ref().and_then(|d| d.page_count().ok()).unwrap_or(0);
            let checks = saved.as_ref().map(|d| crate::engine::text_objects(d, 0).iter().filter(|o| o.boxed.shape == 3).count()).unwrap_or(0);
            run.report.push(format!("PDF로 저장: 쪽 {pages}개, 1쪽 체크 {checks}개, 지금 경로 {}", app.st.borrow().path.rsplit(['/', '\\']).next().unwrap_or("")));
            app.export_with(vec![0], crate::output::ExportKind::Images { dir: format!("{}/md_images", run.dir), prefix: "쪽".into(), jpg: false, dpi: 80 });
        }
        154 => {
            let files: Vec<String> = std::fs::read_dir(format!("{}/md_images", run.dir)).map(|r| r.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
            run.report.push(format!("쪽 그림 내보내기: {files:?}"));
            let shot = snapshot(run, "md2_saved");
            run.report.push(format!("화면: {shot}"));
            finish(run);
            return;
        }
        // ---- 체크 표시(BOSSPDF_CHECK_TEST=1): 한 번 눌러 바로 넣기 ×2(검정·빨강) → 끌어서 크게 → 다시 눌러 고치기 → 저장
        140 => {
            ui.set_tool(6);
            ui.set_shape_kind(3);
            ui.set_line_on(true);
            ui.set_line_color(slint::Color::from_rgb_u8(0, 0, 0));
            ui.set_line_pt(1.5);
            ui.set_fill_on(false);
            if let Some(p) = page_point(&app, 0, 0.30, 0.30) {
                mouse_drag(&app, &[p, p]);
            }
        }
        141 => {
            run.report.push(format!("한 번 누름(검정): 바로 들어가 상자 닫힘 {}", ui.get_text_page() == -1));
            ui.set_line_color(slint::Color::from_rgb_u8(255, 59, 48));
            if let Some(p) = page_point(&app, 0, 0.45, 0.30) {
                mouse_drag(&app, &[p, p]);
            }
        }
        142 => {
            run.report.push(format!("한 번 누름(빨강): 상자 닫힘 {}", ui.get_text_page() == -1));
            ui.set_line_color(slint::Color::from_rgb_u8(0, 122, 255));
            if let (Some(a), Some(b)) = (page_point(&app, 0, 0.30, 0.45), page_point(&app, 0, 0.42, 0.53)) {
                mouse_drag(&app, &[a, LogicalPosition::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0), b]);
            }
            run.report.push(format!("끌어서 그리기(파랑): 상자 열림 {} 모양 {} 크기 {:.0}x{:.0}", ui.get_text_page() == 0, ui.get_obj_shape(), ui.get_text_w(), ui.get_text_h()));
        }
        143 => {
            let shot = snapshot(run, "ck1_drawing");
            run.report.push(format!("그리는 중 화면: {shot}"));
            press(&app, Key::Return);
        }
        144 => {
            // 처음 넣은 체크를 다시 누르면 새로 넣지 않고 고치기로 열린다
            if let Some(p) = page_point(&app, 0, 0.30, 0.30) {
                mouse_drag(&app, &[p, p]);
            }
        }
        145 => {
            run.report.push(format!("다시 누름: 모양 {} 고치는 중 {:?}, 선 굵기 {:.1}", ui.get_obj_shape(), app.st.borrow().text_object, ui.get_line_pt()));
            let shot = snapshot(run, "ck2_reopened");
            run.report.push(format!("화면: {shot}"));
            press(&app, Key::Return);
        }
        146 => {
            ui.set_tool(0);
            app.save(Some(format!("{}/checks.pdf", run.dir)));
        }
        147 => {
            let saved = mupdf::pdf::PdfDocument::open(&format!("{}/checks.pdf", run.dir)).map(|d| crate::engine::text_objects(&d, 0)).unwrap_or_default();
            let checks: Vec<String> = saved.iter().filter(|o| o.boxed.shape == 3).map(|o| format!("{:.0}x{:.0}pt 색 {:?}", o.rect[2] - o.rect[0], o.rect[3] - o.rect[1], o.boxed.line)).collect();
            run.report.push(format!("저장본 체크 {}개: {checks:?}", checks.len()));
            let shot = snapshot(run, "ck3_saved");
            run.report.push(format!("화면: {shot}"));
            finish(run);
            return;
        }
        // ---- 도형·테두리 시험(BOSSPDF_SHAPE_TEST): 끌어서 그리기 → 다시 눌러 옮기고 크기·모양 바꾸기 → 글 상자 테두리·채우기 → Delete
        70 => {
            ui.set_tool(6);
            ui.set_line_on(true);
            ui.set_line_color(slint::Color::from_rgb_u8(255, 59, 48));
            ui.set_line_pt(3.0);
            ui.set_fill_on(true);
            ui.set_fill_color(slint::Color::from_rgb_u8(0, 122, 255));
            ui.set_fill_alpha(0.4);
            if let (Some(a), Some(b)) = (page_point(&app, 0, 0.2, 0.2), page_point(&app, 0, 0.5, 0.35)) {
                mouse_drag(&app, &[a, LogicalPosition::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0), b]);
            }
            run.report.push(format!(
                "도형 그리기: 상자 {} 모양 {} 크기 {:.0}x{:.0}",
                ui.get_text_page() == 0,
                ui.get_obj_shape(),
                ui.get_text_w(),
                ui.get_text_h()
            ));
        }
        71 => {
            let shot = snapshot(run, "sh1_drawing");
            run.report.push(format!("화면: {shot}"));
            press(&app, Key::Return);
        }
        72 => {
            let shot = snapshot(run, "sh2_added");
            run.report.push(format!("넣은 뒤: 상자 닫힘 {}, 화면 {shot}", ui.get_text_page() == -1));
            if let Some(p) = page_point(&app, 0, 0.35, 0.27) {
                mouse_drag(&app, &[p, p]);
            }
        }
        73 => {
            run.report.push(format!(
                "다시 누름: 모양 {} 자리 ({:.0}, {:.0}) {:.0}x{:.0}, 선 {} {:.1}pt, 채우기 {} 진하기 {:.2}, 고치는 중 {:?}",
                ui.get_obj_shape(),
                ui.get_text_x(),
                ui.get_text_y(),
                ui.get_text_w(),
                ui.get_text_h(),
                ui.get_line_on(),
                ui.get_line_pt(),
                ui.get_fill_on(),
                ui.get_fill_alpha(),
                app.st.borrow().text_object
            ));
            let shot = snapshot(run, "sh3_reopened");
            run.report.push(format!("화면: {shot}"));
            // 몸통을 끌어 옮기고, 모서리로 줄이고, 타원으로 바꾼다
            let (x, y, w, h) = (ui.get_text_x(), ui.get_text_y(), ui.get_text_w(), ui.get_text_h());
            if let Some(origin) = page_point(&app, 0, 0.0, 0.0) {
                let a = LogicalPosition::new(origin.x + x + w / 2.0, origin.y + y + h / 2.0);
                mouse_drag(&app, &[a, LogicalPosition::new(a.x + 30.0, a.y + 20.0), LogicalPosition::new(a.x + 60.0, a.y + 40.0)]);
                let (x, y) = (ui.get_text_x(), ui.get_text_y());
                let c = LogicalPosition::new(origin.x + x + w, origin.y + y + h);
                mouse_drag(&app, &[c, LogicalPosition::new(c.x - 20.0, c.y + 15.0), LogicalPosition::new(c.x - 40.0, c.y + 30.0)]);
            }
            ui.set_shape_kind(2);
            ui.set_obj_shape(2);
            run.report.push(format!("옮기고 크기: ({x:.0}, {y:.0}) {w:.0}x{h:.0} → ({:.0}, {:.0}) {:.0}x{:.0}", ui.get_text_x(), ui.get_text_y(), ui.get_text_w(), ui.get_text_h()));
            press(&app, Key::Return);
        }
        74 => {
            let shot = snapshot(run, "sh4_ellipse");
            run.report.push(format!("타원으로 고친 뒤: {shot}"));
            app.save(Some(format!("{}/shapes.pdf", run.dir)));
        }
        75 => {
            run.report.push(format!("저장본: {}", boxes_in(&format!("{}/shapes.pdf", run.dir))));
            // 글 상자에 파란 테두리, 노란 채우기(투명도 30%)
            ui.set_tool(1);
            ui.set_line_on(true);
            ui.set_line_color(slint::Color::from_rgb_u8(0, 122, 255));
            ui.set_line_pt(1.5);
            ui.set_fill_on(true);
            ui.set_fill_color(slint::Color::from_rgb_u8(255, 214, 10));
            ui.set_fill_alpha(0.7);
            if let Some(p) = page_point(&app, 0, 0.15, 0.62) {
                mouse_drag(&app, &[p, p]);
            }
        }
        76 => {
            let shot = snapshot(run, "sh5_textbox_editing");
            run.report.push(format!("테두리 글 상자 입력 중: {shot}"));
            type_text(&app, "테두리와 채우기가 있는 글 상자");
        }
        77 => {
            let shot = snapshot(run, "sh6_textbox_added");
            run.report.push(format!("넣은 뒤: {shot}"));
            // 다시 열어 값 확인 후 Esc
            ui.set_line_on(false);
            ui.set_fill_on(false);
            if let Some(p) = page_point(&app, 0, 0.16, 0.625) {
                mouse_drag(&app, &[p, p]);
            }
        }
        78 => {
            run.report.push(format!(
                "글 상자 다시 열기: 내용 \"{}\", 선 {} 채우기 {} 진하기 {:.2}",
                ui.get_text_initial(),
                ui.get_line_on(),
                ui.get_fill_on(),
                ui.get_fill_alpha()
            ));
            press(&app, Key::Escape);
        }
        79 => {
            // 타원을 다시 열어 Delete로 지운다
            ui.set_tool(6);
            let saved = mupdf::pdf::PdfDocument::open(&format!("{}/shapes.pdf", run.dir)).map(|d| crate::engine::text_objects(&d, 0)).unwrap_or_default();
            let zoom = app.st.borrow().zoom;
            if let (Some(o), Some(origin)) = (saved.iter().find(|o| o.boxed.shape == 2), page_point(&app, 0, 0.0, 0.0)) {
                let p = LogicalPosition::new(origin.x + (o.rect[0] + o.rect[2]) / 2.0 * zoom, origin.y + (o.rect[1] + o.rect[3]) / 2.0 * zoom);
                mouse_drag(&app, &[p, p]);
            }
        }
        80 => {
            run.report.push(format!("지우기 전: 모양 {} 고치는 중 {:?}", ui.get_obj_shape(), app.st.borrow().text_object));
            press(&app, Key::Delete);
        }
        81 => {
            ui.set_tool(0);
            app.save(Some(format!("{}/shapes_del.pdf", run.dir)));
        }
        82 => {
            run.report.push(format!("Delete 뒤 저장본: {}", boxes_in(&format!("{}/shapes_del.pdf", run.dir))));
            let shot = snapshot(run, "sh7_after_delete");
            run.report.push(format!("화면: {shot}"));
            finish(run);
            return;
        }
        90 => {
            let shot = snapshot(run, "info_sheet");
            run.report.push(format!("정보 창: {shot}"));
            finish(run);
            return;
        }
        91 => {
            let saved = app.st.borrow().last_saved.clone();
            run.report.push(format!("암호 없이 저장: {saved:?}, 저장 뒤 암호 문서 여부: {}", ui.get_doc_encrypted()));
            finish(run);
            return;
        }
        1 => {
            let page = app.st.borrow().current_page;
            run.report.push(format!("이동: 현재 {}쪽, {step_ms}ms", page + 1));
            let shot = snapshot(run, "2_middle");
            run.report.push(format!("화면: {shot}"));
            if !run.query.is_empty() {
                ui.set_search_text(run.query.clone().into());
                ui.invoke_open_search();
                app.start_search(&run.query);
            }
        }
        2 => {
            let (total, pages_with_hits, current) = {
                let st = app.st.borrow();
                (st.hit_order.len(), st.hits.len(), st.current_hit.and_then(|c| st.hit_order.get(c).copied()))
            };
            run.report.push(format!(
                "검색 \"{}\": {total}건 ({pages_with_hits}쪽), 현재 결과 {:?}, {step_ms}ms",
                run.query,
                current.map(|(p, n)| (p + 1, n + 1))
            ));
            let shot = snapshot(run, "3_search");
            run.report.push(format!("화면: {shot}"));
            for _ in 0..3 {
                app.zoom_by(crate::ZOOM_STEP);
            }
        }
        3 => {
            let (zoom, page) = {
                let st = app.st.borrow();
                (st.zoom, st.current_page)
            };
            run.report.push(format!("확대: {:.0}%, 현재 {}쪽, {step_ms}ms", zoom / crate::PX_PER_PT * 100.0, page + 1));
            let shot = snapshot(run, "4_zoom");
            run.report.push(format!("화면: {shot}"));
            // 편집 시험 준비: 검색을 닫고 첫 페이지를 너비 맞춤으로
            app.start_search("");
            ui.set_search_visible(false);
            app.set_zoom(None);
            app.goto_page(0);
        }
        4 => {
            // 형광펜 → 가리기 → 텍스트 위치 클릭 (마우스 이벤트로)
            let drag = |a: (f32, f32), b: (f32, f32)| {
                if let (Some(p0), Some(p1)) = (page_point(&app, 0, a.0, a.1), page_point(&app, 0, b.0, b.1)) {
                    let mid = LogicalPosition::new((p0.x + p1.x) / 2.0, (p0.y + p1.y) / 2.0);
                    mouse_drag(&app, &[p0, mid, p1]);
                }
            };
            // 도구 한 글자 단축키 (영문·한글 자판)
            let mut keys_seen = Vec::new();
            for key in ["h", "p", "s", "c", "e", "t", "m", "ㅗ", "ㄴ", "ㅡ"] {
                let text: SharedString = key.into();
                ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
                ui.window().dispatch_event(WindowEvent::KeyReleased { text });
                keys_seen.push(format!("{key}→{}", ui.get_tool()));
            }
            run.report.push(format!("도구 단축키: {} (기대 h→3 p→4 s→6 c→2 e→5 t→1 m→0 ㅗ→3 ㄴ→6 ㅡ→0)", keys_seen.join(" ")));
            // 형광펜은 초록 16pt로 바꿔서 긋는다 (색·굵기 막대 값이 저장까지 가는지)
            ui.set_hl_color(slint::Color::from_rgb_u8(0x7C, 0xF0, 0x6A));
            ui.set_hl_pt(16.0);
            ui.set_tool(3);
            drag((0.10, 0.22), (0.62, 0.22));
            ui.set_hl_color(slint::Color::from_rgb_u8(0xFF, 0xE6, 0x33));
            ui.set_hl_pt(12.0);
            ui.set_tool(2);
            drag((0.10, 0.345), (0.45, 0.375));
            ui.set_tool(1);
            if let Some(p) = page_point(&app, 0, 0.12, 0.70) {
                mouse_drag(&app, &[p, p]);
            }
            run.report.push(format!("편집 입력 1: 형광펜·가리기 드래그, 텍스트 위치 클릭 (입력창 표시: {})", ui.get_text_page() == 0));
        }
        5 => {
            type_text(&app, "러스트 편집 OK 123");
            run.report.push("편집 입력 2: 텍스트 입력 후 Enter".to_string());
        }
        6 => {
            // 서식 바꿔 추가: 돋움(글꼴 모음의 3번째 글꼴) 20pt 굵게 파랑
            ui.set_text_font("돋움".into());
            ui.set_text_pt(20.0);
            ui.set_text_color(slint::Color::from_rgb_u8(0, 122, 255));
            if let Some(p) = page_point(&app, 0, 0.12, 0.78) {
                mouse_drag(&app, &[p, p]);
            }
            run.report.push(format!("편집 입력 3: 서식 변경(돋움 20pt 파랑) 후 위치 클릭 (글꼴 {}개 읽음)", ui.get_fonts().row_count()));
        }
        7 => {
            type_text(&app, "돋움 20pt 파랑 BLUE");
        }
        8 => {
            // 기존 텍스트 수정: 다섯째 줄을 드래그해서 읽어 온다
            ui.set_tool(5);
            if let (Some(p0), Some(p1)) = (page_point(&app, 0, 0.09, 0.300), page_point(&app, 0, 0.64, 0.333)) {
                let mid = LogicalPosition::new((p0.x + p1.x) / 2.0, (p0.y + p1.y) / 2.0);
                mouse_drag(&app, &[p0, mid, p1]);
            }
        }
        9 => {
            let st_replace = app.st.borrow().replace.as_ref().map(|r| (r.baseline, r.lineheight));
            run.report.push(format!(
                "텍스트 수정 준비: 읽은 내용 \"{}\", 서식 {} {}pt 굵게 {} 색 {:?}, 밑선 {:?}",
                ui.get_text_initial(),
                ui.get_text_font(),
                ui.get_text_pt(),
                ui.get_text_bold(),
                ui.get_text_color(),
                st_replace
            ));
            let shot = snapshot(run, "5a_editing");
            run.report.push(format!("화면: {shot}"));
            // 색만 빨강으로 바꾸고 내용을 새로 쓴다 (입력창은 전체 선택 상태라 그대로 덮어써진다)
            ui.set_text_color(slint::Color::from_rgb_u8(255, 59, 48));
            type_text(&app, "수정된 줄입니다 REPLACED");
        }
        10 => {
            // 손글씨: 물결 모양으로 그린다
            app.goto_page(0);
            ui.set_pen_color(slint::Color::from_rgb_u8(255, 59, 48));
            ui.set_pen_pt(4.0);
            ui.set_tool(4);
            let points: Vec<LogicalPosition> = (0..=40)
                .filter_map(|i| {
                    let t = i as f32 / 40.0;
                    page_point(&app, 0, 0.15 + 0.5 * t, 0.45 + 0.025 * (t * 18.0).sin())
                })
                .collect();
            mouse_drag(&app, &points);
            run.report.push(format!("편집 입력 4: 손글씨 {}점", points.len()));
        }
        11 => {
            let shot = snapshot(run, "5b_pen_bar");
            run.report.push(format!("손글씨 색·굵기 막대: {shot}"));
            ui.set_tool(3);
            let shot = snapshot(run, "5c_highlight_bar");
            run.report.push(format!("형광펜 색·굵기 막대: {shot}"));
            ui.set_tool(0);
            let (can_undo, dirty) = {
                let st = app.st.borrow();
                (st.can_undo, st.dirty)
            };
            run.report.push(format!("편집 적용됨: 실행 취소 가능 {can_undo}, 저장 필요 {dirty}, {step_ms}ms"));
            let shot = snapshot(run, "5_edit");
            run.report.push(format!("화면: {shot}"));
            app.undo(); // 마지막 편집(손글씨)을 되돌린다
        }
        12 => {
            run.report.push(format!("실행 취소(손글씨): {step_ms}ms"));
            let shot = snapshot(run, "6_undo");
            run.report.push(format!("화면: {shot}"));
            // BOSSPDF_SAVE_INPLACE가 있으면 연 파일에 덮어쓰기 저장을 시험한다 (반드시 사본으로 실행할 것)
            if std::env::var_os("BOSSPDF_SAVE_INPLACE").is_some() {
                app.save(None);
            } else {
                app.save(Some(format!("{}/edited.pdf", run.dir)));
            }
        }
        13 => {
            let (saved, dirty) = {
                let st = app.st.borrow();
                (st.last_saved.clone(), st.dirty)
            };
            run.report.push(match saved {
                Some(Ok(path)) => format!("저장: {path}, {step_ms}ms, 저장 필요 표시 {dirty}"),
                Some(Err(e)) => format!("저장 실패: {e}"),
                None => "저장 결과 없음".to_string(),
            });
            // 저장 뒤에 같은 글꼴로 처음 쓰는 글자를 더 넣는다 (저장 때 줄인 글꼴을 다시 쓰면 글자가 빠진다)
            ui.set_tool(1);
            ui.set_text_font("맑은 고딕".into());
            ui.set_text_pt(16.0);
            ui.set_text_color(slint::Color::from_rgb_u8(52, 199, 89));
            if let Some(p) = page_point(&app, 0, 0.12, 0.86) {
                mouse_drag(&app, &[p, p]);
            }
        }
        14 => {
            type_text(&app, "저장 뒤 추가: 꽃밭 햇볕 QWZ 789");
        }
        15 => {
            ui.set_tool(0);
            let shot = snapshot(run, "7_after_save_edit");
            run.report.push(format!("저장 뒤 추가 편집 화면: {shot}"));
            if std::env::var_os("BOSSPDF_SAVE_INPLACE").is_some() {
                app.save(None);
            } else {
                app.save(Some(format!("{}/edited2.pdf", run.dir)));
            }
        }
        16 => {
            let saved = app.st.borrow().last_saved.clone();
            run.report.push(match saved {
                Some(Ok(path)) => format!("두 번째 저장: {path}, {step_ms}ms"),
                Some(Err(e)) => format!("두 번째 저장 실패: {e}"),
                None => "두 번째 저장 결과 없음".to_string(),
            });
            // ---- 페이지 조작 시험: 2쪽을 시계 방향으로 돌린다
            app.rotate_page(1, 90);
        }
        17 => {
            let size = app.st.borrow().sizes.get(1).copied();
            run.report.push(format!("회전: 2쪽 크기 {size:?} (가로로 바뀌어야 함), {step_ms}ms"));
            // 돌린 쪽에 형광펜을 그어 좌표가 맞는지 본다 (왼쪽 위 1/4 영역)
            app.goto_page(1);
        }
        18 => {
            ui.set_tool(3);
            if let (Some(p0), Some(p1)) = (page_point(&app, 1, 0.10, 0.10), page_point(&app, 1, 0.40, 0.25)) {
                let mid = LogicalPosition::new((p0.x + p1.x) / 2.0, (p0.y + p1.y) / 2.0);
                mouse_drag(&app, &[p0, mid, p1]);
            }
            ui.set_tool(0);
        }
        19 => {
            let shot = snapshot(run, "8_rotated");
            run.report.push(format!("돌린 쪽에 형광펜: {shot}"));
            app.goto_page(0);
        }
        20 => {
            // 썸네일을 끌어서 1쪽을 3번째 자리로 옮긴다 (마우스 이벤트로)
            let (y0, h0, y2, h2) = {
                let st = app.st.borrow();
                (st.thumb_ys[0], st.thumb_sizes[0].1, st.thumb_ys[2], st.thumb_sizes[2].1)
            };
            let x = RAIL_W + 77.0;
            let scroll = ui.get_thumbs_scroll_y();
            let from = LogicalPosition::new(x, y0 + scroll + h0 / 2.0);
            let to_y = y2 + scroll + h2 + 20.0; // 3번째 썸네일의 아래쪽
            let points: Vec<LogicalPosition> =
                (0..=10).map(|i| LogicalPosition::new(x, from.y + (to_y - from.y) * i as f32 / 10.0)).collect();
            mouse_drag(&app, &points);
        }
        21 => {
            run.report.push(format!("끌어서 이동: 현재 {}쪽, {step_ms}ms", app.st.borrow().current_page + 1));
            let shot = snapshot(run, "9_moved");
            run.report.push(format!("화면: {shot}"));
            app.delete_page(5);
        }
        22 => {
            let count = app.st.borrow().sizes.len();
            run.report.push(format!("삭제: {count}쪽 남음, {step_ms}ms"));
            app.undo();
        }
        23 => {
            let count = app.st.borrow().sizes.len();
            run.report.push(format!("삭제 실행 취소: {count}쪽, {step_ms}ms"));
            if std::env::var_os("BOSSPDF_SAVE_INPLACE").is_some() {
                app.save(None);
            } else {
                app.save(Some(format!("{}/edited3.pdf", run.dir)));
            }
        }
        24 => {
            let saved = app.st.borrow().last_saved.clone();
            run.report.push(match saved {
                Some(Ok(path)) => format!("세 번째 저장: {path}, {step_ms}ms"),
                Some(Err(e)) => format!("세 번째 저장 실패: {e}"),
                None => "세 번째 저장 결과 없음".to_string(),
            });
            // ---- 내보내기 시험: 창 모양을 한 번 찍고, 1-3쪽과 10쪽을 새 PDF로
            ui.set_export_range_mode(2);
            ui.set_export_range("1-3, 10".into());
            ui.set_export_kind(2);
            ui.set_export_open(true);
        }
        25 => {
            let shot = snapshot(run, "10_export_sheet");
            run.report.push(format!("내보내기 창: {shot}"));
            ui.set_export_open(false);
            let count = app.st.borrow().sizes.len();
            match crate::output::parse_page_ranges("1-3, 10", count) {
                Ok(pages) => app.export_with(pages, crate::output::ExportKind::Pdf { path: format!("{}/export.pdf", run.dir) }),
                Err(e) => run.report.push(format!("쪽 범위 오류: {e}")),
            }
        }
        26 => {
            run.report.push(format!("내보내기(PDF): \"{}\", {step_ms}ms", ui.get_toast()));
            app.export_with(
                vec![0, 1],
                crate::output::ExportKind::Images { dir: format!("{}/images", run.dir), prefix: "쪽".into(), jpg: true, dpi: 100 },
            );
        }
        27 => {
            run.report.push(format!("내보내기(JPG 이미지): \"{}\", {step_ms}ms", ui.get_toast()));
            app.export_with(
                vec![0, 1, 2],
                crate::output::ExportKind::Stitched { path: format!("{}/stitched.png", run.dir), dpi: 100, spacing: 10 },
            );
        }
        28 => {
            run.report.push(format!("내보내기(이어 붙임): \"{}\", {step_ms}ms", ui.get_toast()));
            // ---- 인쇄 시험: 실제 프린터 대신 "Microsoft Print to PDF"로 파일에 인쇄한다
            // (1쪽은 돌려 둔 가로 쪽, 2·3쪽은 세로 쪽)
            let out = format!("{}\\printed.pdf", run.dir.replace('/', "\\"));
            let _ = std::fs::remove_file(&out);
            let started = app.print_to_printer("Microsoft Print to PDF", vec![0, 1, 2], Some(out));
            run.report.push(format!("인쇄 시작(PDF 프린터): {started}"));
        }
        29 => {
            run.report.push(format!("인쇄: \"{}\", {step_ms}ms", ui.get_toast()));
            // ---- 합치기 시험: 방금 만든 PDF + 이미지들 (환경 변수로 파일을 더 줄 수 있다)
            let mut files = vec![
                format!("{}/export.pdf", run.dir),
                format!("{}/1_open.png", run.dir),
                format!("{}/images/쪽_1.jpg", run.dir),
            ];
            if let Some(extra) = std::env::var_os("BOSSPDF_MERGE_EXTRA") {
                files.extend(extra.to_string_lossy().split(';').filter(|f| !f.is_empty()).map(String::from));
            }
            app.merge_add(files);
            ui.set_merge_selected(1);
            ui.set_merge_open(true);
        }
        30 => {
            let shot = snapshot(run, "11_merge_sheet");
            run.report.push(format!("합치기 창 ({}개 파일): {shot}", ui.get_merge_files().row_count()));
            ui.set_merge_open(false);
            let files = app.merge_files.borrow().clone();
            app.merge_with(files, format!("{}/merged.pdf", run.dir), crate::output::MergeOptions { fit_a4: true, margin: 20.0 });
        }
        31 => {
            let (pages, title) = (app.st.borrow().sizes.len(), ui.get_doc_title());
            run.report.push(format!("합치기: \"{}\", 합친 문서가 열림: {title} ({pages}쪽), {step_ms}ms", ui.get_toast()));
            let shot = snapshot(run, "12_merged");
            run.report.push(format!("화면: {shot}"));
            // ---- 테마: 창 크기를 바꾸고 다크 모드로 (설정 파일을 지정했으면 이 상태가 저장된다)
            ui.window().set_size(slint::LogicalSize::new(1000.0, 700.0));
        }
        32 => {
            ui.invoke_toggle_theme();
            ui.set_tool(1);
            ui.set_search_visible(true);
        }
        33 => {
            let shot = snapshot(run, "13_theme");
            let dark = ui.global::<crate::Theme>().get_dark();
            run.report.push(format!("테마 전환: 다크 {dark}, 화면 {shot}"));
            ui.set_tool(0);
            ui.set_export_open(true);
        }
        34 => {
            let shot = snapshot(run, "14_theme_sheet");
            run.report.push(format!("테마 전환 후 내보내기 창: {shot}"));
            ui.set_export_open(false);
            ui.invoke_toggle_theme();
            // ☰ 메뉴는 여기서 열지 않는다: 윈도우 기본 메뉴는 닫힐 때까지 프로그램을 붙잡아 두어 점검이 멈춘다.
            // (메뉴는 scripts\real-ui-test.ps1로 실제 화면에서 확인한다)
        }
        35 => {
            // ---- 툴팁: 레일 단추 위에 마우스를 올린다 (다음 단계까지의 0.2초 안에 떠야 한다)
            ui.window().dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(23.0, 207.0) });
        }
        36 => {
            let shot = snapshot(run, "16_tooltip");
            run.report.push(format!("툴팁({step_ms}ms 안에 표시): {shot}"));
            ui.window().dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(600.0, 400.0) });
            if std::env::var_os("BOSSPDF_BENCH").is_none() {
                finish(run);
                return;
            }
            // 큰 화면에서의 한 프레임 비용 측정 준비: 창을 3400x1380으로 키운다
            ui.window().set_size(slint::PhysicalSize::new(3400, 1380));
        }
        37 => {
            let size = ui.window().size();
            let mut times = Vec::new();
            for n in 0..24 {
                app.scroll_to(-ui.get_scroll_y() + 45.0 + n as f32);
                let t = Instant::now();
                if ui.window().take_snapshot().is_ok() {
                    times.push(t.elapsed().as_secs_f64() * 1000.0);
                }
            }
            times.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let avg = times.iter().sum::<f64>() / times.len().max(1) as f64;
            run.report.push(format!(
                "프레임 비용({}x{}, 스크롤하며 전체 다시 그리기 {}회): 평균 {avg:.1}ms, 중앙값 {:.1}ms, 최대 {:.1}ms",
                size.width,
                size.height,
                times.len(),
                times.get(times.len() / 2).copied().unwrap_or(0.0),
                times.last().copied().unwrap_or(0.0)
            ));
            finish(run);
            return;
        }
        // ---- 서명 시험(BOSSPDF_SIGN_TEST="png 경로;svg 경로"): 불러오기 → 끌어 옮기기·크기 → 회전 손잡이 → 회전·기울기 → 넣기·저장 → 다시 눌러 고치기 → SVG
        100 => {
            let paths = std::env::var("BOSSPDF_SIGN_TEST").unwrap_or_default();
            let png = paths.split(';').next().unwrap_or_default().to_string();
            app.sig_load(std::path::Path::new(&png));
            run.report.push(format!(
                "서명 불러오기: 놓는 중 {}, 쪽 {}, 크기 {:.0}x{:.0}pt, 도구 {}",
                app.st.borrow().sig.is_some(),
                ui.get_sig_page(),
                ui.get_sig_w(),
                ui.get_sig_h(),
                ui.get_tool()
            ));
        }
        101 => {
            let shot = snapshot(run, "sg1_loaded");
            run.report.push(format!("화면: {shot}"));
            let zoom = app.st.borrow().zoom;
            let (cx, cy, w0) = (ui.get_sig_cx(), ui.get_sig_cy(), ui.get_sig_w());
            if let Some(origin) = page_point(&app, 0, 0.0, 0.0) {
                // 몸통을 끌어 오른쪽 아래로 (화면 60, 40px)
                let a = LogicalPosition::new(origin.x + cx * zoom, origin.y + cy * zoom);
                mouse_drag(&app, &[a, LogicalPosition::new(a.x + 30.0, a.y + 20.0), LogicalPosition::new(a.x + 60.0, a.y + 40.0)]);
                // 크기 손잡이(감싸는 사각형 오른쪽 아래)를 바깥으로 끈다
                let (cx, cy) = (ui.get_sig_cx(), ui.get_sig_cy());
                let c = LogicalPosition::new(origin.x + (cx + ui.get_sig_bw() / 2.0) * zoom, origin.y + (cy + ui.get_sig_bh() / 2.0) * zoom);
                mouse_drag(&app, &[c, LogicalPosition::new(c.x + 20.0, c.y + 10.0), LogicalPosition::new(c.x + 40.0, c.y + 20.0)]);
                run.report.push(format!(
                    "옮기기: 가운데 ({cx:.0}, {cy:.0})pt, 크기 {w0:.0} → {:.0}pt (커짐 {})",
                    ui.get_sig_w(),
                    ui.get_sig_w() > w0
                ));
                // 회전 손잡이(위 동그라미)를 그림 오른쪽으로 끌면 90°
                let (bh, cx, cy) = (ui.get_sig_bh(), ui.get_sig_cx(), ui.get_sig_cy());
                let r = LogicalPosition::new(origin.x + cx * zoom, origin.y + (cy - bh / 2.0) * zoom - 23.0);
                let right = LogicalPosition::new(origin.x + cx * zoom + 120.0, origin.y + cy * zoom + 1.0);
                mouse_drag(&app, &[r, LogicalPosition::new(r.x + 60.0, r.y + 10.0), right]);
                run.report.push(format!("회전 손잡이: {}°", ui.get_sig_rot()));
            }
            // 막대로 회전 30°, 기울기 -15°
            ui.set_sig_rot(30.0);
            ui.set_sig_skew(-15.0);
            app.sig_changed();
            run.report.push(format!("회전·기울기 뒤 감싸는 크기 {:.0}x{:.0}pt", ui.get_sig_bw(), ui.get_sig_bh()));
        }
        102 => {
            let shot = snapshot(run, "sg2_rotated");
            run.report.push(format!("화면: {shot}"));
            press(&app, Key::Return);
        }
        103 => {
            let shot = snapshot(run, "sg3_added");
            run.report.push(format!("넣은 뒤: 놓기 끝 {}, 화면 {shot}", ui.get_sig_page() == -1));
            app.save(Some(format!("{}/sign1.pdf", run.dir)));
        }
        104 => {
            run.report.push(format!("저장본1: {}", signs_in(&format!("{}/sign1.pdf", run.dir))));
            // 넣은 서명 가운데를 서명 도구로 누르면 다시 열린다
            let zoom = app.st.borrow().zoom;
            let (cx, cy) = (ui.get_sig_cx(), ui.get_sig_cy());
            if let Some(origin) = page_point(&app, 0, 0.0, 0.0) {
                let p = LogicalPosition::new(origin.x + cx * zoom, origin.y + cy * zoom);
                mouse_drag(&app, &[p, p]);
            }
        }
        105 => {
            run.report.push(format!(
                "다시 누름: 고치는 중 {}, 회전 {}° 기울기 {}°, 크기 {:.0}x{:.0}pt",
                ui.get_sig_existing() && ui.get_sig_page() == 0,
                ui.get_sig_rot(),
                ui.get_sig_skew(),
                ui.get_sig_w(),
                ui.get_sig_h()
            ));
            let shot = snapshot(run, "sg4_reopened");
            run.report.push(format!("화면: {shot}"));
            ui.set_sig_rot(-20.0);
            ui.set_sig_skew(0.0);
            app.sig_changed();
            press(&app, Key::Return);
        }
        106 => {
            app.save(Some(format!("{}/sign2.pdf", run.dir)));
        }
        107 => {
            run.report.push(format!("저장본2(고친 뒤): {}", signs_in(&format!("{}/sign2.pdf", run.dir))));
            let paths = std::env::var("BOSSPDF_SIGN_TEST").unwrap_or_default();
            if let Some(svg) = paths.split(';').nth(1) {
                app.goto_page(1);
                app.sig_load(std::path::Path::new(svg));
                run.report.push(format!("SVG 불러오기: 놓는 중 {}, 쪽 {}, 크기 {:.0}x{:.0}pt", app.st.borrow().sig.is_some(), ui.get_sig_page(), ui.get_sig_w(), ui.get_sig_h()));
            }
        }
        108 => {
            let shot = snapshot(run, "sg5_svg");
            run.report.push(format!("화면: {shot}"));
            // Esc는 새 서명을 버린다 → 다시 불러와 넣는다
            press(&app, Key::Escape);
            run.report.push(format!("Esc 뒤 놓기 끝 {}", ui.get_sig_page() == -1 && app.st.borrow().sig.is_none()));
            let paths = std::env::var("BOSSPDF_SIGN_TEST").unwrap_or_default();
            if let Some(svg) = paths.split(';').nth(1) {
                app.sig_load(std::path::Path::new(svg));
            }
            press(&app, Key::Return);
        }
        109 => {
            app.save(Some(format!("{}/sign3.pdf", run.dir)));
        }
        110 => {
            run.report.push(format!("저장본3(SVG 더함): {}", signs_in(&format!("{}/sign3.pdf", run.dir))));
            finish(run);
            return;
        }
        // ---- 서명 창(BOSSPDF_MAKE_TEST=1): 안 되는 이름 알림 → 백도윤 미리보기 → 조절 → 넣기 → 저장
        130 => {
            ui.set_tool(7);
            ui.set_sign_open(true);
            ui.set_mk_name("홍".into());
            app.mk_changed();
            run.report.push(format!("한 글자: 알림 '{}'", ui.get_mk_msg()));
            ui.set_mk_name("뷁똠".into());
            app.mk_changed();
            run.report.push(format!("안 그린 음절: 알림 '{}'", ui.get_mk_msg()));
            app.mk_insert();
            run.report.push(format!("못 만들 때 넣기: 창 그대로 {}", ui.get_sign_open()));
            ui.set_mk_name("백도윤".into());
            app.mk_changed();
        }
        131 => {
            let shot = snapshot(run, "mk1_default");
            let pv = ui.get_mk_preview().size();
            run.report.push(format!("백도윤: 알림 '{}', 글자 줄 {}개, 미리보기 {}x{}, 화면 {shot}", ui.get_mk_msg(), ui.get_mk_letters().row_count(), pv.width, pv.height));
            app.mk_adjust(1, 0, 60.0);
            app.mk_adjust(2, 1, -40.0);
            app.mk_adjust(2, 2, 1.2);
            ui.set_mk_tilt(-10.0);
            ui.set_mk_ink(2);
            app.mk_adjust(-1, 0, 0.0);
            let pv2 = ui.get_mk_preview().size();
            run.report.push(format!("조절 뒤 미리보기 {}x{} (기본과 다르면 반영됨: {})", pv2.width, pv2.height, (pv2.width, pv2.height) != (pv.width, pv.height)));
            // 같은 이름을 다시 쓰면 조절이 유지된다
            app.mk_changed();
            run.report.push(format!("같은 이름 다시: 미리보기 그대로 {}", ui.get_mk_preview().size() == pv2));
        }
        132 => {
            let shot = snapshot(run, "mk2_adjusted");
            run.report.push(format!("조절 화면 {shot}"));
            app.mk_insert();
            run.report.push(format!("넣기: 창 닫힘 {}, 놓는 중 {}", !ui.get_sign_open(), ui.get_sig_page() == 0));
            press(&app, Key::Return);
        }
        133 => {
            app.save(Some(format!("{}/made.pdf", run.dir)));
        }
        134 => {
            run.report.push(format!("저장본: {}", signs_in(&format!("{}/made.pdf", run.dir))));
            finish(run);
            return;
        }
        // ---- 마크업 그려 넣기 저장(BOSSPDF_BAKE_TO=저장 경로)
        120 => {
            let out = std::env::var("BOSSPDF_BAKE_TO").unwrap_or_default();
            let left = mupdf::pdf::PdfDocument::open(&out).map(|d| crate::engine::has_markup(&d));
            run.report.push(format!("그려 넣고 저장: 남은 마크업 {left:?}, 화면 마크업 표시 {}", ui.get_has_markup()));
            let shot = snapshot(run, "bk1_saved");
            run.report.push(format!("화면: {shot}"));
            finish(run);
            return;
        }
        _ => {
            finish(run);
            return;
        }
    }
    run.step += 1;
    run.step_started = Instant::now();
    run.settle_ticks = 0;
}

/// 저장한 PDF 첫 쪽의 글 상자들과 쪽 글자(글 상자 글이 실제 글자로 들어갔는지)
fn text_objects_in(path: &str) -> String {
    let Ok(doc) = mupdf::pdf::PdfDocument::open(path) else { return format!("{path} 열기 실패") };
    let objects = crate::engine::text_objects(&doc, 0);
    let page_text = doc.load_page(0).and_then(|p| p.to_text_page(mupdf::text_page::TextPageFlags::empty())).and_then(|t| t.to_text()).unwrap_or_default();
    let list: Vec<String> = objects.iter().map(|o| format!("\"{}\" [{:.0}, {:.0}, {:.0}, {:.0}] {}pt {} 굵게 {}", o.text, o.rect[0], o.rect[1], o.rect[2], o.rect[3], o.style.size, o.family, o.bold)).collect();
    let found = objects.iter().all(|o| o.text.split_whitespace().all(|w| page_text.contains(w)));
    format!("글 상자 {}개 {:?}, 쪽 글자에 모두 있음 {found}", objects.len(), list)
}

/// 저장한 PDF의 서명 그림들(쪽마다 가운데에서 찾아 자리·픽셀 크기)
fn signs_in(path: &str) -> String {
    let Ok(doc) = mupdf::pdf::PdfDocument::open(path) else { return format!("{path} 열기 실패") };
    let count = doc.page_count().unwrap_or(0) as usize;
    let mut out = Vec::new();
    for page in 0..count {
        for o in crate::engine::image_objects(&doc, page) {
            out.push(format!("{}쪽 {} 가운데 ({:.0}, {:.0}) {:.0}x{:.0}pt 회전 {}° 기울기 {}° 그림 {}x{}", page + 1, o.name, o.place.cx, o.place.cy, o.place.w, o.place.h, o.place.rot, o.place.skew, o.image.w, o.image.h));
        }
    }
    format!("서명 {}개 {:?}", out.len(), out)
}

/// 저장한 PDF 첫 쪽의 글 상자·도형과 테두리·채우기
fn boxes_in(path: &str) -> String {
    let Ok(doc) = mupdf::pdf::PdfDocument::open(path) else { return format!("{path} 열기 실패") };
    let objects = crate::engine::text_objects(&doc, 0);
    let list: Vec<String> = objects
        .iter()
        .map(|o| {
            let b = &o.boxed;
            format!(
                "{} \"{}\" [{:.0}, {:.0}, {:.0}, {:.0}] 선 {:?} {:.1}pt 채우기 {:?} 진하기 {:.2}",
                ["글 상자", "사각형", "타원"][b.shape as usize % 3],
                o.text,
                o.rect[0],
                o.rect[1],
                o.rect[2],
                o.rect[3],
                b.line,
                b.line_width,
                b.fill,
                b.fill_opacity
            )
        })
        .collect();
    format!("{}개 {:?}", objects.len(), list)
}

fn press(app: &App, key: Key) {
    let Some(ui) = app.ui() else { return };
    let text: SharedString = key.into();
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text });
}

fn finish(run: &mut Run) {
    let _ = std::fs::write(format!("{}/report.txt", run.dir), run.report.join("\n"));
    run.step = 99;
    let _ = slint::quit_event_loop();
}

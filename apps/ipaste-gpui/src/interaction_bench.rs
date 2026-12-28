//! Offscreen GPUI probe, only used with the native-migration-bench synthetic fixture.
//! Each burst goes through the real input handler, subscription and SQLite worker.
use std::{cell::Cell, rc::Rc, time::Instant};

use gpui::{App, Entity, EntityInputHandler, Window, WindowHandle};
use ipaste_core::model::ClipPage;
use ipaste_gpui::{main_panel_state::PanelEvent, windows::main_panel::MainPanelWindow};
use serde_json::{json, Value};

const WARMUP: usize = 10;
const SAMPLES: usize = 100;
const TOTAL: usize = WARMUP + SAMPLES;

fn summary(mut values: Vec<f64>) -> Value {
    values.drain(..WARMUP);
    values.sort_by(f64::total_cmp);
    json!({"p50_ms": values[49], "p95_ms": values[94]})
}

fn scroll(panel: Entity<MainPanelWindow>, window: &mut Window, cx: &mut App) -> Option<Value> {
    // Keep large payloads out of SQLite to measure only the UI work, not indexing.
    let mut clip = panel.read(cx).state.page.clips.first()?.clone();
    clip.clip_type = "text".into();
    clip.display_name = None;
    let clips = (0..80)
        .map(|n| {
            clip.id = format!("row-{n}");
            clip.content_hash = format!("hash-{n}");
            clip.preview_text = format!("Synthetic document {n}");
            clip.text = format!("{n:04}\n{}", "one two three  \n".repeat(16_384));
            clip.clone()
        })
        .collect();
    panel.update(cx, |panel, cx| {
        panel
            .search_input
            .update(cx, |input, cx| input.set_text("", cx));
        panel.state.search_text.clear();
        panel.dispatch(
            PanelEvent::HistoryPageLoaded {
                request_id: panel.state.search_request_id,
                page: ClipPage {
                    clips,
                    total_count: 80,
                    all_count: 80,
                    text_count: 80,
                    image_count: 0,
                    has_more: false,
                },
                append: false,
            },
            cx,
        );
    });
    let mut samples = Vec::with_capacity(TOTAL);
    for i in 0..TOTAL {
        let delta = if i % 80 < 40 { 1 } else { -1 };
        let anchor = panel.read(cx).state.scroll_anchor;
        let start = Instant::now();
        panel.update(cx, |p, cx| {
            p.last_rendered_row_count = 0;
            p.scroll_list_by(delta, window, cx);
        });
        window.draw(cx).clear();
        samples.push(start.elapsed().as_secs_f64() * 1000.);
        if panel.read(cx).state.scroll_anchor != anchor.checked_add_signed(delta)?
            || panel.read(cx).last_rendered_row_count == 0
        {
            return None;
        }
    }
    Some(summary(samples))
}

fn burst(
    panel: &Entity<MainPanelWindow>,
    round: usize,
    window: &mut Window,
    cx: &mut App,
) -> Instant {
    let input = panel.read(cx).search_input.clone();
    let suffix = if round.is_multiple_of(2) { "17" } else { "23" };
    let start = Instant::now();
    input.update(cx, |input, cx| {
        input.replace_text_in_range(Some(0..input.utf16_len()), "t", window, cx);
        for next in ["o", "k", "e", "n", "_", suffix] {
            input.replace_text_in_range(None, next, window, cx);
        }
    });
    start
}

pub(super) fn attach(handle: WindowHandle<MainPanelWindow>, failed: Rc<Cell<bool>>, cx: &mut App) {
    let attach_failed = Rc::clone(&failed);
    let attached = handle.update(cx, |_, window, cx| {
        let panel = cx.entity();
        let mut started: Option<Instant> = None;
        let mut ready = Vec::with_capacity(TOTAL);
        let mut drawn = Vec::with_capacity(TOTAL);
        let mut finished = false;
        window
            .observe(&panel, cx, move |panel, window, cx| {
                let state = &panel.read(cx).state;
                if finished || state.loading || state.loading_more {
                    return;
                }
                let expected = if drawn.len().is_multiple_of(2) {
                    "token_17"
                } else {
                    "token_23"
                };
                let total = state.page.all_count;
                let valid = if started.is_none() {
                    total >= 5000
                        && state
                            .page
                            .clips
                            .first()
                            .is_some_and(|c| c.id.starts_with("syn-clip-"))
                } else {
                    state.search_text == expected
                        && !state.page.clips.is_empty()
                        && state
                            .page
                            .clips
                            .iter()
                            .all(|clip| clip.text.contains(expected))
                        && state.selected_index() == Some(0)
                };
                if state.error.is_some() || !valid {
                    eprintln!("交互测试数据不匹配，请使用 native-migration-bench 的合成库");
                    failed.set(true);
                    finished = true;
                    window.remove_window();
                    return;
                }
                if let Some(start) = started {
                    ready.push(start.elapsed().as_secs_f64() * 1000.);
                    panel.update(cx, |p, _| p.last_rendered_row_count = 0);
                    window.draw(cx).clear();
                    if panel.read(cx).last_rendered_row_count == 0 {
                        eprintln!("查询结果未绘制");
                        failed.set(true);
                        finished = true;
                        window.remove_window();
                        return;
                    }
                    drawn.push(start.elapsed().as_secs_f64() * 1000.);
                }
                if drawn.len() < TOTAL {
                    started = Some(burst(&panel, drawn.len(), window, cx));
                    return;
                }
                finished = true;
                let Some(scroll) = scroll(panel, window, cx) else {
                    failed.set(true);
                    eprintln!("滚动测试未绘制预期范围");
                    window.remove_window();
                    return;
                };
                println!(
                    "{}",
                    json!({
                        "event":"panel_interactions", "total_clips": total, "samples": SAMPLES,
                        "result":summary(std::mem::take(&mut ready)),
                        "result_drawn":summary(std::mem::take(&mut drawn)), "scroll":scroll,
                    })
                );
                window.remove_window();
            })
            .detach();
        // The opening snapshot may already have arrived before the observer was installed.
        window.defer(cx, move |_, cx| panel.update(cx, |_, cx| cx.notify()));
    });
    if attached.is_err() {
        attach_failed.set(true);
        eprintln!("无法接入交互测试窗口");
        cx.quit();
    }
}

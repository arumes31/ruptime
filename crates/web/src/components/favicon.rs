//! Favicon badge with the number of DOWN monitors (upstream socket.js uses favico.js; drawn here on a canvas).
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

use crate::pages::dashboard::stats;
use crate::state;

const SIZE: u32 = 32;

/// PNG data URL of the app icon with a red count badge in the lower right corner.
async fn draw(count: usize) -> Option<String> {
    let doc = web_sys::window()?.document()?;
    let img = web_sys::HtmlImageElement::new().ok()?;
    img.set_src("/icon.png");
    JsFuture::from(img.decode()).await.ok()?;
    let canvas: web_sys::HtmlCanvasElement = doc.create_element("canvas").ok()?.dyn_into().ok()?;
    canvas.set_width(SIZE);
    canvas.set_height(SIZE);
    let ctx: web_sys::CanvasRenderingContext2d = canvas.get_context("2d").ok()??.dyn_into().ok()?;
    let s = f64::from(SIZE);
    ctx.draw_image_with_html_image_element_and_dw_and_dh(&img, 0.0, 0.0, s, s)
        .ok()?;
    let (cx, r) = (s - 11.0, 11.0);
    ctx.set_fill_style_str("#dc3545");
    ctx.begin_path();
    ctx.arc(cx, cx, r, 0.0, std::f64::consts::TAU).ok()?;
    ctx.fill();
    let text = if count > 99 {
        "99+".to_string()
    } else {
        count.to_string()
    };
    ctx.set_fill_style_str("#fff");
    ctx.set_font(if text.len() > 2 {
        "bold 11px sans-serif"
    } else {
        "bold 15px sans-serif"
    });
    ctx.set_text_align("center");
    ctx.set_text_baseline("middle");
    ctx.fill_text(&text, cx, cx + 1.0).ok()?;
    canvas.to_data_url().ok()
}

/// Point every `<link rel="icon">` at `data_url`, or back at its original icon for `None`.
fn set_icons(data_url: Option<&str>) {
    let Some(links) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.query_selector_all("link[rel='icon']").ok())
    else {
        return;
    };
    for el in (0..links.length()).filter_map(|i| {
        links
            .item(i)
            .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
    }) {
        match data_url {
            Some(url) => {
                if !el.has_attribute("data-href") {
                    let _ = el
                        .set_attribute("data-href", &el.get_attribute("href").unwrap_or_default());
                    let _ = el
                        .set_attribute("data-type", &el.get_attribute("type").unwrap_or_default());
                }
                let _ = el.set_attribute("href", url);
                let _ = el.set_attribute("type", "image/png");
            }
            None => {
                let Some(href) = el.get_attribute("data-href") else {
                    continue;
                };
                let _ = el.set_attribute("href", &href);
                match el.get_attribute("data-type").filter(|t| !t.is_empty()) {
                    Some(ty) => {
                        let _ = el.set_attribute("type", &ty);
                    }
                    None => {
                        let _ = el.remove_attribute("type");
                    }
                }
                let _ = el.remove_attribute("data-href");
                let _ = el.remove_attribute("data-type");
            }
        }
    }
}

/// Keep the badge in step with the number of DOWN monitors. Call once from the root component.
pub fn watch() {
    let s = state::app();
    let down = Memo::new(move |_| {
        s.monitors
            .with(|m| stats(m, |id| s.last_beat(id).map(|b| b.status)).down)
    });
    let generation = StoredValue::new(0u32);
    Effect::new(move |_| {
        let n = down.get();
        generation.update_value(|g| *g = g.wrapping_add(1));
        let current = generation.get_value();
        leptos::task::spawn_local(async move {
            // Upstream debounces the badge by a second.
            TimeoutFuture::new(1000).await;
            if generation.try_get_value() != Some(current) {
                return;
            }
            if n == 0 {
                set_icons(None);
            } else if let Some(url) = draw(n).await {
                set_icons(Some(&url));
            }
        });
    });
}

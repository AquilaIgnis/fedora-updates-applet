use std::{sync::Arc, time::Duration};

use gpui::{
    DevicePixels, Styled, Svg, SvgRenderer, SvgSize, TimedTransformation, px, rgb, size, svg,
};

use crate::updates::{Phase, Updates};

pub const DOWNLOAD: &str = "M12 3v12m-5-5 5 5 5-5M4 15v4q0 2 2 2h12q2 0 2-2v-4";
pub const REFRESH: &str = "M20 5v6h-6m6 0a8 8 0 1 0-2 7";
pub const PIN: &str = "M8 3h8M9 3v7l-4 4v1h14v-1l-4-4V3M12 15v6";
pub const CLOSE: &str = "M5 5l14 14M5 19 19 5";
pub const CLOCK: &str = "M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M12 7v5l3 2";
pub const BOX: &str = "M12 2 3 7v10l9 5 9-5V7zM3 7l9 5 9-5M12 12v10M7.5 4.5l9 5";

pub fn status(updates: &Updates) -> (&'static str, u32) {
    match updates.phase {
        Phase::Checking => (REFRESH, 0x536882),
        Phase::Partial => (DOWNLOAD, 0xb6540b),
        Phase::Failed => ("M12 5v9M12 18v1", 0xc0482e),
        Phase::Ready if updates.packages.is_empty() => ("M4 12l5 5L20 6", 0x097857),
        Phase::Ready => (DOWNLOAD, 0x265ad7),
    }
}

fn artwork(path: &str, background: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">
        {background}
        <path d="{path}" stroke="white" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>
    </svg>"#
    )
}

pub fn glyph(path: &str, width: f32, color: u32) -> Svg {
    svg()
        .data(artwork(path, "").as_bytes())
        .size(px(width))
        .text_color(rgb(color))
}

pub fn spinner(width: f32, color: u32) -> Svg {
    glyph(REFRESH, width, color).with_timed_transformation(
        TimedTransformation::rotation(Duration::from_millis(1400), Default::default())
            .with_max_fps(30.),
    )
}

pub fn tray_icon(updates: &Updates) -> ksni::Icon {
    let (path, color) = status(updates);
    let background = format!(r##"<rect width="24" height="24" rx="6" fill="#{color:06x}"/>"##);
    let renderer = SvgRenderer::new(Arc::new(()));
    let svg = renderer
        .parse_svg(artwork(path, &background).as_bytes())
        .unwrap();
    let side = DevicePixels(48);
    let image = renderer
        .render_parsed(&svg, SvgSize::Size(size(side, side)))
        .unwrap();
    let mut data = image.as_bytes(0).unwrap().to_vec();
    // GPUI exposes BGRA. StatusNotifierItem uses network-order ARGB.
    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.reverse();
    }
    ksni::Icon {
        width: side.0,
        height: side.0,
        data,
    }
}

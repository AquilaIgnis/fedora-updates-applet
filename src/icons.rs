use std::{sync::Arc, time::Duration};

use gpui::{
    DevicePixels, Styled, Svg, SvgRenderer, SvgSize, TimedTransformation, px, rgb, size, svg,
};

use crate::updates::{Phase, Updates};

pub const DOWNLOAD: &str = "M12 3v12m-5-5 5 5 5-5M4 15v4q0 2 2 2h12q2 0 2-2v-4";
pub const REFRESH: &str = "M20 5v6h-6m6 0a8 8 0 1 0-2 7";
pub const GEAR: &str = "M18.9 9.9L21.8 10.3L21.8 13.7L18.9 14.1L18.4 15.4L20.2 17.7L17.7 20.2L15.4 18.4L14.1 18.9L13.7 21.8L10.3 21.8L9.9 18.9L8.6 18.4L6.3 20.2L3.8 17.7L5.6 15.4L5.1 14.1L2.2 13.7L2.2 10.3L5.1 9.9L5.6 8.6L3.8 6.3L6.3 3.8L8.6 5.6L9.9 5.1L10.3 2.2L13.7 2.2L14.1 5.1L15.4 5.6L17.7 3.8L20.2 6.3L18.4 8.6zM15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0";
pub const CHEVRON_DOWN: &str = "M6 9l6 6 6-6";
pub const CHEVRON_RIGHT: &str = "M9 6l6 6-6 6";
pub const TRASH: &str = "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v6M14 11v6";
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

/// The icon theme's name for each state. The tray host draws the themed icon when its theme
/// has one and otherwise uses the pixmap from `tray_icon`.
pub fn theme_name(updates: &Updates) -> &'static str {
    match updates.phase {
        Phase::Checking => "view-refresh",
        Phase::Partial => "dialog-warning",
        Phase::Failed => "dialog-error",
        Phase::Ready if updates.packages.is_empty() => "emblem-default",
        Phase::Ready => "software-update-available",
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

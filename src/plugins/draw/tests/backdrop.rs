//! The backdrop: drawn behind the panels, which show it through, and free of
//! repaints once the cover has faded in.

use egui::{Color32, Shape};
use sha1::{Digest, Sha1};

use super::{app_from, failure, frames, quiet, run_frame, until_quiet, write_plugin};

const STILL: &str = r##"
spotifast.backdrop(function(ui, painter, info)
  painter:rect(0, 0, info.width, info.height, "#010203")
end, { opacity = 0.5 })
"##;

const COVER: &str = r##"
spotifast.backdrop(function(ui, painter, info)
  painter:wash(0, 0, info.width, info.height, { time = 0, warp = 0, brightness = 0.5 })
end)
"##;

fn rect_fills(shapes: &[egui::epaint::ClippedShape]) -> Vec<Color32> {
    shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Rect(rect) => Some(rect.fill),
            _ => None,
        })
        .collect()
}

#[test]
fn a_backdrop_is_drawn_below_the_panels_which_turn_translucent() {
    let (mut bare, ctx) = app_from(|_| {});
    frames(&mut bare, &ctx, 2);
    assert_eq!(bare.palette.window.a(), 255);

    let (mut app, ctx) = app_from(|plugins| write_plugin(plugins, "still", STILL));
    frames(&mut app, &ctx, 3);
    assert_eq!(failure(&app, "still"), None);
    let palette = app.palette;
    assert_eq!(palette.window.a(), 128);
    assert_eq!(palette.panel.a(), 128);
    assert_eq!(palette.surface.a(), 128);
    for opaque in [palette.text, palette.outline, palette.overlay] {
        assert_eq!(opaque.a(), 255);
    }
    let shown = run_frame(&mut app, &ctx, Some(50.0), false);
    let fills = rect_fills(&shown.shapes);
    let backdrop = fills
        .iter()
        .position(|fill| *fill == Color32::from_rgb(1, 2, 3))
        .expect("the backdrop is painted");
    let content = fills
        .iter()
        .position(|fill| *fill == palette.window)
        .expect("the content is painted");
    assert!(backdrop < content, "{backdrop} below {content}");
}

#[test]
fn only_the_window_that_draws_the_backdrop_turns_translucent() {
    let (mut app, ctx) = app_from(|plugins| write_plugin(plugins, "still", STILL));
    frames(&mut app, &ctx, 3);
    assert_eq!(app.palette.window.a(), 128, "the main window");

    app.settings.winamp_window = true;
    frames(&mut app, &ctx, 3);
    assert_eq!(
        app.palette.window.a(),
        255,
        "the skinned window has no backdrop"
    );
    assert_eq!(app.palette.panel.a(), 255);
    app.settings.winamp_window = false;
    frames(&mut app, &ctx, 3);
    assert_eq!(app.palette.window.a(), 128);

    app.user = None;
    frames(&mut app, &ctx, 3);
    assert_eq!(
        app.palette.window.a(),
        255,
        "the sign-in screen has no backdrop"
    );
}

#[test]
fn a_backdrop_that_does_not_change_costs_no_repaints() {
    let (mut app, ctx) = app_from(|plugins| write_plugin(plugins, "still", STILL));
    let mut shown = run_frame(&mut app, &ctx, Some(1.0), false);
    for step in 2..9 {
        shown = run_frame(&mut app, &ctx, Some(f64::from(step)), false);
    }
    let repaint = until_quiet(&mut app, &ctx, shown.repaint, false);
    assert!(repaint > quiet(), "{repaint:?}");
}

fn wash_mesh(shown: &super::Shown) -> Option<&egui::epaint::Mesh> {
    shown
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            Shape::Mesh(mesh) if mesh.vertices.len() > 500 => Some(mesh.as_ref()),
            _ => None,
        })
}

#[test]
fn the_cover_fades_in_once_and_then_asks_for_no_more_frames() {
    let mut cache = None;
    let (mut app, ctx) = app_from(|plugins| {
        cache = plugins
            .parent()
            .and_then(|p| p.parent())
            .map(|root| root.join("cache/art"));
        write_plugin(plugins, "cover", COVER);
    });
    let url = app
        .now_playing()
        .and_then(|now| now.art_url.clone())
        .expect("the demo plays a song with a cover");
    let cache = cache.expect("cache folder");
    std::fs::create_dir_all(&cache).expect("cache folder");
    let image = image::RgbImage::from_pixel(64, 64, image::Rgb([200, 40, 40]));
    let mut png = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("encoded");
    let name: String = Sha1::digest(url.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    std::fs::write(cache.join(name), png.get_ref()).expect("cover in the cache");

    let mut arrived = None;
    for step in 0..60 {
        let at = 10.0 + f64::from(step) * 0.05;
        let shown = run_frame(&mut app, &ctx, Some(at), false);
        if wash_mesh(&shown).is_some() {
            arrived = Some(at);
            break;
        }
    }
    let arrived = arrived.expect("the wash of the cover is painted");
    assert_eq!(failure(&app, "cover"), None);

    let fading = run_frame(&mut app, &ctx, Some(arrived + 0.3), false);
    assert!(fading.repaint <= quiet(), "fading: {:?}", fading.repaint);

    let mut last = run_frame(&mut app, &ctx, Some(arrived + 1.0), false);
    let mesh = wash_mesh(&last).expect("still painted");
    assert_eq!(mesh.vertices[0].color.a(), 255, "fully faded in");
    for step in 2..9 {
        last = run_frame(&mut app, &ctx, Some(arrived + f64::from(step)), false);
    }
    let repaint = until_quiet(&mut app, &ctx, last.repaint, false);
    assert!(repaint > quiet(), "settled: {repaint:?}");
}

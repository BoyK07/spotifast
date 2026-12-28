//! How often the window is drawn while a lyrics plugin animates, with the
//! display played by the test: passes start when the display's frames do.

use std::path::Path;
use std::time::Duration;

use super::{app_from, run_frame_sized};
use crate::app::App;

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create dir");
    for entry in std::fs::read_dir(from).expect("read dir") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy file");
        }
    }
}

/// Full-screen Lumen Lyrics over a song whose lines keep coming.
fn full_screen_lyrics() -> (App, egui::Context) {
    let (mut app, ctx) = app_from(|plugins| {
        copy_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins/lumen-lyrics"),
            &plugins.join("lumen-lyrics"),
        );
    });
    app.lyrics_uri = app.now_playing().map(|now| now.uri);
    app.lyrics = crate::model::Loadable::Loaded(Some(crate::lyrics::Lyrics {
        lines: (0..400)
            .map(|index| crate::lyrics::Line {
                at_ms: Some(index * 1_500),
                text: format!("Line number {index} of the song goes here"),
                words: Vec::new(),
            })
            .collect(),
        synced: true,
        instrumental: false,
    }));
    app.lyrics_fullscreen = Some(false);
    for frame in 0..12 {
        run_frame_sized(
            &mut app,
            &ctx,
            Some(0.2 + f64::from(frame) * 0.05),
            false,
            1400.0,
        );
    }
    (app, ctx)
}

/// Runs passes for `seconds` on a display with frames `period` long and
/// returns how many ran. `aligned`: passes wait for the display's next frame
/// when woken (the app on Windows); otherwise they start when woken but no
/// sooner than the display's next frame after the last one (a vsync swap).
fn passes_over(
    app: &mut App,
    ctx: &egui::Context,
    period: f64,
    aligned: bool,
    seconds: f64,
) -> u32 {
    crate::frame_pacing::align_for_test(aligned);
    let start = 3.0;
    let mut time = start;
    let mut passes = 0;
    while time < start + seconds {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 800.0),
                )),
                time: Some(time),
                predicted_dt: period as f32,
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        );
        output.textures_delta.clear();
        crate::plugins::tick(app);
        passes += 1;
        let delay = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(Duration::MAX, |viewport| viewport.repaint_delay);
        let wake = time + delay.as_secs_f64().min(1.0);
        let next_frame = |at: f64| ((at / period).floor() + 1.0) * period;
        time = if aligned {
            next_frame(wake)
        } else {
            wake.max(next_frame(time))
        };
    }
    crate::frame_pacing::align_for_test(false);
    passes
}

/// At 60 frames a second on a 165 Hz display, every third display frame is
/// drawn and no pass runs in between: egui used to take each request for the
/// next 1/60 s as one for right now, so the window ran 165 passes a second to
/// draw 55 frames.
#[test]
fn full_screen_lyrics_run_one_pass_per_frame_they_draw_on_a_fast_display() {
    let (mut app, ctx) = full_screen_lyrics();
    let passes = passes_over(&mut app, &ctx, 1.0 / 165.0, true, 1.0);
    assert!((50..=60).contains(&passes), "{passes} passes in a second");
}

#[test]
fn full_screen_lyrics_run_one_pass_per_frame_on_a_sixty_hertz_vsync_swap() {
    let (mut app, ctx) = full_screen_lyrics();
    let passes = passes_over(&mut app, &ctx, 1.0 / 60.0, false, 1.0);
    assert!((50..=61).contains(&passes), "{passes} passes in a second");
}

#[test]
#[ignore = "benchmark"]
fn bench_frame_costs() {
    use std::time::Instant;
    for (name, fullscreen, plugin, width, height) in [
        ("full lumen", true, true, 2560.0, 1352.0),
        ("full app", true, false, 2560.0, 1352.0),
        ("panel lumen", false, true, 1920.0, 1040.0),
        ("panel app", false, false, 1920.0, 1040.0),
    ] {
        let (mut app, ctx) = app_from(|plugins| {
            if plugin {
                copy_dir(
                    &Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins/lumen-lyrics"),
                    &plugins.join("lumen-lyrics"),
                );
            }
        });
        app.lyrics_uri = app.now_playing().map(|now| now.uri);
        app.lyrics = crate::model::Loadable::Loaded(Some(crate::lyrics::Lyrics {
            lines: (0..400)
                .map(|index| crate::lyrics::Line {
                    at_ms: Some(index * 1_500),
                    text: format!("Line number {index} of the song goes here"),
                    words: Vec::new(),
                })
                .collect(),
            synced: true,
            instrumental: false,
        }));
        if fullscreen {
            app.lyrics_fullscreen = Some(false);
        } else {
            app.show_lyrics_panel = true;
        }
        for frame in 0..12 {
            run_frame_sized(
                &mut app,
                &ctx,
                Some(0.2 + f64::from(frame) * 0.05),
                false,
                width,
            );
        }
        let _ = crate::profile::take_drawn();
        let (mut ui_time, mut tess_time) = (Duration::ZERO, Duration::ZERO);
        let (mut shapes, mut vertices) = (0usize, 0usize);
        let passes = 300;
        for pass in 0..passes {
            let time = 3.0 + f64::from(pass) / 55.0;
            let started = Instant::now();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, height),
                    )),
                    time: Some(time),
                    ..Default::default()
                },
                |ui| app.frame_ui(ui),
            );
            ui_time += started.elapsed();
            output.textures_delta.clear();
            shapes += output.shapes.len();
            let started = Instant::now();
            let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
            tess_time += started.elapsed();
            vertices += primitives
                .iter()
                .map(|p| match &p.primitive {
                    egui::epaint::Primitive::Mesh(mesh) => mesh.vertices.len(),
                    egui::epaint::Primitive::Callback(_) | egui::epaint::Primitive::Clear(_) => 0,
                })
                .sum::<usize>();
            crate::plugins::tick(&mut app);
        }
        let per = |d: Duration| d.as_secs_f64() * 1000.0 / f64::from(passes);
        eprintln!(
            "BENCH {name}: ui {:.2} ms, tessellate {:.2} ms, {} shapes, {} vertices per pass",
            per(ui_time),
            per(tess_time),
            shapes / passes as usize,
            vertices / passes as usize
        );
        for (key, count, took) in crate::profile::take_drawn() {
            eprintln!(
                "BENCH {name}:   {key} {count} drawn {:.2} ms",
                took.as_secs_f64() * 1000.0 / f64::from(count.max(1))
            );
        }
    }
}

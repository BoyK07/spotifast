//! The lyric plugins shipped in `plugins/`, drawn in headless frames.

use std::path::Path;

use super::{app_from, failure, run_frame_rect, run_frame_sized, toasted, write_plugin};

fn shipped(plugin: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("plugins")
        .join(plugin)
}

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

fn sung_lines() -> crate::lyrics::Lyrics {
    let lines = [
        (0, "Headlights on the open road tonight"),
        (4_000, ""),
        (12_000, "We keep on driving through the dark"),
        (16_000, "Nowhere I would rather be"),
    ];
    crate::lyrics::Lyrics {
        lines: lines
            .iter()
            .map(|(at_ms, text)| crate::lyrics::Line {
                at_ms: Some(*at_ms),
                text: (*text).to_string(),
                words: Vec::new(),
            })
            .collect(),
        synced: true,
        instrumental: false,
    }
}

/// A plugin that replaces the lyrics backdrop covers MilkDrop, so the app
/// must not start it behind the lyrics.
#[cfg(feature = "milkdrop")]
#[test]
fn a_replaced_lyrics_backdrop_does_not_start_milkdrop() {
    for (with_plugin, asked) in [(true, false), (false, true)] {
        let (mut app, ctx) = app_from(|plugins| {
            if with_plugin {
                copy_dir(&shipped("lumen-lyrics"), &plugins.join("lumen-lyrics"));
            }
        });
        app.show_lyrics_panel = true;
        app.lyrics_uri = app.now_playing().map(|now| now.uri);
        app.lyrics = crate::model::Loadable::Loaded(Some(sung_lines()));
        app.lyrics_fullscreen = Some(false);
        // The plugin sees the song a frame or two after the window does.
        for frame in 0..8 {
            if frame == 4 {
                app.set_milkdrop_behind_lyrics(true);
            }
            let time = 1.0 + f64::from(frame) * 0.5;
            run_frame_sized(&mut app, &ctx, Some(time), false, 1400.0);
        }
        assert_eq!(app.milkdrop_picture_asked(), asked, "plugin: {with_plugin}");
    }
}

#[test]
fn shipped_lumen_lyrics_draws_the_panel_and_full_screen_without_failing() {
    for (width, fullscreen) in [(1000.0, false), (1400.0, true), (800.0, true)] {
        let (mut app, ctx) = app_from(|plugins| {
            copy_dir(&shipped("lumen-lyrics"), &plugins.join("lumen-lyrics"));
        });
        app.show_lyrics_panel = true;
        app.lyrics_uri = app.now_playing().map(|now| now.uri);
        app.lyrics = crate::model::Loadable::Loaded(Some(sung_lines()));
        if fullscreen {
            app.lyrics_fullscreen = Some(false);
        }
        for frame in 0..10 {
            let time = 1.0 + f64::from(frame) * 0.5;
            run_frame_sized(&mut app, &ctx, Some(time), false, width);
        }
        assert_eq!(failure(&app, "lumen-lyrics"), None, "{width} {fullscreen}");
    }
}

/// Drives the shipped lyric libraries through a whole short song with word
/// times: an opening gap, held words, a background vocal and a split word.
const WORD_TIMED_SONG: &str = r##"
local words = require("lib.words")
local stages = require("lib.stage")

local function check(ok, what) if not ok then error("check failed: " .. what) end end

local model = words.from_lyricsfile(table.concat({
  "version: '1.0'",
  "metadata:",
  "  title: Test",
  "lines:",
  "- text: Hold me",
  "  start_ms: 4000",
  "  end_ms: 6500",
  "  words:",
  "  - text: 'Hold '",
  "    start_ms: 4000",
  "  - text: me",
  "    start_ms: 5000",
  "- text: It''s fine (so fine)",
  "  start_ms: 7000",
  "  end_ms: 9000",
  "  words:",
  "  - text: 'It''s '",
  "    start_ms: 7000",
  "  - text: 'fine '",
  "    start_ms: 7400",
  "  - text: '(so '",
  "    start_ms: 8000",
  "  - text: fine)",
  "    start_ms: 8400",
  "- text: Su-per",
  "  start_ms: 13000",
  "  end_ms: 14000",
  "  words:",
  "  - text: Su-",
  "    start_ms: 13000",
  "  - text: per",
  "    start_ms: 13400",
  "plain: |-",
  "  Hold me",
}, "\n"))

check(model and model.kind == "syllable", "word-timed lyrics are read")
local rows = model.rows
check(#rows == 6, "six rows, got " .. #rows)
check(rows[1].dots and rows[1].at == 0 and rows[1].to == 4000, "the opening gap is a row of dots")
check(rows[2].words[1].t == "Hold" and rows[2].words[1].to == 5000, "a word ends where the next starts")
check(rows[2].words[1].long, "a word held a second is animated letter by letter")
check(rows[3].words[1].t == "It's" and #rows[3].words == 2, "quotes are read, the aside leaves the lead")
check(rows[4].bg and rows[4].words[1].t == "so" and rows[4].words[2].t == "fine", "the aside is a background row")
check(rows[5].dots and rows[5].at == 9000 and rows[5].to == 13000, "a long gap is a row of dots")
check(rows[6].words[1].glue and not rows[6].words[2].glue, "a split word stays together")
check(words.current(rows, 8500, 0) == 3, "a background row is never the current one")
check(words.from_lyricsfile("lines:\n- text: no times\n") == nil, "no timed words, no model")

local plain = words.from_app({ synced = true, lines = {
  { at_ms = 1000, text = "First line of the song" },
  { at_ms = 3000, text = "" },
  { at_ms = 9000, text = "Second line" },
} }, 20000)
check(plain.kind == "line" and #plain.rows == 3, "timed lines without words")
check(plain.rows[1].to == 3000 and plain.rows[2].dots, "an empty line ends the one before it")
local still = words.from_app({ synced = false, lines = { { text = "Only words" } } })
check(still.kind == "static", "lines without times")

local views = { stages.new(), stages.new(), stages.new() }
views[1]:set(model)
views[2]:set(plain)
views[3]:set(still)
local frames = 0
spotifast.panel.set("Song", function(ui, painter, info)
  frames = frames + 1
  ui:allocate(info.width, info.height)
  local track = { playing = true, position_ms = info.time * 1000 }
  local view = views[frames % 3 + 1]
  view:draw(ui, painter, info, {
    x = 0, y = 0, w = info.width, h = info.height, left = 12, right = 12, size = 34, track = track,
  })
  if frames == 40 then spotifast.toast("song done") end
end)
spotifast.panel.open()
"##;

#[test]
fn shipped_lyric_libraries_read_word_times_and_draw_a_song_through() {
    let (mut app, ctx) = app_from(|plugins| {
        write_plugin(plugins, "song", WORD_TIMED_SONG);
        copy_dir(
            &shipped("lumen-lyrics").join("lib"),
            &plugins.join("song").join("lib"),
        );
    });
    for frame in 0..42 {
        let time = f64::from(frame) * 0.36;
        run_frame_sized(&mut app, &ctx, Some(time), false, 1000.0);
    }
    assert_eq!(failure(&app, "song"), None);
    assert!(toasted(&app, "song done"));
}

/// The two modes over both kinds of lyrics, and the clock reading the
/// position the app made for the lyrics.
const LYRICS_MODES: &str = r##"
local words = require("lib.words")
local source = require("lib.source")
local stages = require("lib.stage")

local function check(ok, what) if not ok then error("check failed: " .. what) end end

local timed = words.from_lyricsfile(table.concat({
  "lines:",
  "- text: Hold me",
  "  start_ms: 4000",
  "  end_ms: 6500",
  "  words:",
  "  - text: 'Hold '",
  "    start_ms: 4000",
  "  - text: me",
  "    start_ms: 5000",
  "- text: Su-per (ooh)",
  "  start_ms: 13000",
  "  end_ms: 14000",
  "  words:",
  "  - text: Su-",
  "    start_ms: 13000",
  "  - text: 'per '",
  "    start_ms: 13400",
  "  - text: '(ooh)'",
  "    start_ms: 13600",
}, "\n"))
check(timed.kind == "syllable", "word times are read")

check(source.in_mode(timed, "word") == timed, "word mode keeps real word times")
local lines = source.in_mode(timed, "line")
check(lines.kind == "line", "line mode fills by line")
check(source.in_mode(timed, "line") == lines, "the line view is made once")
check(#lines.rows == #timed.rows, "every row stays")
check(lines.rows[1].dots and lines.rows[1].to == 4000, "gaps stay")
check(lines.rows[2].words[1].t == "Hold" and not lines.rows[2].words[1].at, "no word times in line mode")
check(lines.rows[4].words[1].t == "Su-per" and #lines.rows[4].words == 1, "a split word is one word again")
check(lines.rows[3].dots and lines.rows[5].bg, "the gap and the background voice stay")
check(timed.kind == "syllable" and timed.rows[2].words[1].at == 4000, "the source model is untouched")

local plain = words.from_app({ synced = true, lines = {
  { at_ms = 1000, text = "First line of the song" },
  { at_ms = 9000, text = "Second one" },
  { at_ms = 40000, text = "Far apart" },
} }, 60000)
check(plain.kind == "line", "timed lines")
check(source.in_mode(plain, "line") == plain, "line mode keeps the lines")
local spread = source.in_mode(plain, "word")
check(spread.kind == "syllable" and spread ~= plain, "word mode fills word by word")
check(source.in_mode(plain, "word") == spread, "the word view is made once")
check(plain.rows[1].words[1].at == nil, "the source model is untouched")
local first = spread.rows[1].words
check(#first == 5 and first[1].at == 1000, "the first word starts with the line")
for index = 2, #first do
  check(first[index].at == first[index - 1].to and first[index].to > first[index].at, "words follow one another")
  check(not first[index].long, "a shared out time is not a held note")
end
check(first[1].to - first[1].at > first[3].to - first[3].at, "a longer word takes longer")
check(spread.rows[1].to == 9000, "the line keeps its own end")
local second = spread.rows[2].words
check(second[#second].to <= 9000 + 2000, "a silence after a line is not sung through")

local still = words.from_app({ synced = false, lines = { { text = "Only words" } } })
check(source.in_mode(still, "word") == still and source.in_mode(still, "line") == still, "plain lyrics stay")

local clock = words.clock()
check(clock({ playing = false, position_ms = 5000, lyrics_position_ms = 4700 }, 0) == 4700, "the clock follows the lyrics position")
check(words.clock()({ playing = false, position_ms = 5000 }, 0) == 5000, "and the position without one")

local stage = stages.new()
local views = { source.in_mode(plain, "word"), source.in_mode(timed, "line"), source.in_mode(plain, "line"), timed }
local frames = 0
spotifast.panel.set("Song", function(ui, painter, info)
  frames = frames + 1
  ui:allocate(info.width, info.height)
  local model = views[frames % #views + 1]
  if stage.model ~= model then stage:set(model) end
  stage:draw(ui, painter, info, {
    x = 0, y = 0, w = info.width, h = info.height, left = 12, right = 12, size = 34,
    track = { playing = true, position_ms = info.time * 1000 + 1000 },
  })
  if frames == 40 then spotifast.toast("modes done") end
end)
spotifast.panel.open()
"##;

#[test]
fn shipped_lyric_libraries_fill_by_word_or_by_line_as_asked() {
    let (mut app, ctx) = app_from(|plugins| {
        write_plugin(plugins, "song", LYRICS_MODES);
        copy_dir(
            &shipped("lumen-lyrics").join("lib"),
            &plugins.join("song").join("lib"),
        );
    });
    for frame in 0..42 {
        let time = f64::from(frame) * 0.36;
        run_frame_sized(&mut app, &ctx, Some(time), false, 1000.0);
    }
    assert_eq!(failure(&app, "song"), None);
    assert!(toasted(&app, "modes done"));
}

#[test]
fn shipped_lyrics_pip_draws_every_size_down_to_the_smallest_window_without_failing() {
    let sizes = [
        (1400.0, 700.0),
        (500.0, 700.0),
        (400.0, 160.0),
        (240.0, 96.0),
        (200.0, 120.0),
        (160.0, 90.0),
        (120.0, 60.0),
        (120.0, 300.0),
    ];
    for (width, height) in sizes {
        let size = egui::vec2(width, height);
        let (mut app, ctx) = app_from(|plugins| {
            copy_dir(&shipped("pip-lyrics"), &plugins.join("pip-lyrics"));
        });
        app.lyrics_uri = app.now_playing().map(|now| now.uri);
        app.lyrics = crate::model::Loadable::Loaded(Some(sung_lines()));
        run_frame_rect(&mut app, &ctx, Some(0.5), false, size, Vec::new());
        app.plugins.press_button("pip-lyrics", 0);
        run_frame_rect(&mut app, &ctx, Some(0.8), false, size, Vec::new());
        crate::plugins::pip_attached(&mut app, true);
        assert!(crate::plugins::pip_window(&app), "the button opens it");
        let over = egui::Event::PointerMoved(egui::pos2(width / 2.0, height / 2.0));
        for frame in 0..10 {
            let time = 1.0 + f64::from(frame) * 0.5;
            let events = if frame >= 5 {
                vec![over.clone()]
            } else {
                vec![]
            };
            run_frame_rect(&mut app, &ctx, Some(time), false, size, events);
        }
        assert_eq!(failure(&app, "pip-lyrics"), None, "{width}x{height}");
        assert!(crate::plugins::pip_window(&app), "{width}x{height}");
    }
}

#[test]
fn lyric_plugins_carry_the_same_library_files() {
    for other in ["pip-lyrics", "mini-lyrics"] {
        same_library(other);
    }
}

fn same_library(other: &str) {
    let (first, second) = (
        shipped("lumen-lyrics").join("lib"),
        shipped(other).join("lib"),
    );
    let names = |folder: &Path| -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .expect("read dir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    };
    assert_eq!(names(&first), names(&second));
    for name in names(&first) {
        let read = |folder: &Path| {
            std::fs::read_to_string(folder.join(&name))
                .expect("read file")
                .replace("\r\n", "\n")
        };
        assert_eq!(
            read(&first),
            read(&second),
            "{name} differs between the plugins"
        );
    }
}

/// One frame of a 1400 by 700 window at `time` with `events`.
fn frame_with(app: &mut crate::app::App, ctx: &egui::Context, time: f64, events: Vec<egui::Event>) {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 700.0),
            )),
            time: Some(time),
            events,
            ..Default::default()
        },
        |ui| app.frame_ui(ui),
    );
    output.textures_delta.clear();
    crate::plugins::tick(app);
    std::thread::sleep(std::time::Duration::from_millis(120));
}

fn button(at: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Presses at `at` and lets go there, with frames for the pointer to arrive.
fn click_at(app: &mut crate::app::App, ctx: &egui::Context, time: &mut f64, at: egui::Pos2) {
    for events in [
        vec![egui::Event::PointerMoved(at)],
        vec![button(at, true)],
        vec![button(at, false)],
        vec![egui::Event::PointerMoved(at)],
    ] {
        *time += 0.1;
        frame_with(app, ctx, *time, events);
    }
}

#[test]
fn the_lyrics_pip_seeks_from_its_bar_and_rows_and_sets_the_volume() {
    let (mut app, ctx) = app_from(|plugins| {
        copy_dir(&shipped("pip-lyrics"), &plugins.join("pip-lyrics"));
    });
    app.lyrics_uri = app.now_playing().map(|now| now.uri);
    app.lyrics = crate::model::Loadable::Loaded(Some(sung_lines()));
    let mut time = 0.5;
    frame_with(&mut app, &ctx, time, Vec::new());
    app.plugins.press_button("pip-lyrics", 0);
    time += 0.3;
    frame_with(&mut app, &ctx, time, Vec::new());
    crate::plugins::pip_attached(&mut app, true);
    // The bar fades in while the pointer is over the window.
    for step in 0..8 {
        time += 0.1;
        let at = egui::pos2(900.0 + step as f32, 400.0);
        frame_with(&mut app, &ctx, time, vec![egui::Event::PointerMoved(at)]);
    }
    let duration = app.now_playing().expect("a song").duration_ms;
    // The seek bar runs along the bottom of the lyrics, right of the cover.
    click_at(&mut app, &ctx, &mut time, egui::pos2(960.0, 685.0));
    let position = app.now_playing().expect("a song").position_ms;
    assert!(
        position > duration / 4 && position < duration * 3 / 4,
        "a click halfway along the bar seeks near the middle: {position} of {duration}"
    );
    // The volume bar sits at the right end.
    click_at(&mut app, &ctx, &mut time, egui::pos2(1340.0, 685.0));
    let volume = app.now_playing().expect("a song").volume_percent;
    assert!(
        (40..=60).contains(&volume),
        "a click halfway sets about half: {volume}"
    );
    // The sung row sits a little above the middle of the lyrics; a click on
    // it goes back to where it starts.
    click_at(&mut app, &ctx, &mut time, egui::pos2(900.0, 322.0));
    let position = app.now_playing().expect("a song").position_ms;
    assert!(
        position < 20_000,
        "a click on a row seeks to it: {position}"
    );
    assert_eq!(failure(&app, "pip-lyrics"), None);
    assert!(crate::plugins::pip_window(&app), "the window stays open");
}

#[test]
fn the_mini_player_lyrics_draw_through_a_song_without_failing() {
    let (mut app, ctx) = app_from(|plugins| {
        copy_dir(&shipped("mini-lyrics"), &plugins.join("mini-lyrics"));
    });
    app.settings.winamp_window = true;
    app.lyrics_uri = app.now_playing().map(|now| now.uri);
    app.lyrics = crate::model::Loadable::Loaded(Some(sung_lines()));
    let mut time = 0.5;
    for step in 0..12 {
        time += 0.2;
        let at = egui::pos2(100.0, 300.0 + step as f32);
        frame_with(&mut app, &ctx, time, vec![egui::Event::PointerMoved(at)]);
    }
    assert_eq!(failure(&app, "mini-lyrics"), None);
    assert_eq!(
        app.plugins.mini_windows(),
        vec![("mini-lyrics".to_string(), 100)],
        "the window is open at its height"
    );
    assert_eq!(
        app.plugins.mini_frame("mini-lyrics").as_deref(),
        Some("Lyrics"),
        "in the skin's frame"
    );
}

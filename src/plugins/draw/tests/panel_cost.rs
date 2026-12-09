//! What the lyrics panel costs a frame while words fill, and proof that
//! making it cheaper changes nothing drawn.

use std::path::Path;
use std::time::{Duration, Instant};

use super::{app_from, failure, write_plugin};

fn shipped_lib() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins/lumen-lyrics/lib")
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

/// The panel of Lumen Lyrics over a generated word-timed song: lines of six
/// words every three seconds, a held word and a background vocal in each
/// fourth line, the clock being the app's time.
const PANEL: &str = r##"
local words = require("lib.words")
local stages = require("lib.stage")
local clamp = require("lib.motion").clamp

local out = {
  "version: '1.0'", "metadata:", "  title: Test", "lines:",
}
local names = { "Headlights", "on", "the", "open", "road", "tonight", "We", "keep", "driving", "through" }
for line = 0, 39 do
  local at = line * 3000
  local text, entries = {}, {}
  for w = 0, 5 do
    local name = names[(line + w) % #names + 1]
    text[#text + 1] = name
    local start = at + w * 420 + (w == 5 and 0 or 0)
    entries[#entries + 1] = "  - text: '" .. name .. (w < 5 and " " or "") .. "'\n    start_ms: " .. start
  end
  local last = at + 5 * 420 + (line % 4 == 0 and 1600 or 400)
  out[#out + 1] = "- text: " .. table.concat(text, " ")
  out[#out + 1] = "  start_ms: " .. at
  out[#out + 1] = "  end_ms: " .. last
  out[#out + 1] = "  words:"
  out[#out + 1] = table.concat(entries, "\n")
  if line % 4 == 1 then
    out[#out + 1] = "- text: (ooh yeah)"
    out[#out + 1] = "  start_ms: " .. (at + 1000)
    out[#out + 1] = "  end_ms: " .. (at + 2400)
    out[#out + 1] = "  words:"
    out[#out + 1] = "  - text: '(ooh '\n    start_ms: " .. (at + 1000)
    out[#out + 1] = "  - text: 'yeah)'\n    start_ms: " .. (at + 1500)
  end
end
local model = words.from_lyricsfile(table.concat(out, "\n"))
assert(model and model.kind == "syllable", "model")
local stage = stages.new()
stage:set(model)

spotifast.panel.set("Song", function(ui, painter, info)
  ui:allocate(info.width, info.height)
  local edge = clamp(info.width * 0.06, 12, 28)
  local track = { playing = true, position_ms = info.time * 1000 }
  local moving = stage:draw(ui, painter, info, {
    x = 0, y = 0, w = info.width, h = info.height, left = edge, right = edge,
    size = clamp(info.width * 0.075, 22, 44.8), soft = { 8, 28 }, track = track,
  })
  if moving then spotifast.request_repaint(1 / 60) end
end)
spotifast.panel.open()
"##;

/// The same panel with a painter that draws nothing, to time the Lua alone.
const NULL_PAINTER: &str = r##"
local function null_of(real)
  local nothing = function() end
  local null = {}
  setmetatable(null, { __index = function(_, name)
    if name == "text_size" then return function(_, ...) return real:text_size(...) end end
    if name == "clip" then return function(_, x, y, w, h, body) body() end end
    if name == "fade" then return function(_, a, b, c, d, body) body() end end
    if name == "opacity" then return function(_, a, body) body() end end
    return nothing
  end })
  return null
end
"##;

fn panel_app() -> (crate::app::App, egui::Context) {
    panel_app_with(PANEL.to_owned())
}

fn panel_app_with(lua: String) -> (crate::app::App, egui::Context) {
    app_from(|plugins| {
        write_plugin(plugins, "song", &lua);
        copy_dir(&shipped_lib(), &plugins.join("song").join("lib"));
    })
}

fn run(app: &mut crate::app::App, ctx: &egui::Context, time: f64) -> egui::FullOutput {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1920.0, 1040.0),
            )),
            time: Some(time),
            ..Default::default()
        },
        |ui| app.frame_ui(ui),
    );
    output.textures_delta.clear();
    crate::plugins::tick(app);
    output
}

#[test]
#[ignore = "benchmark"]
fn bench_panel_words() {
    for _ in 0..4 {
        bench_panel(panel_app(), "panel words");
    }
    let lua = format!(
        "{NULL_PAINTER}{}",
        PANEL.replace(
            "local moving = stage:draw(ui, painter,",
            "ui:label(\"\") local moving = stage:draw(ui, null_of(painter),"
        )
    );
    bench_panel(panel_app_with(lua), "panel words, lua only");
}

fn bench_panel((mut app, ctx): (crate::app::App, egui::Context), name: &str) {
    for frame in 0..30 {
        run(&mut app, &ctx, 3.0 + f64::from(frame) / 60.0);
    }
    let _ = crate::profile::take_drawn();
    let _ = crate::profile::take_spans();
    let passes = 600;
    let started = Instant::now();
    let mut tessellate = Duration::ZERO;
    let mut vertices = 0;
    for pass in 0..passes {
        let output = run(&mut app, &ctx, 3.5 + f64::from(pass) / 60.0);
        let t = Instant::now();
        let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
        tessellate += t.elapsed();
        vertices += primitives
            .iter()
            .map(|p| match &p.primitive {
                egui::epaint::Primitive::Mesh(mesh) => mesh.vertices.len(),
                egui::epaint::Primitive::Callback(_) | egui::epaint::Primitive::Clear(_) => 0,
            })
            .sum::<usize>();
    }
    let per = |d: Duration| d.as_secs_f64() * 1000.0 / f64::from(passes);
    eprintln!(
        "BENCH {name}: pass {:.3} ms, tessellate {:.3} ms, {} vertices",
        per(started.elapsed()),
        per(tessellate),
        vertices / passes as usize
    );
    for (key, count, took) in crate::profile::take_drawn() {
        eprintln!(
            "BENCH {name}:   {key} drawn {:.3} ms (x{count})",
            took.as_secs_f64() * 1000.0 / f64::from(count.max(1))
        );
    }
    for (span, took) in crate::profile::take_spans() {
        if span.starts_with("painter.") || span.starts_with("pace") {
            eprintln!("BENCH {name}:   span {span} {:.3} ms/pass", per(took));
        }
    }
    assert_eq!(failure(&app, "song"), None);
}

/// FNV-1a over the debug text of the shapes, with every float rounded to a
/// hundredth: any change to what the panel draws shows, but not the last-bit
/// differences between platforms' sin, cos, exp and the like, which differ
/// between Windows and Linux and even between Linux distributions.
fn digest(shapes: &[egui::epaint::ClippedShape]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for shape in shapes {
        for byte in settle(&format!("{shape:?}")).bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

/// `text` with each float in it (a number with a point or an exponent, not
/// part of a name) written to two decimals, and minus zero as zero.
fn settle(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        let after_name = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        let starts = bytes[i].is_ascii_digit()
            || (bytes[i] == b'-' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit));
        if after_name || !starts {
            out.push(char::from(bytes[i]));
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while i < bytes.len() {
            let exponent_sign = matches!(bytes[i], b'-' | b'+') && bytes[i - 1] == b'e';
            if bytes[i].is_ascii_digit() || matches!(bytes[i], b'.' | b'e') || exponent_sign {
                i += 1;
            } else {
                break;
            }
        }
        let number = &text[start..i];
        match number.parse::<f64>() {
            Ok(value) if number.contains(['.', 'e']) => {
                let rounded = format!("{value:.2}");
                out.push_str(if rounded == "-0.00" { "0.00" } else { &rounded });
            }
            _ => out.push_str(number),
        }
    }
    out
}

#[test]
fn settle_rounds_floats_and_leaves_names_and_integers() {
    assert_eq!(
        settle("Pos2 { x: 12.345678, y: -0.0001 } f32 Managed(64) 1e-7 3.0"),
        "Pos2 { x: 12.35, y: 0.00 } f32 Managed(64) 0.00 3.00"
    );
}

/// Before a word, mid-word, across a line change, with a background vocal
/// showing, and in a held word's letters: what the panel draws at those
/// times must stay what `panel_golden.txt` holds. Regenerate it only for a
/// change that is meant to alter the look: `SPOTIFAST_WRITE_GOLDEN=1`.
/// Without the file the test writes it and passes; commit what it wrote.
#[test]
fn the_panel_draws_the_same_shapes_at_fixed_times() {
    const TIMES: [f64; 8] = [0.2, 0.9, 2.95, 3.05, 4.2, 4.5, 9.4, 13.5];
    let (mut app, ctx) = panel_app();
    let mut lines = Vec::new();
    let mut frame = 0;
    for time in TIMES {
        while f64::from(frame) / 60.0 <= time {
            run(&mut app, &ctx, f64::from(frame) / 60.0 + 0.01);
            frame += 1;
        }
        let output = run(&mut app, &ctx, time + 0.01);
        frame += 1;
        // The panel is the right-hand side of the window.
        let panel: Vec<_> = output
            .shapes
            .into_iter()
            .filter(|shape| shape.clip_rect.min.x > 1000.0)
            .collect();
        assert!(panel.len() > 20, "{} shapes at {time}", panel.len());
        lines.push(format!("{time} {} {:016x}", panel.len(), digest(&panel)));
    }
    assert_eq!(failure(&app, "song"), None);
    let golden =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/plugins/draw/tests/panel_golden.txt");
    let now = lines.join("\n") + "\n";
    if std::env::var_os("SPOTIFAST_WRITE_GOLDEN").is_some() || !golden.exists() {
        std::fs::write(&golden, &now).expect("write golden");
        eprintln!("wrote {}", golden.display());
    }
    let kept = std::fs::read_to_string(&golden).expect("read golden");
    assert_eq!(now, kept.replace("\r\n", "\n"));
}

/// Options a plugin inherits through a metatable draw what plain ones do.
#[test]
fn text_options_through_a_metatable_draw_like_plain_ones() {
    let plugin = |options: &str| {
        format!(
            r##"
local defaults = {{ size = 20, weight = "bold", color = "#ff8800", blur = 2, scale = 1.1 }}
local options = {options}
spotifast.panel.set("Song", function(ui, painter, info)
  ui:allocate(info.width, info.height)
  painter:text(10, 10, "Hello", options)
  painter:text(10, 60, "World", {{ size = 18, sweep = {{ from = 0, to = 20, color = "#ffffff" }} }})
end)
spotifast.panel.open()
"##
        )
    };
    let shapes = |lua: String| {
        let (mut app, ctx) = panel_app_with(lua);
        for frame in 0..4 {
            run(&mut app, &ctx, 1.0 + f64::from(frame) / 60.0);
        }
        let output = run(&mut app, &ctx, 1.1);
        assert_eq!(failure(&app, "song"), None);
        let panel: Vec<_> = output
            .shapes
            .into_iter()
            .filter(|shape| shape.clip_rect.min.x > 1000.0)
            .collect();
        assert!(panel.len() > 2);
        digest(&panel)
    };
    let plain = shapes(plugin("defaults"));
    let inherited = shapes(plugin("setmetatable({}, { __index = defaults })"));
    assert_eq!(plain, inherited);
}

//! Spotify DJ in two parts: the songs of each set play on the player in use,
//! and the DJ's spoken parts play on this computer, ahead of the set.
//!
//! Spotify's DJ context cannot be played by Soloist, and the built-in player
//! may be refused audio keys, but the context still resolves for a signed-in
//! session and the narration comes from a service that needs no audio key.
//! [`Dj`] is the plan that joins the two: it asks for what it needs
//! ([`Step`]) and is told what came back, and never touches a device or the
//! network itself.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use librespot_protocol::{
    client_tts::TtsRequest,
    context::Context,
    tts_resolve::resolve_request::{AudioFormat, TtsProvider, TtsVoice},
};
use protobuf::Enum;

use crate::speaker::Clip;

/// Sets to keep loaded ahead of the one playing.
const SETS_AHEAD: usize = 2;
/// Failed loads in a row before the DJ gives up.
const MAX_FAILURES: u8 = 3;
/// How close to its end the last song of a set is "ending".
const ENDING: Duration = Duration::from_secs(4);
/// The next set starts when the last song has this much left.
const HAND_OVER: Duration = Duration::from_millis(1200);
/// How far back the position of a stopped last song has to jump to count as
/// the player starting over.
const RESET_JUMP_MS: u32 = 2000;
/// A song this near its start has only just begun.
const FRESH_START_MS: u32 = 5000;
/// How often to look in while a set plays.
const WATCH: Duration = Duration::from_secs(1);
/// How often to look in while the end of a set is near or the voice speaks.
const WATCH_CLOSE: Duration = Duration::from_millis(100);
/// Title and artist the player bar shows while the voice speaks.
pub const NARRATION_URI: &str = "spotify:dj:narration";
pub const NARRATION_TITLE: &str = "DJ";
pub const NARRATION_ARTIST: &str = "Spotify DJ";
/// The DJ's own picture, which the player bar and Home's DJ card show where
/// a song would have its cover. It is drawn from the file in the binary, so
/// it needs no network: [`App::attach`](crate::app::App::attach) registers
/// the bytes under this URI with egui's bytes loader.
pub const COVER_URI: &str = "bytes://spotifast-dj-cover.svg";
pub const COVER_SVG: &[u8] = include_bytes!("../assets/dj-cover.svg");
/// The cover's dominant colour, for the tint it would otherwise be read for.
pub const COVER_ACCENT: egui::Color32 = egui::Color32::from_rgb(190, 24, 93);
/// A stopped last song this near its end has finished.
const STOPPED_NEAR_END: Duration = Duration::from_millis(1500);
/// How long a set may go without a song of it playing before the DJ takes it
/// that something else took over.
const GRACE: Duration = Duration::from_secs(20);
/// How often to note what the player shows while nothing about it changes.
const NOTE_EVERY: Duration = Duration::from_secs(10);
/// Target loudness of the songs after Spotify's own normalisation, in LUFS.
const SONG_LOUDNESS: f64 = -14.0;
/// Headroom kept under full scale for a loud clip, in dBTP.
const CEILING: f64 = -1.0;

/// One spoken part: what to ask Spotify to say, and how loud it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Script {
    request: TtsRequest,
    loudness: f64,
    true_peak: f64,
}

impl Script {
    fn parse(metadata: &HashMap<String, String>, prefix: &str) -> Option<Self> {
        let get = |key| metadata.get(&format!("{prefix}.{key}")).map(String::as_str);
        let ssml = get("ssml").filter(|text| !text.trim().is_empty() && text.len() <= 64 * 1024)?;
        let mut request = TtsRequest {
            audio_format: AudioFormat::MP3.into(),
            tts_voice: get("voice")
                .map_or(Some(TtsVoice::VOICE1), TtsVoice::from_str)?
                .into(),
            tts_provider: get("tts_provider")
                .map_or(Some(TtsProvider::SONANTIC_FAST), TtsProvider::from_str)?
                .into(),
            sample_rate_hz: 44_100,
            ..Default::default()
        };
        request.set_ssml(ssml.to_owned());
        let level = |name, fallback| {
            get(name)
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite() && (-120.0..=6.0).contains(value))
                .unwrap_or(fallback)
        };
        Some(Self {
            request,
            loudness: level("loudness", -16.0),
            true_peak: level("true_peak", -3.0),
        })
    }

    pub fn request(&self) -> &TtsRequest {
        &self.request
    }

    /// The factor that brings the clip to the songs' loudness, without
    /// clipping.
    pub fn gain(&self) -> f32 {
        let db = (SONG_LOUDNESS - self.loudness).min(CEILING - self.true_peak);
        10f64.powf(db.clamp(-30.0, 12.0) / 20.0) as f32
    }
}

/// A song of the DJ's context and the spoken parts Spotify attached to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    uri: String,
    segment: Option<String>,
    intro: Option<Script>,
    jump: Option<Script>,
}

/// What one request for the DJ's context brought: songs in order, and where
/// the following ones are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    tracks: Vec<Track>,
    next: Option<String>,
}

impl Page {
    pub fn from_context(context: &Context) -> Self {
        let tracks = context
            .pages
            .iter()
            .flat_map(|page| &page.tracks)
            .filter(|track| track.uri().starts_with("spotify:track:"))
            .map(|track| Track {
                uri: track.uri().to_owned(),
                segment: track.metadata.get("segment").cloned(),
                intro: Script::parse(&track.metadata, "narration.intro"),
                jump: Script::parse(&track.metadata, "narration.jump"),
            })
            .collect();
        let next = context
            .pages
            .last()
            .map(|page| page.next_page_url())
            .filter(|url| url.starts_with("hm://"))
            .map(str::to_owned);
        Self { tracks, next }
    }
}

/// The songs Spotify chose to follow one introduction, with the DJ's words
/// for the first of them.
#[derive(Clone, Debug, PartialEq)]
pub struct Set {
    segment: Option<String>,
    uris: Vec<String>,
    intro: Option<Script>,
    jump: Option<Script>,
}

fn sets(tracks: Vec<Track>) -> Vec<Set> {
    let mut sets: Vec<Set> = Vec::new();
    for track in tracks {
        match sets.last_mut() {
            Some(set) if set.segment == track.segment => set.uris.push(track.uri),
            _ => sets.push(Set {
                segment: track.segment,
                uris: vec![track.uri],
                intro: track.intro,
                jump: track.jump,
            }),
        }
    }
    sets
}

/// Which words open a set: the lead-in of one that follows another, or the
/// words of a deliberate jump to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opening {
    Follow,
    Jump,
}

impl Set {
    fn script(&self, opening: Opening) -> Option<&Script> {
        match opening {
            Opening::Follow => self.intro.as_ref().or(self.jump.as_ref()),
            Opening::Jump => self.jump.as_ref().or(self.intro.as_ref()),
        }
    }
}

/// What the player shows right now, as far as the DJ needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observed {
    pub uri: String,
    pub position_ms: u32,
    pub duration_ms: u32,
    pub playing: bool,
}

/// What the DJ needs done. The caller does it and reports back through the
/// matching method of [`Dj`].
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Read the context, or a later part of it, at this address
    /// ([`Dj::page`]).
    Fetch(String),
    /// Get the speech of `script` ([`Dj::stem`] with the same `serial`).
    FetchStem { serial: u64, script: Script },
    /// Say a clip at this gain, then report [`Dj::spoken`].
    Speak { clip: Arc<Clip>, gain: f32 },
    /// Play these songs, in this order, on the player in use.
    Play(Vec<String>),
    /// Pause the player, if it plays.
    Pause,
    /// Cut off any speech.
    Silence,
    /// The DJ is over, for this reason if there is one to tell.
    Stop(Option<&'static str>),
}

/// Whether the player shows the first song of a set, just begun, straight
/// after the last: Soloist wraps round to the start when Next is pressed on
/// the last song with nothing more to play, and waits there. `before` is
/// the song the player showed at the previous look (none when it showed
/// something else, or nothing); the next to last counts too when the last
/// went by unseen and the player has stopped.
///
/// A set of two cannot tell that from Previous pressed while paused on the
/// last song; a song that is playing there is taken as the listener going
/// back, as in any longer set (Previous lands on the song before, never on
/// the first).
fn wrapped_around(
    before: Option<usize>,
    index: Option<usize>,
    songs: usize,
    shown: &Observed,
    on_last: bool,
) -> bool {
    if songs < 2 || index != Some(0) || shown.position_ms > FRESH_START_MS {
        return false;
    }
    let stopped_or_wrapped = !shown.playing || songs > 2;
    match before {
        Some(before) if before > 0 => match songs.checked_sub(before) {
            Some(1) => stopped_or_wrapped,
            Some(2) => before >= 2 && !shown.playing,
            _ => false,
        },
        // The look in between showed something else: the last song has been
        // seen, and the player stands at the start.
        None => on_last && stopped_or_wrapped,
        Some(_) => false,
    }
}

enum Verdict {
    Going,
    Ended(&'static str),
    Abandoned,
}

#[derive(Debug)]
enum Speech {
    Pending,
    Ready(Arc<Clip>),
    Missing,
}

#[derive(Debug)]
struct Stem {
    serial: u64,
    gain: f32,
    speech: Speech,
}

#[derive(Debug)]
enum Phase {
    /// Waiting for the first part of the context.
    Loading,
    /// Waiting for a set to be loaded, to open it as `Opening`.
    Waiting(Opening),
    /// A set is chosen and its speech is on its way.
    Preparing(Set, Stem),
    Speaking(Set),
    Playing {
        set: Set,
        started: Instant,
        /// A song of the set has been shown playing: the player took the set.
        confirmed: bool,
        /// The set's last song has been shown playing.
        on_last: bool,
        /// That song is in its last seconds.
        ending: bool,
        /// Where that song was last seen, to notice the player starting over.
        last_position_ms: u32,
        /// Which song of the set the player showed last time it showed one.
        last_index: Option<usize>,
    },
}

/// One run of the DJ, from its start to its stop.
#[derive(Debug)]
pub struct Dj {
    phase: Phase,
    sets: VecDeque<Set>,
    /// Where the sets after the loaded ones are.
    cursor: Option<String>,
    fetching: bool,
    failures: u8,
    serial: u64,
    /// The speech for the first of `sets`, asked for ahead of time.
    ahead: Option<Stem>,
    /// What the log has said about the player's state, to say it again only
    /// when it changes.
    noted: Noted,
}

/// What the DJ last wrote to the log about what the player shows.
#[derive(Debug, Default)]
struct Noted {
    state: Option<(Option<String>, bool)>,
    at: Option<Instant>,
}

impl Noted {
    /// The line to log for what the player shows, if there is one: at once
    /// when the song or play state changes, otherwise once in a while (the
    /// second element says the line is only for a debug log).
    fn line(
        &mut self,
        set: &Set,
        shown: Option<&Observed>,
        now: Instant,
    ) -> Option<(String, bool)> {
        let state = (
            shown.map(|shown| shown.uri.clone()),
            shown.is_some_and(|s| s.playing),
        );
        let changed = self.state.as_ref() != Some(&state);
        let due = self
            .at
            .is_none_or(|at| now.duration_since(at) >= NOTE_EVERY);
        if !changed && !due {
            return None;
        }
        self.state = Some(state);
        self.at = Some(now);
        let text = match shown {
            None => "DJ: the player shows nothing".to_owned(),
            Some(shown) => {
                let place = match set.uris.iter().position(|uri| *uri == shown.uri) {
                    Some(index) => format!("song {}/{} of the set", index + 1, set.uris.len()),
                    None => format!("a song outside the set of {}", set.uris.len()),
                };
                format!(
                    "DJ: the player shows {place} ({}), {} at {}/{} ms",
                    shown.uri,
                    if shown.playing {
                        "playing"
                    } else {
                        "not playing"
                    },
                    shown.position_ms,
                    shown.duration_ms
                )
            }
        };
        Some((text, !changed))
    }
}

impl Dj {
    pub fn start(context: &str) -> (Self, Vec<Step>) {
        let dj = Self {
            phase: Phase::Loading,
            sets: VecDeque::new(),
            cursor: Some(context.to_owned()),
            fetching: true,
            failures: 0,
            serial: 0,
            ahead: None,
            noted: Noted::default(),
        };
        (dj, vec![Step::Fetch(context.to_owned())])
    }

    pub fn is_speaking(&self) -> bool {
        matches!(self.phase, Phase::Speaking(_))
    }

    /// When the caller should look in again at the latest: the player may
    /// not draw a frame for a long time, and the end of a set must not wait
    /// for one.
    pub fn watch_interval(&self) -> Option<Duration> {
        match self.phase {
            Phase::Speaking(_) | Phase::Playing { ending: true, .. } => Some(WATCH_CLOSE),
            Phase::Playing { .. } => Some(WATCH),
            _ => None,
        }
    }

    /// Whether the DJ has a set to jump to, or may soon.
    pub fn can_skip(&self) -> bool {
        !matches!(self.phase, Phase::Loading)
            && (!self.sets.is_empty() || self.cursor.is_some() || self.fetching)
    }

    /// Whether songs of a set were handed to the player.
    pub fn is_playing_songs(&self) -> bool {
        matches!(self.phase, Phase::Playing { .. })
    }

    /// The answer to a [`Step::Fetch`].
    pub fn page(&mut self, result: Result<Page, ()>, now: Instant) -> Vec<Step> {
        self.fetching = false;
        let page = match result {
            Ok(page) => page,
            Err(()) => return self.failed(),
        };
        let added = sets(page.tracks);
        self.cursor = page.next;
        if added.is_empty() {
            return self.failed();
        }
        self.failures = 0;
        for set in added {
            match self.sets.back_mut() {
                Some(last) if last.segment.is_some() && last.segment == set.segment => {
                    last.uris.extend(set.uris);
                }
                _ => self.sets.push_back(set),
            }
        }
        match self.phase {
            Phase::Loading => self.open(Opening::Follow, now),
            Phase::Waiting(opening) => self.open(opening, now),
            _ => self.top_up(),
        }
    }

    fn failed(&mut self) -> Vec<Step> {
        self.failures += 1;
        let waiting = matches!(self.phase, Phase::Loading | Phase::Waiting(_));
        if waiting
            && self.sets.is_empty()
            && (self.failures >= MAX_FAILURES || self.cursor.is_none())
        {
            return vec![Step::Stop(Some("Spotify's DJ could not be loaded"))];
        }
        self.top_up()
    }

    /// The answer to a [`Step::FetchStem`]: the speech, or `None` when it
    /// could not be had and the songs go ahead without it.
    pub fn stem(&mut self, serial: u64, clip: Option<Arc<Clip>>, now: Instant) -> Vec<Step> {
        let speech = clip.map_or(Speech::Missing, Speech::Ready);
        if let Some(ahead) = self.ahead.as_mut().filter(|ahead| ahead.serial == serial) {
            ahead.speech = speech;
            return Vec::new();
        }
        match std::mem::replace(&mut self.phase, Phase::Loading) {
            Phase::Preparing(set, mut stem) if stem.serial == serial => {
                stem.speech = speech;
                self.present(set, stem, now)
            }
            other => {
                self.phase = other;
                Vec::new()
            }
        }
    }

    /// The speech has been said.
    pub fn spoken(&mut self, now: Instant) -> Vec<Step> {
        match std::mem::replace(&mut self.phase, Phase::Loading) {
            Phase::Speaking(set) => {
                log::info!("DJ: voice done");
                self.play(set, now)
            }
            other => {
                self.phase = other;
                Vec::new()
            }
        }
    }

    /// The listener asks for the next set, now. `source` names what asked,
    /// for the log.
    pub fn skip(&mut self, source: &str, now: Instant) -> Vec<Step> {
        if !self.can_skip() {
            return Vec::new();
        }
        log::info!("DJ: next set asked for by {source}");
        let mut steps = vec![Step::Silence];
        steps.extend(self.open(Opening::Jump, now));
        steps
    }

    /// Looks at what the player shows while the set plays: hands over to the
    /// next set when the last song ends, and ends the DJ when something else
    /// is playing.
    ///
    /// The end of the last song has several faces: its time runs out, the
    /// player moves on to something outside the set (Spotify's own
    /// continuation, when it is not stopped), or it stops and starts over.
    pub fn observe(&mut self, shown: Option<&Observed>, now: Instant) -> Vec<Step> {
        let Phase::Playing {
            set,
            started,
            confirmed,
            on_last,
            ending,
            last_position_ms,
            last_index,
        } = &mut self.phase
        else {
            return Vec::new();
        };
        if let Some((line, quiet)) = self.noted.line(set, shown, now) {
            if quiet {
                log::debug!("{line}");
            } else {
                log::info!("{line}");
            }
        }
        let in_set = shown.filter(|shown| set.uris.contains(&shown.uri));
        let index = in_set.and_then(|shown| set.uris.iter().position(|uri| *uri == shown.uri));
        let before = *last_index;
        match (in_set, shown) {
            (Some(_), _) => *last_index = index,
            (None, Some(_)) => *last_index = None,
            (None, None) => {}
        }
        if in_set.is_some_and(|shown| shown.playing) {
            *confirmed = true;
        }
        let verdict = match (in_set, shown) {
            (Some(shown), _) => {
                let remaining = Duration::from_millis(u64::from(
                    shown.duration_ms.saturating_sub(shown.position_ms),
                ));
                let last = set.uris.last() == Some(&shown.uri) && shown.duration_ms > 0;
                if last && !*confirmed && now.duration_since(*started) <= GRACE {
                    // A state that never showed the set playing may be the
                    // previous set's, left over: it ends nothing.
                    Verdict::Going
                } else if last {
                    *on_last = true;
                    if remaining <= ENDING {
                        *ending = true;
                    } else if shown.playing {
                        // Wound back while playing: the end is not near.
                        *ending = false;
                    }
                    let started_over = *ending
                        && !shown.playing
                        && shown.position_ms <= RESET_JUMP_MS
                        && shown.position_ms.saturating_add(RESET_JUMP_MS) < *last_position_ms;
                    *last_position_ms = shown.position_ms;
                    if remaining <= HAND_OVER {
                        Verdict::Ended("the last song ran out")
                    } else if !shown.playing && remaining <= STOPPED_NEAR_END {
                        Verdict::Ended("the player stopped at the end of the last song")
                    } else if started_over {
                        Verdict::Ended("the player started over after the last song")
                    } else {
                        Verdict::Going
                    }
                } else if *confirmed
                    && wrapped_around(before, index, set.uris.len(), shown, *on_last)
                {
                    Verdict::Ended(
                        "the player went back to the start of the set after the last song",
                    )
                } else if *ending {
                    Verdict::Ended("the player left the last song for an earlier one")
                } else {
                    Verdict::Going
                }
            }
            // Something else began right after the last song: Spotify's
            // continuation, or a Next. Something else already under way is
            // another listener's doing.
            (None, Some(other)) if *on_last => {
                if *ending || other.position_ms <= FRESH_START_MS {
                    Verdict::Ended("the player moved past the set")
                } else {
                    Verdict::Abandoned
                }
            }
            (None, None) if *on_last && *ending => {
                Verdict::Ended("the player showed nothing after the set")
            }
            _ if now.duration_since(*started) > GRACE => Verdict::Abandoned,
            _ => Verdict::Going,
        };
        match verdict {
            Verdict::Going => Vec::new(),
            Verdict::Ended(why) => {
                log::info!("DJ: end of the set detected: {why}");
                self.open(Opening::Follow, now)
            }
            Verdict::Abandoned => {
                log::info!(
                    "DJ: stopped, the player showed something else for {} s after the set began (showing {})",
                    GRACE.as_secs(),
                    shown.map_or("nothing", |shown| shown.uri.as_str())
                );
                vec![Step::Stop(None)]
            }
        }
    }

    /// Takes the next set and opens it with its speech, or with the songs
    /// when it has none.
    fn open(&mut self, opening: Opening, now: Instant) -> Vec<Step> {
        let ahead = self.ahead.take();
        let Some(set) = self.sets.pop_front() else {
            if !self.fetching && (self.cursor.is_none() || self.failures >= MAX_FAILURES) {
                return vec![Step::Stop(Some("Spotify's DJ has no more sets"))];
            }
            self.phase = Phase::Waiting(opening);
            return self.top_up();
        };
        let (stem, mut steps) = match (opening, ahead) {
            // What was asked for ahead of time is the lead-in.
            (Opening::Follow, Some(ahead)) => (ahead, Vec::new()),
            _ => self.ask(&set, opening),
        };
        steps.extend(self.present(set, stem, now));
        steps
    }

    /// Asks for the speech that opens `set`; with none to ask for, the
    /// answer is that it is missing.
    fn ask(&mut self, set: &Set, opening: Opening) -> (Stem, Vec<Step>) {
        self.serial += 1;
        let serial = self.serial;
        match set.script(opening) {
            Some(script) => (
                Stem {
                    serial,
                    gain: script.gain(),
                    speech: Speech::Pending,
                },
                vec![Step::FetchStem {
                    serial,
                    script: script.clone(),
                }],
            ),
            None => (
                Stem {
                    serial,
                    gain: 1.0,
                    speech: Speech::Missing,
                },
                Vec::new(),
            ),
        }
    }

    /// Does what the state of the speech of a chosen set calls for.
    fn present(&mut self, set: Set, stem: Stem, now: Instant) -> Vec<Step> {
        match stem.speech {
            Speech::Pending => {
                self.phase = Phase::Preparing(set, stem);
                Vec::new()
            }
            Speech::Ready(clip) => {
                log::info!("DJ: voice starts, {} ms", clip.duration().as_millis());
                self.phase = Phase::Speaking(set);
                let mut steps = vec![
                    Step::Pause,
                    Step::Speak {
                        clip,
                        gain: stem.gain,
                    },
                ];
                steps.extend(self.top_up());
                steps
            }
            Speech::Missing => {
                log::info!("DJ: no voice for this set");
                self.play(set, now)
            }
        }
    }

    fn play(&mut self, set: Set, now: Instant) -> Vec<Step> {
        let uris = set.uris.len();
        let mut steps = vec![Step::Play(set.uris.clone())];
        self.phase = Phase::Playing {
            set,
            started: now,
            confirmed: false,
            on_last: false,
            ending: false,
            last_position_ms: 0,
            last_index: None,
        };
        log::info!("DJ: set starts, {} songs", uris);
        if let Phase::Playing { set, .. } = &self.phase {
            log::debug!("DJ: the set is {}", set.uris.join(" "));
        }
        steps.extend(self.top_up());
        steps
    }

    /// Loads more of the context while fewer than [`SETS_AHEAD`] sets are
    /// waiting, and asks for the speech of the set that comes next.
    fn top_up(&mut self) -> Vec<Step> {
        let mut steps = Vec::new();
        if !self.fetching
            && self.failures < MAX_FAILURES
            && self.sets.len() < SETS_AHEAD
            && let Some(cursor) = self.cursor.clone()
        {
            self.fetching = true;
            steps.push(Step::Fetch(cursor));
        }
        if self.ahead.is_none()
            && let Some(front) = self.sets.front().cloned()
        {
            let (stem, ask) = self.ask(&front, Opening::Follow);
            self.ahead = Some(stem);
            steps.extend(ask);
        }
        steps
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use librespot_protocol::{context_page::ContextPage, context_track::ContextTrack};

    const DJ: &str = "spotify:playlist:dj";

    fn track(n: u32, segment: &str, words: &[(&str, &str)]) -> ContextTrack {
        let mut track = ContextTrack {
            uri: Some(format!("spotify:track:{n:022}")),
            ..Default::default()
        };
        track.metadata.insert("segment".into(), segment.into());
        for (kind, text) in words {
            track
                .metadata
                .insert(format!("narration.{kind}.ssml"), (*text).into());
        }
        track
    }

    fn uri(n: u32) -> String {
        format!("spotify:track:{n:022}")
    }

    fn context(tracks: Vec<ContextTrack>, next: Option<&str>) -> Context {
        Context {
            pages: vec![ContextPage {
                tracks,
                next_page_url: next.map(str::to_owned),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    /// Two sets of two songs, each opened by words; a cursor to more.
    fn first_page() -> Page {
        Page::from_context(&context(
            vec![
                track(1, "a", &[("intro", "welcome")]),
                track(2, "a", &[]),
                track(3, "b", &[("intro", "next up"), ("jump", "let us jump")]),
                track(4, "b", &[]),
            ],
            Some("hm://lexicon/page2"),
        ))
    }

    fn clip() -> Arc<Clip> {
        Arc::new(Clip::new(vec![0.0; 8], 44_100, 1))
    }

    fn shown(n: u32, position_ms: u32, playing: bool) -> Observed {
        Observed {
            uri: uri(n),
            position_ms,
            duration_ms: 200_000,
            playing,
        }
    }

    fn ssml(step: &Step) -> String {
        match step {
            Step::FetchStem { script, .. } => script.request().ssml().to_owned(),
            other => panic!("not a speech request: {other:?}"),
        }
    }

    fn serial(step: &Step) -> u64 {
        match step {
            Step::FetchStem { serial, .. } => *serial,
            other => panic!("not a speech request: {other:?}"),
        }
    }

    fn speaks(steps: &[Step]) -> bool {
        matches!(steps, [Step::Pause, Step::Speak { .. }, ..])
    }

    /// A DJ whose first set is playing, with the second set's speech asked
    /// for. Returns the serial of that request.
    fn playing(now: Instant) -> (Dj, u64) {
        let (mut dj, steps) = Dj::start(DJ);
        assert_eq!(steps, [Step::Fetch(DJ.into())]);
        let steps = dj.page(Ok(first_page()), now);
        let first = serial(&steps[0]);
        assert_eq!(ssml(&steps[0]), "welcome");
        let steps = dj.stem(first, Some(clip()), now);
        assert!(speaks(&steps));
        let ahead = steps
            .iter()
            .find(|step| matches!(step, Step::FetchStem { .. }))
            .expect("the next set's speech is asked for ahead");
        assert_eq!(ssml(ahead), "next up");
        let ahead = serial(ahead);
        let steps = dj.spoken(now);
        assert_eq!(steps[0], Step::Play(vec![uri(1), uri(2)]));
        (dj, ahead)
    }

    #[test]
    fn a_page_becomes_sets_by_segment_and_drops_placeholders() {
        let mut placeholder = ContextTrack {
            uri: Some("spotify:meta:node_rules_placeholder".into()),
            ..Default::default()
        };
        placeholder.metadata.insert("segment".into(), "a".into());
        let page = Page::from_context(&context(
            vec![placeholder, track(1, "a", &[]), track(2, "b", &[])],
            Some("not a service address"),
        ));
        let found = sets(page.tracks);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].uris, [uri(1)]);
        assert_eq!(found[1].uris, [uri(2)]);
        assert_eq!(page.next, None);
        assert_eq!(first_page().next.as_deref(), Some("hm://lexicon/page2"));
    }

    #[test]
    fn an_unknown_voice_or_empty_words_are_no_speech() {
        let mut meta = HashMap::from([("narration.intro.ssml".to_owned(), "  ".to_owned())]);
        assert!(Script::parse(&meta, "narration.intro").is_none());
        meta.insert("narration.intro.ssml".into(), "hello".into());
        assert!(Script::parse(&meta, "narration.intro").is_some());
        meta.insert("narration.intro.voice".into(), "NO_SUCH_VOICE".into());
        assert!(Script::parse(&meta, "narration.intro").is_none());
    }

    #[test]
    fn speech_is_brought_to_the_songs_loudness_without_clipping() {
        let words = |loudness: &str, peak: &str| {
            let meta = HashMap::from([
                ("narration.intro.ssml".to_owned(), "hi".to_owned()),
                ("narration.intro.loudness".to_owned(), loudness.to_owned()),
                ("narration.intro.true_peak".to_owned(), peak.to_owned()),
            ]);
            Script::parse(&meta, "narration.intro").unwrap().gain()
        };
        // 4 dB quieter than the songs, with room to be raised by it.
        assert!((words("-18", "-10") - 10f32.powf(4.0 / 20.0)).abs() < 1e-4);
        // The same loudness, but the peak leaves only 1 dB.
        assert!((words("-18", "-2") - 10f32.powf(1.0 / 20.0)).abs() < 1e-4);
    }

    #[test]
    fn the_dj_speaks_first_and_then_plays_the_set_while_the_next_one_is_made_ready() {
        playing(Instant::now());
    }

    #[test]
    fn a_set_without_words_plays_straight_away() {
        let now = Instant::now();
        let (mut dj, _) = Dj::start(DJ);
        let page = Page::from_context(&context(vec![track(1, "a", &[]), track(2, "a", &[])], None));
        let steps = dj.page(Ok(page), now);
        assert_eq!(steps, [Step::Play(vec![uri(1), uri(2)])]);
        assert!(!dj.can_skip());
    }

    #[test]
    fn speech_that_cannot_be_had_is_left_out() {
        let now = Instant::now();
        let (mut dj, _) = Dj::start(DJ);
        let steps = dj.page(Ok(first_page()), now);
        let steps = dj.stem(serial(&steps[0]), None, now);
        assert_eq!(steps[0], Step::Play(vec![uri(1), uri(2)]));
    }

    #[test]
    fn an_answer_to_an_old_request_is_ignored() {
        let now = Instant::now();
        let (mut dj, ahead) = playing(now);
        assert!(dj.stem(ahead + 7, Some(clip()), now).is_empty());
        assert!(dj.stem(0, Some(clip()), now).is_empty());
    }

    #[test]
    fn the_next_set_takes_over_when_the_last_song_ends() {
        let now = Instant::now();
        let (mut dj, ahead) = playing(now);
        assert!(dj.stem(ahead, Some(clip()), now).is_empty());
        assert!(dj.observe(Some(&shown(1, 10_000, true)), now).is_empty());
        assert!(dj.observe(Some(&shown(2, 100_000, true)), now).is_empty());
        assert_eq!(dj.watch_interval(), Some(WATCH));
        assert!(dj.observe(Some(&shown(2, 197_000, true)), now).is_empty());
        assert_eq!(
            dj.watch_interval(),
            Some(WATCH_CLOSE),
            "the end is near, so look in often"
        );
        let steps = dj.observe(Some(&shown(2, 199_700, true)), now);
        assert!(speaks(&steps));
        assert!(dj.is_speaking());
        let steps = dj.spoken(now);
        assert_eq!(steps[0], Step::Play(vec![uri(3), uri(4)]));
    }

    #[test]
    fn a_last_song_that_stopped_at_its_end_hands_over_but_a_pause_midway_does_not() {
        let now = Instant::now();
        let (mut dj, ahead) = playing(now);
        dj.stem(ahead, Some(clip()), now);
        assert!(dj.observe(Some(&shown(2, 100_000, false)), now).is_empty());
        assert!(dj.observe(Some(&shown(2, 197_000, true)), now).is_empty());
        let steps = dj.observe(Some(&shown(2, 199_000, false)), now);
        assert!(speaks(&steps));
    }

    /// A DJ whose first set of five songs plays, with the speech for the
    /// second set ready.
    fn playing_five(now: Instant) -> Dj {
        let (mut dj, _) = Dj::start(DJ);
        let mut tracks = vec![track(1, "a", &[("intro", "welcome")])];
        tracks.extend((2..=5).map(|n| track(n, "a", &[])));
        tracks.push(track(6, "b", &[("intro", "next up")]));
        tracks.push(track(7, "b", &[]));
        let steps = dj.page(Ok(Page::from_context(&context(tracks, None))), now);
        let steps = dj.stem(serial(&steps[0]), Some(clip()), now);
        let ahead = steps
            .iter()
            .find(|step| matches!(step, Step::FetchStem { .. }))
            .map(serial)
            .expect("the next set's speech is asked for ahead");
        let steps = dj.spoken(now);
        assert_eq!(steps[0], Step::Play((1..=5).map(uri).collect()));
        assert!(dj.stem(ahead, Some(clip()), now).is_empty());
        dj
    }

    #[test]
    fn next_on_the_last_song_wraps_the_player_to_the_first_and_that_hands_over() {
        let now = Instant::now();
        let mut dj = playing_five(now);
        for n in 1..=5 {
            assert!(dj.observe(Some(&shown(n, 400, true)), now).is_empty());
        }
        // No more to play: Soloist waits at the start of the set.
        let steps = dj.observe(Some(&shown(1, 0, false)), now);
        assert!(speaks(&steps), "{steps:?}");
    }

    #[test]
    fn a_wrap_is_noticed_even_when_the_last_song_went_by_unseen() {
        let now = Instant::now();
        let mut dj = playing_five(now);
        for n in 1..=4 {
            assert!(dj.observe(Some(&shown(n, 400, true)), now).is_empty());
        }
        let steps = dj.observe(Some(&shown(1, 0, false)), now);
        assert!(speaks(&steps), "{steps:?}");
    }

    #[test]
    fn going_back_to_the_first_song_is_not_a_hand_over_unless_it_follows_the_last() {
        let now = Instant::now();
        let mut dj = playing_five(now);
        for n in [1, 2, 3, 2, 1] {
            assert!(dj.observe(Some(&shown(n, 400, true)), now).is_empty());
        }
        assert!(dj.observe(Some(&shown(1, 0, false)), now).is_empty());
        // In a set of two, Previous from the last song plays the first.
        let (mut dj, ahead) = playing(now);
        dj.stem(ahead, Some(clip()), now);
        assert!(dj.observe(Some(&shown(2, 1000, true)), now).is_empty());
        assert!(dj.observe(Some(&shown(1, 0, true)), now).is_empty());
        // And pausing at the start of the first song is nothing either.
        assert!(dj.observe(Some(&shown(1, 0, false)), now).is_empty());
    }

    #[test]
    fn a_wrap_that_follows_an_empty_look_is_still_a_hand_over() {
        let now = Instant::now();
        let mut dj = playing_five(now);
        for n in 1..=5 {
            assert!(dj.observe(Some(&shown(n, 400, true)), now).is_empty());
        }
        // The player shows nothing for one look.
        assert!(dj.observe(None, now).is_empty());
        let steps = dj.observe(Some(&shown(1, 0, false)), now);
        assert!(speaks(&steps), "{steps:?}");
    }

    #[test]
    fn a_pause_on_the_way_back_through_a_set_is_not_a_wrap() {
        let now = Instant::now();
        let mut dj = playing_five(now);
        for n in 1..=4 {
            assert!(dj.observe(Some(&shown(n, 400, true)), now).is_empty());
        }
        // Next to last, paused, Previous to the song before: not the first.
        assert!(dj.observe(Some(&shown(3, 0, false)), now).is_empty());
        let fresh = |dj: &mut Dj, n, playing| dj.observe(Some(&shown(n, 0, playing)), now);
        // In a set of three, Previous from the middle song while paused lands
        // on the first, which is not a wrap either.
        let mut dj = {
            let (mut dj, _) = Dj::start(DJ);
            let tracks = vec![
                track(1, "a", &[]),
                track(2, "a", &[]),
                track(3, "a", &[]),
                track(4, "b", &[]),
            ];
            let steps = dj.page(Ok(Page::from_context(&context(tracks, None))), now);
            assert_eq!(steps[0], Step::Play((1..=3).map(uri).collect()));
            dj
        };
        assert!(fresh(&mut dj, 1, true).is_empty());
        assert!(fresh(&mut dj, 2, false).is_empty());
        assert!(fresh(&mut dj, 1, false).is_empty());
        // The last song of the three, wrapped while playing: a hand-over.
        assert!(fresh(&mut dj, 2, true).is_empty());
        assert!(fresh(&mut dj, 3, true).is_empty());
        assert!(!fresh(&mut dj, 1, true).is_empty());
    }

    #[test]
    fn what_the_player_shows_is_logged_when_it_changes_and_rarely_otherwise() {
        let now = Instant::now();
        let (dj, _) = playing(now);
        let Phase::Playing { set, .. } = &dj.phase else {
            panic!("a set plays");
        };
        let set = set.clone();
        let mut noted = Noted::default();
        let (line, quiet) = noted.line(&set, Some(&shown(2, 1500, true)), now).unwrap();
        assert!(!quiet);
        assert!(line.contains("song 2/2 of the set") && line.contains("playing at 1500/200000"));
        let soon = now + Duration::from_secs(1);
        assert!(
            noted
                .line(&set, Some(&shown(2, 2500, true)), soon)
                .is_none()
        );
        let (line, quiet) = noted
            .line(&set, Some(&shown(2, 2500, false)), soon)
            .unwrap();
        assert!(!quiet && line.contains("not playing"));
        let (line, _) = noted.line(&set, Some(&shown(9, 0, true)), soon).unwrap();
        assert!(line.contains("outside the set of 2"));
        let later = soon + NOTE_EVERY;
        let (_, quiet) = noted.line(&set, Some(&shown(9, 0, true)), later).unwrap();
        assert!(quiet, "a repeat is only for the debug log");
        let (line, _) = noted.line(&set, None, later).unwrap();
        assert!(line.contains("shows nothing"));
    }

    #[test]
    fn a_set_whose_speech_is_late_waits_for_it_before_the_hand_over() {
        let now = Instant::now();
        let (mut dj, ahead) = playing(now);
        dj.observe(Some(&shown(2, 197_000, true)), now);
        assert!(dj.observe(Some(&shown(2, 199_700, true)), now).is_empty());
        assert!(!dj.is_speaking());
        let steps = dj.stem(ahead, Some(clip()), now);
        assert!(speaks(&steps));
    }

    #[test]
    fn the_player_moving_past_an_ending_set_counts_as_its_end() {
        let now = Instant::now();
        let (mut dj, ahead) = playing(now);
        dj.stem(ahead, None, now);
        dj.observe(Some(&shown(2, 197_000, true)), now);
        let steps = dj.observe(Some(&shown(99, 1_000, true)), now);
        assert_eq!(steps[0], Step::Play(vec![uri(3), uri(4)]));
    }

    #[test]
    fn something_else_playing_ends_the_dj_once_the_set_had_time_to_start() {
        let now = Instant::now();
        let (mut dj, _) = playing(now);
        assert!(dj.observe(Some(&shown(99, 1_000, true)), now).is_empty());
        assert!(dj.observe(None, now + Duration::from_secs(5)).is_empty());
        let later = now + GRACE + Duration::from_secs(1);
        assert_eq!(
            dj.observe(Some(&shown(99, 1_000, true)), later),
            [Step::Stop(None)]
        );
    }

    #[test]
    fn skipping_jumps_to_the_next_set_with_its_jump_words() {
        let now = Instant::now();
        let (mut dj, _) = playing(now);
        assert!(dj.can_skip());
        let steps = dj.skip("test", now);
        assert_eq!(steps[0], Step::Silence);
        assert_eq!(ssml(&steps[1]), "let us jump");
        let steps = dj.stem(serial(&steps[1]), Some(clip()), now);
        assert!(speaks(&steps));
        assert_eq!(dj.spoken(now)[0], Step::Play(vec![uri(3), uri(4)]));
    }

    #[test]
    fn skipping_with_no_set_loaded_waits_for_the_next_part_of_the_context() {
        let now = Instant::now();
        let (mut dj, _) = playing(now);
        // The only waiting set goes to a first skip; the next part of the
        // context is already being fetched by the one after it.
        let steps = dj.skip("test", now);
        dj.stem(serial(&steps[1]), None, now);
        let steps = dj.skip("test", now);
        assert_eq!(steps, [Step::Silence]);
        let page = Page::from_context(&context(
            vec![track(5, "c", &[("intro", "and now this")])],
            None,
        ));
        let steps = dj.page(Ok(page), now);
        assert_eq!(ssml(&steps[0]), "and now this");
    }

    #[test]
    fn the_dj_stops_when_the_context_runs_out() {
        let now = Instant::now();
        let (mut dj, _) = Dj::start(DJ);
        let page = Page::from_context(&context(vec![track(1, "a", &[])], None));
        dj.page(Ok(page), now);
        dj.observe(Some(&shown(1, 197_000, true)), now);
        let steps = dj.observe(Some(&shown(1, 199_800, true)), now);
        assert!(matches!(steps[..], [Step::Stop(Some(_))]));
    }

    #[test]
    fn a_context_that_will_not_load_ends_the_dj_after_three_tries() {
        let now = Instant::now();
        let (mut dj, _) = Dj::start(DJ);
        assert_eq!(dj.page(Err(()), now), [Step::Fetch(DJ.into())]);
        assert_eq!(dj.page(Err(()), now), [Step::Fetch(DJ.into())]);
        assert!(matches!(dj.page(Err(()), now)[..], [Step::Stop(Some(_))]));
        let (mut dj, _) = Dj::start(DJ);
        let page = Page::from_context(&context(vec![], Some("hm://x/y")));
        assert_eq!(dj.page(Ok(page), now), [Step::Fetch("hm://x/y".into())]);
        assert_eq!(dj.page(Err(()), now), [Step::Fetch("hm://x/y".into())]);
        assert!(matches!(dj.page(Err(()), now)[..], [Step::Stop(Some(_))]));
    }

    #[test]
    fn waiting_for_a_set_ends_when_loading_has_failed_for_good() {
        let now = Instant::now();
        let (mut dj, _) = playing(now);
        for _ in 0..3 {
            dj.page(Err(()), now);
        }
        dj.skip("test", now);
        let steps = dj.skip("test", now);
        assert!(matches!(steps[..], [Step::Silence, Step::Stop(Some(_))]));
    }

    #[test]
    fn leaving_the_set_after_its_last_song_began_is_the_end_of_the_set() {
        let now = Instant::now();
        let (mut dj, ahead) = playing(now);
        dj.stem(ahead, Some(clip()), now);
        assert!(dj.observe(Some(&shown(2, 5_000, true)), now).is_empty());
        let steps = dj.observe(Some(&shown(99, 0, true)), now);
        assert!(
            speaks(&steps),
            "a Next on the last song moves on to the next set"
        );
    }

    #[test]
    fn spotify_continuing_after_the_last_song_hands_over_even_when_the_end_was_not_seen() {
        let now = Instant::now();
        let (mut dj, ahead) = playing(now);
        dj.stem(ahead, Some(clip()), now);
        // The last song was only ever seen far from its end; the next look
        // finds Spotify's own continuation.
        assert!(dj.observe(Some(&shown(2, 30_000, true)), now).is_empty());
        let steps = dj.observe(Some(&shown(500, 0, true)), now);
        assert!(speaks(&steps));
    }

    #[test]
    fn a_player_that_stops_and_starts_over_after_the_last_song_hands_over() {
        let now = Instant::now();
        let (mut dj, ahead) = playing(now);
        dj.stem(ahead, Some(clip()), now);
        assert!(dj.observe(Some(&shown(2, 197_000, true)), now).is_empty());
        let steps = dj.observe(Some(&shown(2, 0, false)), now);
        assert!(speaks(&steps), "paused at the start of the same song");
    }

    #[test]
    fn a_player_that_wraps_to_the_first_song_after_the_last_hands_over() {
        let now = Instant::now();
        let (mut dj, ahead) = playing(now);
        dj.stem(ahead, Some(clip()), now);
        assert!(dj.observe(Some(&shown(2, 197_000, true)), now).is_empty());
        let steps = dj.observe(Some(&shown(1, 0, true)), now);
        assert!(speaks(&steps));
    }

    #[test]
    fn restarting_the_last_song_by_hand_or_pausing_it_early_does_not_hand_over() {
        let now = Instant::now();
        let (mut dj, ahead) = playing(now);
        dj.stem(ahead, Some(clip()), now);
        assert!(dj.observe(Some(&shown(2, 197_000, true)), now).is_empty());
        assert!(dj.observe(Some(&shown(2, 197_000, false)), now).is_empty());
        assert!(dj.observe(Some(&shown(2, 1_000, true)), now).is_empty());
        assert!(dj.observe(Some(&shown(2, 60_000, true)), now).is_empty());
    }

    #[test]
    fn the_state_going_blank_after_the_last_song_began_hands_over() {
        let now = Instant::now();
        let (mut dj, ahead) = playing(now);
        dj.stem(ahead, Some(clip()), now);
        assert!(dj.observe(Some(&shown(2, 100_000, true)), now).is_empty());
        assert!(
            dj.observe(None, now).is_empty(),
            "a blink mid-song is not the end"
        );
        assert!(dj.observe(Some(&shown(2, 197_000, true)), now).is_empty());
        assert!(speaks(&dj.observe(None, now)));
    }

    #[test]
    fn something_already_playing_elsewhere_stops_the_dj_instead_of_being_talked_over() {
        let now = Instant::now();
        let (mut dj, ahead) = playing(now);
        dj.stem(ahead, Some(clip()), now);
        assert!(dj.observe(Some(&shown(2, 100_000, true)), now).is_empty());
        assert_eq!(
            dj.observe(Some(&shown(99, 80_000, true)), now),
            [Step::Stop(None)]
        );
    }

    #[test]
    fn winding_the_last_song_back_and_pausing_there_is_not_an_end() {
        let now = Instant::now();
        let (mut dj, ahead) = playing(now);
        dj.stem(ahead, Some(clip()), now);
        assert!(dj.observe(Some(&shown(2, 197_000, true)), now).is_empty());
        assert!(dj.observe(Some(&shown(2, 50_000, true)), now).is_empty());
        assert_eq!(dj.watch_interval(), Some(WATCH));
        assert!(dj.observe(Some(&shown(2, 50_000, false)), now).is_empty());
        assert!(dj.observe(Some(&shown(1, 10_000, true)), now).is_empty());
    }

    #[test]
    fn a_tick_that_only_saw_the_end_still_hands_over() {
        let now = Instant::now();
        let (mut dj, ahead) = playing(now);
        dj.stem(ahead, Some(clip()), now);
        assert!(dj.observe(Some(&shown(2, 100_000, true)), now).is_empty());
        let steps = dj.observe(Some(&shown(2, 200_000, false)), now);
        assert!(speaks(&steps));
    }

    #[test]
    fn a_failed_load_ahead_never_stops_a_set_that_plays() {
        let now = Instant::now();
        let (mut dj, _) = playing(now);
        dj.page(Err(()), now);
        dj.page(Err(()), now);
        dj.page(Err(()), now);
        assert!(dj.is_playing_songs());
    }

    #[test]
    fn a_later_part_continues_the_set_it_began_in() {
        let now = Instant::now();
        let (mut dj, _) = playing(now);
        let page = Page::from_context(&context(vec![track(5, "b", &[])], None));
        dj.page(Ok(page), now);
        let steps = dj.skip("test", now);
        let steps = dj.stem(serial(&steps[1]), None, now);
        assert_eq!(steps[0], Step::Play(vec![uri(3), uri(4), uri(5)]));
    }

    #[test]
    fn a_state_left_over_from_before_the_set_does_not_end_it() {
        let now = Instant::now();
        let (mut dj, _) = playing(now);
        // Paused at the very end of the set's last song: not shown playing
        // since the set was handed over, so it is not the set ending.
        assert!(dj.observe(Some(&shown(2, 199_900, false)), now).is_empty());
        assert!(dj.observe(Some(&shown(2, 200_000, false)), now).is_empty());
        assert!(dj.is_playing_songs());
    }

    #[test]
    fn a_set_never_shown_playing_ends_by_its_last_song_after_the_grace() {
        let now = Instant::now();
        let (mut dj, ahead) = playing(now);
        dj.stem(ahead, Some(clip()), now);
        let late = now + GRACE + Duration::from_secs(1);
        assert!(speaks(&dj.observe(Some(&shown(2, 199_900, false)), late)));
    }

    /// One voice, five songs, the next voice: nothing in between asks for a
    /// set by itself.
    #[test]
    fn five_songs_play_between_two_voices() {
        let now = Instant::now();
        let songs: Vec<ContextTrack> = (1..=10)
            .map(|n| {
                let words: &[(&str, &str)] = match n {
                    1 => &[("intro", "welcome")],
                    6 => &[("intro", "next up")],
                    _ => &[],
                };
                track(n, if n <= 5 { "a" } else { "b" }, words)
            })
            .collect();
        let (mut dj, _) = Dj::start(DJ);
        let steps = dj.page(Ok(Page::from_context(&context(songs, None))), now);
        let steps = dj.stem(serial(&steps[0]), Some(clip()), now);
        assert!(speaks(&steps));
        let ahead = steps
            .iter()
            .find(|step| matches!(step, Step::FetchStem { .. }))
            .map(serial)
            .expect("the second voice is asked for ahead");
        // Nothing observed while the voice speaks asks for anything.
        assert!(dj.observe(Some(&shown(99, 0, false)), now).is_empty());
        let play = dj.spoken(now);
        assert_eq!(play[0], Step::Play((1..=5).map(uri).collect()));
        assert!(dj.stem(ahead, Some(clip()), now).is_empty());
        // The first song begins; the others follow without a word.
        for n in 1..=5 {
            for (position, playing) in [(500, true), (100_000, true), (197_000, true)] {
                assert!(
                    dj.observe(Some(&shown(n, position, playing)), now)
                        .is_empty(),
                    "song {n} at {position}"
                );
            }
        }
        let steps = dj.observe(Some(&shown(5, 199_000, true)), now);
        assert!(speaks(&steps));
        assert_eq!(dj.spoken(now)[0], Step::Play((6..=10).map(uri).collect()));
    }
}

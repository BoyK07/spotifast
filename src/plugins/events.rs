use std::time::{Duration, Instant};

use serde_json::Value;

use super::player::{LyricsView, Observation, Provenance, Repeat, Theme, Window};

/// The part of the now-playing state plugins see.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub uri: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub art_url: Option<String>,
    pub duration_ms: u32,
    pub position_ms: u32,
    /// How far lyrics trail `position_ms`, in milliseconds. See
    /// [`crate::lyrics::shift_ms`].
    pub lyrics_shift_ms: i32,
    pub playing: bool,
    pub is_episode: bool,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub volume_percent: u8,
    pub device: Option<String>,
}

/// Who started a change of playback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// This app asked for it: a button, shortcut, media key, plugin or the DJ.
    Local,
    /// Anything else: another Spotify client, or Spotify's own servers.
    Remote,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    TrackChanged(Snapshot),
    PlaybackChanged {
        playing: bool,
        position_ms: u32,
        source: Source,
        this_device: bool,
    },
    Position {
        position_ms: u32,
        duration_ms: u32,
    },
    QueueChanged {
        count: usize,
    },
    LyricsLoaded {
        uri: String,
        synced: bool,
        instrumental: bool,
        lines: usize,
    },
    ThemeChanged {
        dark: bool,
    },
    WindowChanged(Window),
    /// The owner changed one of the plugin's settings.
    SettingChanged {
        key: String,
        value: Value,
    },
}

impl Event {
    pub fn name(&self) -> &'static str {
        match self {
            Self::TrackChanged(_) => "track_changed",
            Self::PlaybackChanged { .. } => "playback_changed",
            Self::Position { .. } => "position",
            Self::QueueChanged { .. } => "queue_changed",
            Self::LyricsLoaded { .. } => "lyrics_loaded",
            Self::ThemeChanged { .. } => "theme_changed",
            Self::WindowChanged(_) => "window_changed",
            Self::SettingChanged { .. } => "settings_changed",
        }
    }
}

/// Every event name `spotifast.on` accepts.
pub const EVENT_NAMES: &[&str] = &[
    "track_changed",
    "playback_changed",
    "position",
    "queue_changed",
    "lyrics_loaded",
    "theme_changed",
    "window_changed",
    "settings_changed",
];

/// What a plugin that starts now missed of the current state: the events it
/// would have got had it run since the player's last change.
pub fn replay(observed: &Observation) -> Vec<Event> {
    let mut events = Vec::new();
    if let Some(now) = &observed.now {
        events.push(Event::TrackChanged(now.clone()));
        if now.playing {
            events.push(Event::PlaybackChanged {
                playing: true,
                position_ms: now.position_ms,
                source: Source::Local,
                this_device: observed.provenance.on_this_device,
            });
        }
    }
    if let Some(lyrics) = &observed.lyrics {
        events.push(Event::LyricsLoaded {
            uri: lyrics.uri.clone(),
            synced: lyrics.synced,
            instrumental: lyrics.instrumental,
            lines: lyrics.lines.len(),
        });
    }
    events
}

/// How long after the app sent a playback command a change still counts as
/// its own doing: the answer comes back from the player or Spotify's servers.
const LOCAL_CONTROL_WINDOW: Duration = Duration::from_secs(7);

fn source_of(provenance: &Provenance, at: Instant) -> Source {
    match provenance.last_local_control {
        Some(sent) if at.saturating_duration_since(sent) <= LOCAL_CONTROL_WINDOW => Source::Local,
        _ => Source::Remote,
    }
}

/// Default spacing of `position` events, about four per second.
pub const DEFAULT_POSITION_INTERVAL: Duration = Duration::from_millis(250);
const MIN_POSITION_INTERVAL: Duration = Duration::from_millis(50);

/// Turns successive observations into events, once per tick for every player
/// the app can show. The first observation only sets the baseline for the
/// theme and window, since nothing changed yet.
#[derive(Debug)]
pub struct EventTracker {
    uri: Option<String>,
    playing: bool,
    position_interval: Duration,
    last_position: Option<Instant>,
    queue: Vec<String>,
    lyrics_uri: Option<String>,
    theme: Option<Theme>,
    window: Option<Window>,
}

impl Default for EventTracker {
    fn default() -> Self {
        Self {
            uri: None,
            playing: false,
            position_interval: DEFAULT_POSITION_INTERVAL,
            last_position: None,
            queue: Vec::new(),
            lyrics_uri: None,
            theme: None,
            window: None,
        }
    }
}

impl EventTracker {
    pub fn set_position_interval(&mut self, interval: Duration) {
        self.position_interval = interval.max(MIN_POSITION_INTERVAL);
    }

    pub fn update(&mut self, observed: &Observation, at: Instant) -> Vec<Event> {
        let mut events = self.update_playback(observed, at);
        self.update_queue(observed, &mut events);
        self.update_lyrics(observed.lyrics.as_ref(), &mut events);
        if let Some(previous) = self.theme.replace(observed.theme.clone())
            && previous != observed.theme
        {
            events.push(Event::ThemeChanged {
                dark: observed.theme.dark,
            });
        }
        if let Some(previous) = self.window.replace(observed.window)
            && previous != observed.window
        {
            events.push(Event::WindowChanged(observed.window));
        }
        events
    }

    fn update_playback(&mut self, observed: &Observation, at: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        let provenance = &observed.provenance;
        let source = source_of(provenance, at);
        let Some(now) = observed.now.as_ref() else {
            self.last_position = None;
            if std::mem::take(&mut self.playing) {
                events.push(Event::PlaybackChanged {
                    playing: false,
                    position_ms: 0,
                    source,
                    this_device: provenance.on_this_device,
                });
            }
            return events;
        };
        if self.uri.as_deref() != Some(now.uri.as_str()) {
            self.uri = Some(now.uri.clone());
            events.push(Event::TrackChanged(now.clone()));
        }
        if self.playing != now.playing {
            self.playing = now.playing;
            if !now.playing && source == Source::Remote {
                log::info!(
                    "playback paused from outside Spotifast: engine={} on_this_device={} \
                     device={} track={}",
                    provenance.engine,
                    provenance.on_this_device,
                    now.device.as_deref().unwrap_or("this computer"),
                    now.uri,
                );
            }
            events.push(Event::PlaybackChanged {
                playing: now.playing,
                position_ms: now.position_ms,
                source,
                this_device: provenance.on_this_device,
            });
        }
        if !now.playing {
            self.last_position = None;
        } else if self
            .last_position
            .is_none_or(|last| at.saturating_duration_since(last) >= self.position_interval)
        {
            self.last_position = Some(at);
            events.push(Event::Position {
                position_ms: now.position_ms,
                duration_ms: now.duration_ms,
            });
        }
        events
    }

    fn update_queue(&mut self, observed: &Observation, events: &mut Vec<Event>) {
        let unchanged = self.queue.len() == observed.queue.len()
            && self
                .queue
                .iter()
                .zip(&observed.queue)
                .all(|(known, item)| *known == item.uri);
        if !unchanged {
            self.queue = observed.queue.iter().map(|item| item.uri.clone()).collect();
            events.push(Event::QueueChanged {
                count: self.queue.len(),
            });
        }
    }

    fn update_lyrics(&mut self, lyrics: Option<&LyricsView>, events: &mut Vec<Event>) {
        let Some(lyrics) = lyrics else {
            self.lyrics_uri = None;
            return;
        };
        if self.lyrics_uri.as_deref() != Some(lyrics.uri.as_str()) {
            self.lyrics_uri = Some(lyrics.uri.clone());
            events.push(Event::LyricsLoaded {
                uri: lyrics.uri.clone(),
                synced: lyrics.synced,
                instrumental: lyrics.instrumental,
                lines: lyrics.lines.len(),
            });
        }
    }
}

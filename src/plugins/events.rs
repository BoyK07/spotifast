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
    pub playing: bool,
    pub is_episode: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    TrackChanged(Snapshot),
    PlaybackChanged { playing: bool, position_ms: u32 },
}

impl Event {
    pub fn name(&self) -> &'static str {
        match self {
            Self::TrackChanged(_) => "track_changed",
            Self::PlaybackChanged { .. } => "playback_changed",
        }
    }
}

/// Every event name `spotifast.on` accepts.
pub const EVENT_NAMES: &[&str] = &["track_changed", "playback_changed"];

/// Turns successive now-playing snapshots into events, once per tick for
/// every player the app can show.
#[derive(Debug, Default)]
pub struct EventTracker {
    uri: Option<String>,
    playing: bool,
}

impl EventTracker {
    pub fn update(&mut self, now: Option<&Snapshot>) -> Vec<Event> {
        let mut events = Vec::new();
        let Some(now) = now else {
            if std::mem::take(&mut self.playing) {
                events.push(Event::PlaybackChanged {
                    playing: false,
                    position_ms: 0,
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
            events.push(Event::PlaybackChanged {
                playing: now.playing,
                position_ms: now.position_ms,
            });
        }
        events
    }
}

//! A person's profile page: who they are, and what they share publicly.

use crate::api::models::{Artist, Image, Playlist, ProfileView, pick_image};
use crate::app::App;
use crate::i18n::{Locale, gettext, ngettext};
use crate::model::{Action, Loadable, Page};
use crate::theme;
use crate::util;

use super::collection::{Hero, HeroArt, HeroImages, hero, hero_images};
use super::widgets;

/// How many artists the own profile's shelves show at most.
const SHELF_ARTISTS: usize = 20;

/// Draws the profile of the user `id`, loading it when it is not there yet.
pub fn show(app: &mut App, ui: &mut egui::Ui, id: &str) {
    if !app.user_pages.contains_key(id) {
        app.ensure_loaded(Page::User(id.to_string()));
    }
    let Some(page) = app.user_pages.remove(id) else {
        return;
    };
    match &page.profile {
        Loadable::Loaded(profile) => loaded(app, ui, id, profile),
        Loadable::NotLoaded | Loadable::Loading => {
            preview_hero(app, ui, id);
            widgets::loading_row(ui, &app.palette, app.locale);
        }
        Loadable::Failed(error) => {
            preview_hero(app, ui, id);
            let error = error.clone();
            widgets::error_row(ui, app, &error, Some(Page::User(id.to_string())));
        }
    }
    app.user_pages.insert(id.to_string(), page);
}

/// What is known of the person before their page has loaded: the name and
/// picture seen elsewhere, a friend's row or a playlist's owner.
fn preview_hero(app: &mut App, ui: &mut egui::Ui, id: &str) {
    let name = known_name(app, id);
    let picture = known_image(app, id);
    let Some(name) = name else {
        ui.add_space(40.0);
        return;
    };
    let images = HeroImages {
        image: picture.as_deref(),
        enlarged: None,
        previous: None,
        thumbnail: None,
        align_thumbnail: false,
    };
    let kind = gettext(app.locale, "Profile");
    hero(
        app,
        ui,
        Hero {
            images,
            liked: false,
            kind,
            title: &name,
            description: None,
            byline: Vec::new(),
            byline_tooltip: None,
            avatar: None,
            round: true,
        },
    );
}

fn known_name(app: &App, id: &str) -> Option<String> {
    app.user
        .as_ref()
        .filter(|user| user.id == id)
        .map(|user| user.name().to_string())
        .or_else(|| app.user_names.get(id).cloned().flatten())
}

fn known_image(app: &App, id: &str) -> Option<String> {
    app.user
        .as_ref()
        .filter(|user| user.id == id)
        .and_then(|user| pick_image(&user.images, app.art_px(212.0)).map(str::to_string))
        .or_else(|| app.user_images.get(id).cloned().flatten())
}

fn loaded(app: &mut App, ui: &mut egui::Ui, id: &str, profile: &ProfileView) {
    let palette = app.palette;
    let locale = app.locale;
    let own = app.user_id() == Some(id);
    let name = if profile.name.is_none() {
        known_name(app, id).unwrap_or_else(|| profile.name().to_string())
    } else {
        profile.name().to_string()
    };
    let own_images: Vec<Image> = if profile.images.is_empty() && own {
        app.user
            .as_ref()
            .map(|user| user.images.clone())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let images = hero_images(
        if own_images.is_empty() {
            &profile.images
        } else {
            &own_images
        },
        None,
        false,
        HeroArt::of(app),
    );
    // Followed artists stand in for the count when Spotify gave none.
    let following = profile.following.or_else(|| {
        (own && app.library.artists.complete).then_some(app.library.artists.items.len() as u64)
    });
    let byline = profile_byline(locale, profile, following);
    let kind = gettext(locale, "Profile");
    hero(
        app,
        ui,
        Hero {
            images,
            liked: false,
            kind,
            title: &name,
            description: None,
            byline,
            byline_tooltip: None,
            avatar: None,
            round: true,
        },
    );
    ui.add_space(8.0);
    if profile.playlists.is_empty() {
        theme::section_title(ui, &palette, &gettext(locale, "Public playlists"));
        ui.add_space(4.0);
        theme::subtle(
            ui,
            &palette,
            &gettext(locale, "No public playlists to show."),
        );
        ui.add_space(12.0);
    } else {
        widgets::shelf(
            ui,
            &palette,
            "profile-playlists",
            &gettext(locale, "Public playlists"),
            |ui| {
                for playlist in &profile.playlists {
                    playlist_card(app, ui, playlist);
                }
            },
        );
    }
    if own {
        let top: Vec<Artist> = app
            .home
            .top_artists
            .get()
            .map(|artists| artists.iter().take(SHELF_ARTISTS).cloned().collect())
            .unwrap_or_default();
        artist_shelf(
            app,
            ui,
            "profile-top-artists",
            &gettext(locale, "Your top artists"),
            &top,
        );
        let followed: Vec<Artist> = app
            .library
            .artists
            .items
            .iter()
            .take(SHELF_ARTISTS)
            .cloned()
            .collect();
        artist_shelf(
            app,
            ui,
            "profile-following",
            &gettext(locale, "Following"),
            &followed,
        );
    } else {
        artist_shelf(
            app,
            ui,
            "profile-artists",
            &gettext(locale, "Recently played artists"),
            &profile.artists,
        );
    }
}

/// Public playlists, followers and following, as Spotify's profile counts them.
fn profile_byline(
    locale: Locale,
    profile: &ProfileView,
    following: Option<u64>,
) -> Vec<(String, Option<Page>)> {
    let clamp = |count: u64| u32::try_from(count).unwrap_or(u32::MAX);
    let mut byline = Vec::new();
    if let Some(total) = profile.playlists_total.filter(|total| *total > 0) {
        byline.push(
            ngettext(locale, "{count} playlist", "{count} playlists", total)
                .replace("{count}", &util::format_count(u64::from(total))),
        );
    }
    if let Some(followers) = profile.followers {
        byline.push(
            ngettext(
                locale,
                // Translators: {count} is the number of people who follow an artist.
                "{count} follower",
                "{count} followers",
                clamp(followers),
            )
            .replace("{count}", &util::format_count(followers)),
        );
    }
    if let Some(following) = following {
        byline.push(
            gettext(locale, "{count} following").replace("{count}", &util::format_count(following)),
        );
    }
    byline.into_iter().map(|text| (text, None)).collect()
}

fn playlist_card(app: &mut App, ui: &mut egui::Ui, playlist: &Playlist) {
    let palette = app.palette;
    let context_here = app.playing_context_uri().as_deref() == Some(playlist.uri.as_str());
    let playing_here = context_here && app.believed_playing();
    let card_art = app.art_px(widgets::CARD_ART);
    let card = widgets::card(
        ui,
        app,
        pick_image(&playlist.images, card_art),
        &playlist.name,
        &gettext(app.locale, "Playlist"),
        widgets::CardCover::square(playing_here),
    );
    if card.play {
        if context_here {
            app.actions.push(Action::TogglePlay);
        } else {
            app.actions.push(Action::PlayContext {
                uri: playlist.uri.clone(),
                offset_uri: None,
                offset_index: None,
            });
        }
    }
    if card.clicked {
        app.actions
            .push(Action::Open(Page::Playlist(playlist.id.clone())));
    }
    egui::Popup::context_menu(&card.response)
        .id(ui.make_persistent_id(("profile-playlist-menu", &playlist.uri)))
        .frame(widgets::menu_frame(&palette))
        .show(|ui| {
            widgets::context_menu_items(ui, app, &playlist.uri, &playlist.name, None);
        });
}

fn artist_shelf(app: &mut App, ui: &mut egui::Ui, id: &str, title: &str, artists: &[Artist]) {
    if artists.is_empty() {
        return;
    }
    let palette = app.palette;
    widgets::shelf(ui, &palette, id, title, |ui| {
        for artist in artists.iter().take(SHELF_ARTISTS) {
            let context_here = app.playing_context_uri().as_deref() == Some(artist.uri.as_str());
            let playing_here = context_here && app.believed_playing();
            let card_art = app.art_px(widgets::CARD_ART);
            let card = widgets::card(
                ui,
                app,
                pick_image(&artist.images, card_art),
                &artist.name,
                &gettext(app.locale, "Artist"),
                widgets::CardCover::portrait(playing_here),
            );
            if card.play {
                if context_here {
                    app.actions.push(Action::TogglePlay);
                } else {
                    app.actions.push(Action::PlayContext {
                        uri: artist.uri.clone(),
                        offset_uri: None,
                        offset_index: None,
                    });
                }
            }
            if card.clicked {
                app.actions
                    .push(Action::Open(Page::Artist(artist.id.clone())));
            }
            egui::Popup::context_menu(&card.response)
                .id(ui.make_persistent_id((("profile-artist-menu", id), &artist.uri)))
                .frame(widgets::menu_frame(&palette))
                .show(|ui| {
                    widgets::context_menu_items(ui, app, &artist.uri, &artist.name, None);
                });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(followers: Option<u64>, playlists: Option<u32>) -> ProfileView {
        ProfileView {
            id: "carmine".into(),
            followers,
            playlists_total: playlists,
            ..ProfileView::default()
        }
    }

    #[test]
    fn the_byline_counts_playlists_followers_and_following() {
        let byline = profile_byline(Locale::English, &profile(Some(1), Some(12)), Some(30));
        let texts: Vec<&str> = byline.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(texts, ["12 playlists", "1 follower", "30 following"]);
    }

    #[test]
    fn the_byline_leaves_out_what_spotify_did_not_say() {
        let byline = profile_byline(Locale::English, &profile(None, Some(0)), None);
        assert!(byline.is_empty());
    }
}

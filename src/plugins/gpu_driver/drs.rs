//! What to change in NVIDIA's driver profiles and how to put it back, apart
//! from the NVAPI calls that carry it out, so it can be tested without a
//! driver.

#![cfg_attr(not(windows), allow(dead_code))]

use super::{Applied, Undo};

pub const NATIVE: u32 = 0;
pub const PROFILE_NAME: &str = "Spotifast";

/// The present method as a profile shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Present {
    pub value: u32,
    /// The profile sets it itself: not inherited from the global profile and
    /// not a value NVIDIA predefined.
    pub own: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileInfo {
    pub name: String,
    pub apps: u32,
    pub settings: u32,
}

/// One session on the driver's profiles.
pub trait Profiles {
    type Profile: Copy + PartialEq;

    fn profile_of(&self, exe: &str) -> Result<Option<Self::Profile>, String>;
    fn find_profile(&self, name: &str) -> Result<Option<Self::Profile>, String>;
    fn info(&self, profile: Self::Profile) -> Result<ProfileInfo, String>;
    fn present(&self, profile: Self::Profile) -> Result<Option<Present>, String>;
    fn set_present(&self, profile: Self::Profile, value: u32) -> Result<(), String>;
    /// Removes the profile's own value; one it does not set is no error.
    fn delete_present(&self, profile: Self::Profile) -> Result<(), String>;
    /// A new profile holding just `exe` and native present; returns its name.
    fn create_native_profile(&self, exe: &str) -> Result<String, String>;
    fn delete_profile(&self, profile: Self::Profile) -> Result<(), String>;
    fn save(&self) -> Result<(), String>;
}

pub fn native_present<P: Profiles>(profiles: &P, exe: &str) -> Result<Applied, String> {
    let Some(profile) = profiles.profile_of(exe)? else {
        let name = profiles.create_native_profile(exe)?;
        profiles.save()?;
        return Ok(Applied::Changed(Undo::DeleteProfile {
            exe: exe.to_owned(),
            profile: name,
        }));
    };
    let present = profiles.present(profile)?;
    if present.is_some_and(|present| present.value == NATIVE) {
        let ours = only_spotifast(profiles, profile)?.map(|name| Undo::DeleteProfile {
            exe: exe.to_owned(),
            profile: name,
        });
        return Ok(Applied::Active(ours));
    }
    profiles.set_present(profile, NATIVE)?;
    profiles.save()?;
    Ok(Applied::Changed(Undo::Value {
        exe: exe.to_owned(),
        value: present
            .filter(|present| present.own)
            .map(|present| present.value),
    }))
}

pub fn restore<P: Profiles>(profiles: &P, undo: &Undo) -> Result<(), String> {
    match undo {
        Undo::DeleteProfile { exe, profile: name } => {
            let Some(profile) = profiles.find_profile(name)? else {
                return Ok(());
            };
            // A profile of that name without the program in it is not the
            // one made for it.
            if profiles.profile_of(exe)? != Some(profile) {
                return Ok(());
            }
            if only_spotifast(profiles, profile)?.is_some() {
                profiles.delete_profile(profile)?;
            } else {
                profiles.delete_present(profile)?;
            }
        }
        Undo::Value { exe, value } => {
            if let Some(profile) = profiles.profile_of(exe)? {
                match value {
                    Some(value) => profiles.set_present(profile, *value)?,
                    None => profiles.delete_present(profile)?,
                }
            }
        }
    }
    profiles.save()
}

/// The name of `profile` when it holds nothing the owner added: a Spotifast
/// name, one program, and no setting but its own present method.
fn only_spotifast<P: Profiles>(
    profiles: &P,
    profile: P::Profile,
) -> Result<Option<String>, String> {
    let info = profiles.info(profile)?;
    let named = info.name == PROFILE_NAME
        || info
            .name
            .strip_prefix(PROFILE_NAME)
            .and_then(|rest| rest.strip_prefix(' '))
            .is_some_and(|number| number.parse::<u8>().is_ok());
    let settings = match info.settings {
        0 => true,
        1 => profiles
            .present(profile)?
            .is_some_and(|present| present.own),
        _ => false,
    };
    Ok((named && info.apps == 1 && settings).then_some(info.name))
}

//! The present method through NVAPI, the driver's own `nvapi64.dll`. The
//! library is loaded for each job and unloaded after it, so it holds no
//! memory between jobs.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

use super::drs::{self, NATIVE, PROFILE_NAME, Present, ProfileInfo, Profiles};
use super::{Applied, Driver, DriverError, Undo};

/// "Vulkan/OpenGL present method": 0 native, 1 layered on DXGI, 2 auto.
const PRESENT_METHOD: u32 = 0x20D6_90F8;

const INITIALIZE: u32 = 0x0150_e828;
const UNLOAD: u32 = 0xd22b_dd7e;
const CREATE_SESSION: u32 = 0x0694_d52e;
const DESTROY_SESSION: u32 = 0xdad9_cff8;
const LOAD_SETTINGS: u32 = 0x375d_bd6b;
const SAVE_SETTINGS: u32 = 0xfcbc_7e14;
const CREATE_PROFILE: u32 = 0xcc17_6068;
const DELETE_PROFILE: u32 = 0x1709_3206;
const FIND_PROFILE_BY_NAME: u32 = 0x7e4a_9a0b;
const CREATE_APPLICATION: u32 = 0x4347_a9de;
const FIND_APPLICATION_BY_NAME: u32 = 0xeee5_66b2;
const SET_SETTING: u32 = 0x577d_d202;
const GET_SETTING: u32 = 0x73bf_8338;
const DELETE_PROFILE_SETTING: u32 = 0xe4a2_6362;
const GET_PROFILE_INFO: u32 = 0x61cd_6fd6;

const OK: i32 = 0;
const NVIDIA_DEVICE_NOT_FOUND: i32 = -6;
const SETTING_NOT_FOUND: i32 = -160;
const PROFILE_NOT_FOUND: i32 = -163;
const PROFILE_NAME_IN_USE: i32 = -164;
const EXECUTABLE_NOT_FOUND: i32 = -166;

/// `NvAPI_UnicodeString`: 2048 UTF-16 units.
const STRING_BYTES: usize = 4096;
/// `NVDRS_SETTING_V1`: version, name, id at 4100, type at 4104, location at
/// 4108 (0: the profile itself), isCurrentPredefined at 4112, current value
/// at 8220.
const SETTING_BYTES: usize = 12320;
const SETTING_ID_AT: usize = 4100;
const SETTING_TYPE_AT: usize = 4104;
const SETTING_LOCATION_AT: usize = 4108;
const SETTING_PREDEFINED_AT: usize = 4112;
const SETTING_VALUE_AT: usize = 8220;
/// `NVDRS_APPLICATION_V1`: version, isPredefined, appName at 8.
const APPLICATION_BYTES: usize = 12296;
const APPLICATION_NAME_AT: usize = 8;
/// `NVDRS_PROFILE_V1`: version, profileName at 4, gpuSupport at 4100,
/// numOfApps at 4108, numOfSettings at 4112.
const PROFILE_BYTES: usize = 4116;
const PROFILE_NAME_AT: usize = 4;
const PROFILE_GPU_SUPPORT_AT: usize = 4100;
const PROFILE_APPS_AT: usize = 4108;
const PROFILE_SETTINGS_AT: usize = 4112;
const GEFORCE: u32 = 1;

type Handle = *mut c_void;
type Query = unsafe extern "C" fn(u32) -> *mut c_void;
type NoArgs = unsafe extern "C" fn() -> i32;
type OneHandle = unsafe extern "C" fn(Handle) -> i32;
type OutHandle = unsafe extern "C" fn(*mut Handle) -> i32;
type TwoHandles = unsafe extern "C" fn(Handle, Handle) -> i32;
type HandlesAndStruct = unsafe extern "C" fn(Handle, Handle, *mut u32) -> i32;
type FindApplication = unsafe extern "C" fn(Handle, *const u32, *mut Handle, *mut u32) -> i32;
type CreateProfile = unsafe extern "C" fn(Handle, *mut u32, *mut Handle) -> i32;
type FindProfile = unsafe extern "C" fn(Handle, *const u32, *mut Handle) -> i32;
type GetSetting = unsafe extern "C" fn(Handle, Handle, u32, *mut u32) -> i32;
type ProfileSetting = unsafe extern "C" fn(Handle, Handle, u32) -> i32;

/// A zeroed, 4-byte aligned NVAPI struct, written at byte offsets.
struct Block(Vec<u32>);

impl Block {
    fn new(bytes: usize) -> Self {
        Self(vec![0; bytes / 4])
    }

    /// A struct of `bytes` with its version field set (version 1).
    fn versioned(bytes: usize) -> Self {
        let mut block = Self::new(bytes);
        block.set(0, bytes as u32 | (1 << 16));
        block
    }

    fn set(&mut self, at: usize, value: u32) {
        self.0[at / 4] = value;
    }

    fn get(&self, at: usize) -> u32 {
        self.0[at / 4]
    }

    /// Writes `text` as UTF-16 at `at`, cut to fit a `NvAPI_UnicodeString`.
    fn set_text(&mut self, at: usize, text: &str) {
        for (index, unit) in text.encode_utf16().take(STRING_BYTES / 2 - 1).enumerate() {
            let byte = at + index * 2;
            let word = &mut self.0[byte / 4];
            let shift = (byte % 4) * 8;
            *word = (*word & !(0xffff << shift)) | (u32::from(unit) << shift);
        }
    }

    /// The UTF-16 string at `at`, up to its terminating zero.
    fn get_text(&self, at: usize) -> String {
        let units: Vec<u16> = (0..STRING_BYTES / 2)
            .map(|index| {
                let byte = at + index * 2;
                (self.0[byte / 4] >> ((byte % 4) * 8)) as u16
            })
            .take_while(|unit| *unit != 0)
            .collect();
        String::from_utf16_lossy(&units)
    }

    fn text(text: &str) -> Self {
        let mut block = Self::new(STRING_BYTES);
        block.set_text(0, text);
        block
    }

    fn ptr(&mut self) -> *mut u32 {
        self.0.as_mut_ptr()
    }
}

fn check(status: i32, what: &str) -> Result<(), String> {
    match status {
        OK => Ok(()),
        NVIDIA_DEVICE_NOT_FOUND => Err("no NVIDIA graphics card".to_owned()),
        status => Err(format!("NVIDIA driver: {what} failed (status {status})")),
    }
}

/// `nvapi64.dll` loaded and initialized, with one settings session.
struct Session {
    library: *mut c_void,
    query: Query,
    initialized: bool,
    session: Handle,
}

impl Session {
    /// Fails with [`DriverError::Missing`] when there is no NVIDIA driver or
    /// graphics card.
    fn open() -> Result<Self, DriverError> {
        let name: Vec<u16> = "nvapi64.dll\0".encode_utf16().collect();
        // SAFETY: `name` is a null-terminated UTF-16 string that outlives the call.
        let library = unsafe { LoadLibraryW(name.as_ptr()) };
        if library.is_null() {
            return Err(DriverError::Missing("no NVIDIA driver".to_owned()));
        }
        // SAFETY: `library` is loaded and the name is a null-terminated C string.
        let query = unsafe { GetProcAddress(library, c"nvapi_QueryInterface".as_ptr().cast()) };
        let Some(query) = query else {
            // SAFETY: `library` came from LoadLibraryW above.
            unsafe { FreeLibrary(library) };
            return Err(DriverError::Missing(
                "the NVIDIA driver has no NVAPI".to_owned(),
            ));
        };
        // SAFETY: nvapi_QueryInterface takes an interface id and returns a
        // function pointer, or null when the driver lacks that function.
        let query: Query = unsafe { std::mem::transmute(query) };
        let mut session = Self {
            library,
            query,
            initialized: false,
            session: std::ptr::null_mut(),
        };
        // SAFETY: NvAPI_Initialize takes no arguments.
        let initialize = unsafe { session.function::<NoArgs>(INITIALIZE) };
        // SAFETY: as above.
        match initialize.map(|initialize| unsafe { initialize() }) {
            Ok(NVIDIA_DEVICE_NOT_FOUND) => {
                return Err(DriverError::Missing("no NVIDIA graphics card".to_owned()));
            }
            Ok(status) => check(status, "Initialize").map_err(DriverError::Failed)?,
            Err(error) => return Err(DriverError::Missing(error)),
        }
        session.initialized = true;
        session.load().map_err(DriverError::Failed)?;
        Ok(session)
    }

    fn load(&mut self) -> Result<(), String> {
        let mut handle = std::ptr::null_mut();
        // SAFETY: CreateSession writes one handle to the pointer it gets.
        check(
            unsafe { self.function::<OutHandle>(CREATE_SESSION)?(&raw mut handle) },
            "CreateSession",
        )?;
        self.session = handle;
        // SAFETY: the session handle is valid until DestroySession.
        check(
            unsafe { self.function::<OneHandle>(LOAD_SETTINGS)?(self.session) },
            "LoadSettings",
        )
    }

    /// The driver function with interface id `id`, as type `F`.
    ///
    /// # Safety
    /// `F` must be an `extern "C"` function pointer type that matches the
    /// signature NVAPI documents for `id`.
    unsafe fn function<F: Copy>(&self, id: u32) -> Result<F, String> {
        // SAFETY: the query function takes any id and returns null for an
        // unknown one.
        let pointer = unsafe { (self.query)(id) };
        if pointer.is_null() {
            return Err(format!("the NVIDIA driver lacks function {id:#010x}"));
        }
        debug_assert_eq!(size_of::<F>(), size_of::<*mut c_void>());
        // SAFETY: the caller names the right signature; function pointers
        // and data pointers have the same size on Windows.
        Ok(unsafe { std::mem::transmute_copy::<*mut c_void, F>(&pointer) })
    }

    /// The profile `exe` belongs to, if any.
    fn profile_of(&self, exe: &str) -> Result<Option<Handle>, String> {
        let name = Block::text(exe);
        let mut application = Block::versioned(APPLICATION_BYTES);
        let mut profile = std::ptr::null_mut();
        // SAFETY: both blocks have the sizes NVAPI expects and outlive the call.
        let status = unsafe {
            self.function::<FindApplication>(FIND_APPLICATION_BY_NAME)?(
                self.session,
                name.0.as_ptr(),
                &raw mut profile,
                application.ptr(),
            )
        };
        match status {
            EXECUTABLE_NOT_FOUND | PROFILE_NOT_FOUND => Ok(None),
            status => check(status, "FindApplicationByName").map(|()| Some(profile)),
        }
    }

    fn find_profile(&self, name: &str) -> Result<Option<Handle>, String> {
        let name = Block::text(name);
        let mut profile = std::ptr::null_mut();
        // SAFETY: the name block is an NvAPI_UnicodeString.
        let status = unsafe {
            self.function::<FindProfile>(FIND_PROFILE_BY_NAME)?(
                self.session,
                name.0.as_ptr(),
                &raw mut profile,
            )
        };
        match status {
            PROFILE_NOT_FOUND => Ok(None),
            status => check(status, "FindProfileByName").map(|()| Some(profile)),
        }
    }

    /// The present method in effect for `profile`, if any.
    fn get(&self, profile: Handle) -> Result<Option<Present>, String> {
        let mut setting = Block::versioned(SETTING_BYTES);
        // SAFETY: the block is an NVDRS_SETTING_V1.
        let status = unsafe {
            self.function::<GetSetting>(GET_SETTING)?(
                self.session,
                profile,
                PRESENT_METHOD,
                setting.ptr(),
            )
        };
        match status {
            SETTING_NOT_FOUND => Ok(None),
            status => check(status, "GetSetting").map(|()| {
                Some(Present {
                    value: setting.get(SETTING_VALUE_AT),
                    own: setting.get(SETTING_LOCATION_AT) == 0
                        && setting.get(SETTING_PREDEFINED_AT) == 0,
                })
            }),
        }
    }

    fn set(&self, profile: Handle, value: u32) -> Result<(), String> {
        let mut setting = Block::versioned(SETTING_BYTES);
        setting.set(SETTING_ID_AT, PRESENT_METHOD);
        setting.set(SETTING_TYPE_AT, 0);
        setting.set(SETTING_VALUE_AT, value);
        // SAFETY: the block is an NVDRS_SETTING_V1 holding a DWORD value.
        let status = unsafe {
            self.function::<HandlesAndStruct>(SET_SETTING)?(self.session, profile, setting.ptr())
        };
        check(status, "SetSetting")
    }

    fn delete_setting(&self, profile: Handle) -> Result<(), String> {
        // SAFETY: plain handles and an id.
        let status = unsafe {
            self.function::<ProfileSetting>(DELETE_PROFILE_SETTING)?(
                self.session,
                profile,
                PRESENT_METHOD,
            )
        };
        match status {
            SETTING_NOT_FOUND => Ok(()),
            status => check(status, "DeleteProfileSetting"),
        }
    }

    /// A new GeForce profile named `Spotifast`, or `Spotifast 2` and so on
    /// when the name is taken.
    fn create_profile(&self) -> Result<(Handle, String), String> {
        for number in 1..=9 {
            let name = match number {
                1 => PROFILE_NAME.to_owned(),
                number => format!("{PROFILE_NAME} {number}"),
            };
            let mut info = Block::versioned(PROFILE_BYTES);
            info.set_text(PROFILE_NAME_AT, &name);
            info.set(PROFILE_GPU_SUPPORT_AT, GEFORCE);
            let mut profile = std::ptr::null_mut();
            // SAFETY: the block is an NVDRS_PROFILE_V1.
            let status = unsafe {
                self.function::<CreateProfile>(CREATE_PROFILE)?(
                    self.session,
                    info.ptr(),
                    &raw mut profile,
                )
            };
            if status != PROFILE_NAME_IN_USE {
                return check(status, "CreateProfile").map(|()| (profile, name));
            }
        }
        Err("NVIDIA driver: every Spotifast profile name is taken".to_owned())
    }

    fn add_application(&self, profile: Handle, exe: &str) -> Result<(), String> {
        let mut application = Block::versioned(APPLICATION_BYTES);
        application.set_text(APPLICATION_NAME_AT, exe);
        // SAFETY: the block is an NVDRS_APPLICATION_V1.
        let status = unsafe {
            self.function::<HandlesAndStruct>(CREATE_APPLICATION)?(
                self.session,
                profile,
                application.ptr(),
            )
        };
        check(status, "CreateApplication")
    }

    fn delete_profile(&self, profile: Handle) -> Result<(), String> {
        // SAFETY: plain handles.
        let status = unsafe { self.function::<TwoHandles>(DELETE_PROFILE)?(self.session, profile) };
        check(status, "DeleteProfile")
    }

    fn info(&self, profile: Handle) -> Result<ProfileInfo, String> {
        let mut info = Block::versioned(PROFILE_BYTES);
        // SAFETY: the block is an NVDRS_PROFILE_V1.
        let status = unsafe {
            self.function::<HandlesAndStruct>(GET_PROFILE_INFO)?(self.session, profile, info.ptr())
        };
        check(status, "GetProfileInfo")?;
        Ok(ProfileInfo {
            name: info.get_text(PROFILE_NAME_AT),
            apps: info.get(PROFILE_APPS_AT),
            settings: info.get(PROFILE_SETTINGS_AT),
        })
    }

    fn save(&self) -> Result<(), String> {
        // SAFETY: the session handle is valid.
        let status = unsafe { self.function::<OneHandle>(SAVE_SETTINGS)?(self.session) };
        check(status, "SaveSettings")
    }

    /// Native present in a new profile for `exe`; a half-made profile is
    /// deleted again.
    fn create_native_profile(&self, exe: &str) -> Result<String, String> {
        let (profile, name) = self.create_profile()?;
        let made = self
            .add_application(profile, exe)
            .and_then(|()| self.set(profile, NATIVE));
        if let Err(error) = made {
            let _ = self.delete_profile(profile);
            return Err(error);
        }
        Ok(name)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: each call matches its NVAPI signature; the handles are the
        // ones opened above, and nothing uses the library after FreeLibrary.
        unsafe {
            if !self.session.is_null()
                && let Ok(destroy) = self.function::<OneHandle>(DESTROY_SESSION)
            {
                destroy(self.session);
            }
            if self.initialized
                && let Ok(unload) = self.function::<NoArgs>(UNLOAD)
            {
                unload();
            }
            FreeLibrary(self.library);
        }
    }
}

impl Profiles for Session {
    type Profile = Handle;

    fn profile_of(&self, exe: &str) -> Result<Option<Handle>, String> {
        Self::profile_of(self, exe)
    }

    fn find_profile(&self, name: &str) -> Result<Option<Handle>, String> {
        Self::find_profile(self, name)
    }

    fn info(&self, profile: Handle) -> Result<ProfileInfo, String> {
        Self::info(self, profile)
    }

    fn present(&self, profile: Handle) -> Result<Option<Present>, String> {
        self.get(profile)
    }

    fn set_present(&self, profile: Handle, value: u32) -> Result<(), String> {
        self.set(profile, value)
    }

    fn delete_present(&self, profile: Handle) -> Result<(), String> {
        self.delete_setting(profile)
    }

    fn create_native_profile(&self, exe: &str) -> Result<String, String> {
        Self::create_native_profile(self, exe)
    }

    fn delete_profile(&self, profile: Handle) -> Result<(), String> {
        Self::delete_profile(self, profile)
    }

    fn save(&self) -> Result<(), String> {
        Self::save(self)
    }
}

pub struct Nvapi;

impl Driver for Nvapi {
    fn native_present(&self, exe: &str) -> Result<Applied, DriverError> {
        drs::native_present(&Session::open()?, exe).map_err(DriverError::Failed)
    }

    fn restore(&self, undo: &Undo) -> Result<(), DriverError> {
        drs::restore(&Session::open()?, undo).map_err(DriverError::Failed)
    }
}

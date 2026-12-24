//! Every call the Windows backend makes into Windows: COM and its apartments, the MMDevice API, the
//! audio clients, the endpoint volume, MMCSS, events, the default-device policy and the process
//! list — each behind a safe wrapper, so that nothing outside this file is `unsafe`.
//!
//! This is the one module of the crate besides `aec` that may use `unsafe`
//! (`#[allow(unsafe_code)]` where it is declared; `lib.rs` says why the crate denies rather than
//! forbids it). Every block says why it is sound. Most are the `windows` crate's own wrappers,
//! which are `unsafe` because a COM call is: the object must be alive, the pointers handed over
//! valid for the call. The objects here are owned by the wrappers that call them, so they are alive
//! for every call, and the pointers are locals or buffers WASAPI itself handed out.
//!
//! # IPolicyConfig
//!
//! The one undocumented interface, the system's default-device policy, is declared in the crate
//! `crossfx-policy` since the driver helper links it too without this engine (driver design rev 3
//! §3.2 item 5); that crate's docs give the class, the interface and the vtable, checked against
//! three public declarations. This module wraps it under its own roles ([`PolicyConfig`]) and is
//! still where the engine calls it from: `SetDefaultEndpoint`, and `GetMixFormat` in the live
//! check that the class and the layout are right (`live`), which reads an endpoint's mix format
//! through the interface and holds it to what `IAudioClient::GetMixFormat` says.

// The configuration manager's and the registry's reads for the FxSound driver's identification
// and provenance (the driver design §4.2, §4.3): `unsafe` for the same reason as the COM calls
// here, and so in this module too.
pub(crate) mod cfgmgr;
pub(crate) mod effects;
pub(crate) mod install;
// The console rule's session reads and the hand-over mutex (the driver design §4.7, K7).
pub(crate) mod session;

use std::time::Duration;

use crossbeam_channel::Sender;
use crossfx_core::DeviceDirection;
use crossfx_core::silent_output::Levels;
use windows::Win32::Devices::FunctionDiscovery::{
    PKEY_Device_ContainerId, PKEY_Device_DeviceDesc, PKEY_Device_EnumeratorName,
    PKEY_Device_FriendlyName, PKEY_DeviceInterface_FriendlyName,
};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HWND, LPARAM, PROPERTYKEY, RPC_E_CHANGED_MODE, S_OK, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
    IAudioMeterInformation,
};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SESSIONFLAGS_DISPLAY_HIDE,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDCLNT_STREAMOPTIONS_RAW,
    AUDIO_VOLUME_NOTIFICATION_DATA, AudioCategory_Other, AudioClientProperties,
    AudioSessionDisconnectReason, AudioSessionState, AudioSessionStateActive,
    AudioSessionStateExpired, AudioSessionStateInactive, DEVICE_STATE, DEVICE_STATE_ACTIVE,
    EDataFlow, ENDPOINT_HARDWARE_SUPPORT_VOLUME, ERole, IAudioCaptureClient, IAudioClient,
    IAudioClient2, IAudioRenderClient, IAudioSessionControl, IAudioSessionControl2,
    IAudioSessionEvents, IAudioSessionEvents_Impl, IAudioSessionManager2,
    IAudioSessionNotification, IAudioSessionNotification_Impl, IAudioSystemEffectsPropertyStore,
    IChannelAudioVolume, IMMDevice, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, ISimpleAudioVolume, MMDeviceEnumerator,
    PKEY_AudioEndpoint_FormFactor, PKEY_AudioEndpoint_JackSubType, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE, eCapture, eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PropVariantToGUID, PropVariantToStringAlloc, PropVariantToUInt32,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoIncrementMTAUsage, CoInitializeEx,
    CoTaskMemAlloc, CoTaskMemFree, CoUninitialize, STGM_READ,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW,
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, SetEvent, WaitForMultipleObjects,
    WaitForSingleObject,
};
use windows::Win32::System::Variant::VT_CLSID;
use windows::Win32::System::Variant::{VT_BOOL, VT_EMPTY};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetForegroundWindow, GetWindowThreadProcessId,
};
use windows_core::{BOOL, GUID, HRESULT, Interface, PCWSTR, PWSTR};

use super::Event;
use super::defaults::{Defaults, Role};
use super::endpoints::Endpoint;
use super::format::{MixFormat, StreamFormat, WAVE_FORMAT_EXTENSIBLE};
use super::levelling::{EndpointLevel, LevelWrite};
use super::original::{self, Process};
use super::raw::{self, PropertyValue, RawRefusal, RawSupport};

/// `PKEY_Devices_AudioDevice_RawProcessingSupported` (`functiondiscoverykeys_devpkey.h`): whether
/// the endpoint can be captured RAW, a `VT_BOOL`. Written out here, as the header has it, rather
/// than taken from the `windows` crate, which files it under `Win32_Storage_EnhancedStorage`, a
/// feature nothing else needs.
const PKEY_RAW_PROCESSING_SUPPORTED: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x8943_b373_388c_4395_b557_bc6d_baff_afdb),
    pid: 2,
};

/// `ERROR_NOT_FOUND` as an `HRESULT`, what `IMMDeviceEnumerator::GetDevice` and
/// `GetDefaultAudioEndpoint` answer for an endpoint that is not there.
pub(crate) const E_NOTFOUND: HRESULT = HRESULT(0x8007_0490_u32 as i32);

/// The endpoints' property values are freed by `PROPVARIANT`'s own `Drop` (`Device::describe`), which the
/// `windows` crate has only with two of its features on: without it every listing would leak them.
const _: () = assert!(std::mem::needs_drop::<PROPVARIANT>());

/// A NUL-terminated UTF-16 copy of `text`, for a `PCWSTR` parameter.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Take a string COM allocated and handed over (`IMMDevice::GetId`, `PropVariantToStringAlloc`),
/// and free it.
fn take_string(text: PWSTR) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: `text` is a NUL-terminated string the callee allocated with `CoTaskMemAlloc` and
    // handed to us; it is read once here and freed once, after the read, and not used again.
    unsafe {
        let read = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.as_ptr().cast_const().cast()));
        read
    }
}

/// The data flow of a direction: render endpoints are outputs, capture endpoints inputs.
const fn flow(direction: DeviceDirection) -> EDataFlow {
    match direction {
        DeviceDirection::Output => eRender,
        DeviceDirection::Input => eCapture,
    }
}

const fn role(role: Role) -> ERole {
    match role {
        Role::Console => eConsole,
        Role::Multimedia => eMultimedia,
        Role::Communications => eCommunications,
    }
}

// ---------------------------------------------------------------------------------------------
// Threads: the apartment, MMCSS, events
// ---------------------------------------------------------------------------------------------

/// This thread's membership of the multithreaded apartment, for as long as the value lives. Every
/// thread of the backend joins it before it touches COM and leaves it last, after every object it
/// made: declared first, it is dropped last. Not `Send`: leaving the apartment is the business of
/// the thread that joined it.
pub(crate) struct Apartment(std::marker::PhantomData<*const ()>);

impl Apartment {
    /// Join the MTA. The MMDevice API and WASAPI work from any apartment, but the notification
    /// callbacks arrive on threads of the system's own, so nothing here may depend on a message
    /// loop, which an STA would need.
    ///
    /// # Errors
    /// The `HRESULT` of a thread that is in a single-threaded apartment already, or of COM
    /// failing outright.
    #[allow(unsafe_code)]
    pub(crate) fn join() -> windows_core::Result<Self> {
        // SAFETY: no reserved pointer; called once per thread, by the thread that drops the value.
        let joined = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if joined == RPC_E_CHANGED_MODE {
            return Err(joined.into());
        }
        // `S_FALSE` — the thread was in the MTA already — counts too, and needs its uninitialize.
        joined.ok().map(|()| Self(std::marker::PhantomData))
    }
}

impl Drop for Apartment {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: balances the successful `CoInitializeEx` of `join`, on the thread that called it
        // (the value is not `Send`), after the objects declared after it have been released.
        unsafe { CoUninitialize() };
    }
}

/// Keep the process's multithreaded apartment to its end, with or without a thread in it. The
/// `windows` crate keeps the factory of every WinRT class it was asked for; once the last thread left
/// the apartment, COM would unload the classes' DLLs under them.
///
/// # Errors
/// COM's, when it will not; asked again the next time.
#[allow(unsafe_code)]
pub(crate) fn keep_apartment() -> windows_core::Result<()> {
    static KEPT: std::sync::Mutex<bool> = std::sync::Mutex::new(false);
    let mut kept = KEPT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !*kept {
        // SAFETY: no pointers; the cookie is never given back.
        unsafe { CoIncrementMTAUsage() }?;
        *kept = true;
    }
    Ok(())
}

/// This thread registered with MMCSS as "Pro Audio" for as long as the value lives: the Windows
/// twin of what RTKit does for PipeWire's data thread (`docs/spec/12-audio-io.md` §23), and the
/// successor of the original's `THREAD_PRIORITY_TIME_CRITICAL` (`AudioPassthruPrivate.cpp:493`).
pub(crate) struct ProAudio(HANDLE);

impl ProAudio {
    /// Register the calling thread. `None`, and the stream runs at normal priority, when MMCSS
    /// will not have it (the service stopped, a policy) — a stream that may glitch under load is
    /// better than none.
    #[allow(unsafe_code)]
    pub(crate) fn join() -> Option<Self> {
        let task = wide("Pro Audio");
        let mut index = 0_u32;
        // SAFETY: `task` is a NUL-terminated string that outlives the call; `index` is a local.
        match unsafe { AvSetMmThreadCharacteristicsW(PCWSTR(task.as_ptr()), &raw mut index) } {
            Ok(handle) => Some(Self(handle)),
            Err(error) => {
                log::warn!("MMCSS would not take the audio thread: {error}");
                None
            }
        }
    }
}

impl Drop for ProAudio {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: the handle `AvSetMmThreadCharacteristicsW` gave this thread, reverted once, by
        // the thread it was given to (the value is a local of the thread that made it).
        if let Err(error) = unsafe { AvRevertMmThreadCharacteristics(self.0) } {
            log::debug!("MMCSS: {error}");
        }
    }
}

/// An auto-reset event: what WASAPI signals when a stream has a buffer ready, and what the control
/// thread signals to wake a stream thread out of its wait ([`Self::set`]).
#[derive(Debug)]
pub(crate) struct WaitEvent(HANDLE);

// SAFETY: an event handle is a kernel object's, valid in every thread of the process: waiting on
// it and setting it are thread-safe calls, and the handle is closed once, by `Drop`, when the last
// owner lets go of the value.
#[allow(unsafe_code)]
unsafe impl Send for WaitEvent {}
// SAFETY: as above; `&WaitEvent` only waits on the event or sets it.
#[allow(unsafe_code)]
unsafe impl Sync for WaitEvent {}

impl WaitEvent {
    #[allow(unsafe_code)]
    pub(crate) fn new() -> windows_core::Result<Self> {
        // SAFETY: default security, auto-reset, unsignalled, unnamed: no pointer is handed over.
        unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.map(Self)
    }

    /// Signal the event: a thread waiting on it wakes, or the next one to wait returns at once.
    #[allow(unsafe_code)]
    pub(crate) fn set(&self) {
        // SAFETY: the handle `CreateEventW` returned, alive until `Drop`.
        if let Err(error) = unsafe { SetEvent(self.0) } {
            log::debug!("setting an event: {error}");
        }
    }

    pub(crate) const fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for WaitEvent {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: the handle `CreateEventW` returned, closed once. An audio client it was handed
        // to (`SetEventHandle`) took a handle of its own to the event, which goes only when the
        // client is released — checked live: the process holds one handle more after the call,
        // and still holds it once this one is closed — so closing this one, before or after the
        // client is released, takes nothing from a client that signals the event. The streams
        // release their client first all the same, by the order of their fields and of the open
        // functions' locals: tidiness, not what makes this sound.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// What a wait for several events ended with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Woken {
    /// One of them was signalled.
    Signalled,
    /// None was, in time.
    TimedOut,
    /// The wait itself failed.
    Failed,
}

/// Wait up to `timeout` for any of `events`. With none, a plain sleep.
pub(crate) fn wait_any(events: &[&WaitEvent], timeout: Duration) -> Woken {
    match wait_any_of(events, timeout) {
        WaitAny::Event(_) => Woken::Signalled,
        WaitAny::TimedOut => Woken::TimedOut,
        WaitAny::Failed => Woken::Failed,
    }
}

/// Which event woke a wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitAny {
    /// The index of the signalled event.
    Event(usize),
    TimedOut,
    Failed,
}

/// Wait up to `timeout` for any of `events`, saying which one was signalled. With none, a plain
/// sleep returns `TimedOut`.
#[allow(unsafe_code)]
pub(crate) fn wait_any_of(events: &[&WaitEvent], timeout: Duration) -> WaitAny {
    let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
    if events.is_empty() {
        std::thread::sleep(timeout);
        return WaitAny::TimedOut;
    }
    let mut handles = [HANDLE::default(); 64];
    let count = events.len().min(handles.len());
    for (slot, event) in handles.iter_mut().zip(events) {
        *slot = event.0;
    }
    // SAFETY: every handle is an event's, alive for the wait: the caller holds each `WaitEvent`
    // borrowed for it, and a `WaitEvent` closes its handle only when it is dropped.
    let woken = unsafe { WaitForMultipleObjects(&handles[..count], false, millis) };
    if woken == WAIT_TIMEOUT {
        WaitAny::TimedOut
    } else if let Some(index) = woken
        .0
        .checked_sub(WAIT_OBJECT_0.0)
        .filter(|&index| (index as usize) < count)
    {
        WaitAny::Event(index as usize)
    } else {
        WaitAny::Failed
    }
}

// ---------------------------------------------------------------------------------------------
// The MMDevice API
// ---------------------------------------------------------------------------------------------

/// Value `name` of `HKLM\<key>` in the 64-bit view, as the registry helper reads it (used by the
/// APO probe, `super::apo`, for read-only facts).
pub(crate) fn registry_value(key: &str, name: &str) -> Option<crossfx_core::fxvad::RegValue> {
    install::value(key, name)
}

/// The `HKLM` key where Windows keeps every audio endpoint (`...\MMDevices\Audio`).
pub(crate) fn endpoints_key() -> &'static str {
    install::ENDPOINTS_KEY
}

/// The endpoint enumerator, and the place notifications are registered with.
pub(crate) struct Enumerator(IMMDeviceEnumerator);

impl Enumerator {
    /// # Errors
    /// When the MMDevice API cannot be reached: no audio service, or COM not joined.
    #[allow(unsafe_code)]
    pub(crate) fn new() -> windows_core::Result<Self> {
        // SAFETY: a documented class, no aggregation; the calling thread is in the MTA.
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map(Self)
    }

    /// Every active endpoint of `direction`, each read from its property store. An endpoint whose
    /// store cannot be read is left out — it is going, or never finished arriving — rather than
    /// failing the list.
    ///
    /// # Errors
    /// When the enumeration itself fails.
    #[allow(unsafe_code)]
    pub(crate) fn endpoints(
        &self,
        direction: DeviceDirection,
    ) -> windows_core::Result<Vec<Endpoint>> {
        // SAFETY: the enumerator is alive (owned by `self`); the collection it returns is owned
        // by this frame.
        let collection = unsafe {
            self.0
                .EnumAudioEndpoints(flow(direction), DEVICE_STATE_ACTIVE)
        }?;
        // SAFETY: as above.
        let count = unsafe { collection.GetCount() }?;
        let mut endpoints = Vec::with_capacity(count as usize);
        for index in 0..count {
            // SAFETY: `index` is below the count the same collection reported.
            let Ok(device) = (unsafe { collection.Item(index) }) else {
                continue;
            };
            match Device(device).describe(direction) {
                Ok(endpoint) => endpoints.push(endpoint),
                Err(error) => {
                    log::debug!("skipping an endpoint whose store cannot be read: {error}")
                }
            }
        }
        super::cable_names::recognise(&mut endpoints);
        Ok(endpoints)
    }

    /// Every active endpoint ID of `direction` without reading its property store: for the
    /// PC-sound capture scan, which must see every active capture endpoint and fail closed when
    /// one cannot be listed or identified.
    ///
    /// # Errors
    /// When the endpoints cannot be enumerated at all.
    #[allow(unsafe_code)]
    pub(crate) fn active_ids(
        &self,
        direction: DeviceDirection,
    ) -> windows_core::Result<Vec<String>> {
        // SAFETY: the enumerator is alive; the collection and every device read from it are
        // owned by this frame.
        unsafe {
            let collection = self
                .0
                .EnumAudioEndpoints(flow(direction), DEVICE_STATE_ACTIVE)?;
            let count = collection.GetCount()?;
            let mut ids = Vec::with_capacity(count as usize);
            for index in 0..count {
                let device = collection.Item(index)?;
                ids.push(Device(device).id()?);
            }
            Ok(ids)
        }
    }

    /// The IDs of the endpoints of `direction` disabled in Sound settings
    /// (`DEVICE_STATE_DISABLED`): what tells a devnode whose endpoint the user disabled (the driver
    /// design §4.1, `disabled_endpoint`). Empty when they cannot be listed.
    #[allow(unsafe_code)]
    pub(crate) fn disabled_ids(&self, direction: DeviceDirection) -> Vec<String> {
        use windows::Win32::Media::Audio::DEVICE_STATE_DISABLED;
        // SAFETY: the enumerator is alive (owned by `self`); the collection it returns is owned
        // by this frame.
        let Ok(collection) = (unsafe {
            self.0
                .EnumAudioEndpoints(flow(direction), DEVICE_STATE_DISABLED)
        }) else {
            return Vec::new();
        };
        // SAFETY: as above.
        let count = unsafe { collection.GetCount() }.unwrap_or(0);
        (0..count)
            .filter_map(|index| {
                // SAFETY: `index` is below the count the same collection reported.
                let device = unsafe { collection.Item(index) }.ok()?;
                Device(device).id().ok()
            })
            .collect()
    }

    /// Every endpoint of `direction` Windows remembers, unplugged and disabled ones too, each
    /// with its state and what a microphone's "Listen to this device" says: for a person to read
    /// (`super::endpoint_list`). One that cannot be read is left out.
    ///
    /// # Errors
    /// When the enumeration itself fails.
    #[allow(unsafe_code)]
    pub(crate) fn every_endpoint(
        &self,
        direction: DeviceDirection,
    ) -> windows_core::Result<Vec<KnownEndpoint>> {
        use windows::Win32::Media::Audio::DEVICE_STATE;
        /// `DEVICE_STATEMASK_ALL`.
        const EVERY_STATE: DEVICE_STATE = DEVICE_STATE(0xf);

        // SAFETY: the enumerator is alive (owned by `self`); the collection it returns is owned
        // by this frame.
        let collection = unsafe { self.0.EnumAudioEndpoints(flow(direction), EVERY_STATE) }?;
        // SAFETY: as above.
        let count = unsafe { collection.GetCount() }?;
        Ok((0..count)
            .filter_map(|index| {
                // SAFETY: `index` is below the count the same collection reported.
                let device = unsafe { collection.Item(index) }.ok()?;
                // SAFETY: the device is alive, owned by this frame.
                let state = unsafe { device.GetState() }.ok()?.0;
                let device = Device(device);
                let mut endpoint = device.describe(direction).ok()?;
                super::cable_names::recognise(std::slice::from_mut(&mut endpoint));
                Some(KnownEndpoint {
                    endpoint,
                    state,
                    listens: device.listens(),
                })
            })
            .collect())
    }

    /// The default endpoint of `direction` for `role`, by ID; `None` when there is none.
    #[allow(unsafe_code)]
    pub(crate) fn default_id(&self, direction: DeviceDirection, role: Role) -> Option<String> {
        // SAFETY: the enumerator is alive; the device returned is owned by this frame.
        let device = unsafe {
            self.0
                .GetDefaultAudioEndpoint(flow(direction), self::role(role))
        }
        .ok()?;
        Device(device).id().ok()
    }

    /// Every role's default endpoint of `direction`.
    pub(crate) fn defaults(&self, direction: DeviceDirection) -> Defaults {
        let mut defaults = Defaults::default();
        for role in Role::ALL {
            defaults.set(role, self.default_id(direction, role));
        }
        defaults
    }

    /// The endpoint called `id`.
    ///
    /// # Errors
    /// [`E_NOTFOUND`] for an endpoint that is not there.
    #[allow(unsafe_code)]
    pub(crate) fn device(&self, id: &str) -> windows_core::Result<Device> {
        let id = wide(id);
        // SAFETY: `id` is NUL-terminated and outlives the call.
        unsafe { self.0.GetDevice(PCWSTR(id.as_ptr())) }.map(Device)
    }

    /// Have every change of the endpoints and of the defaults sent to `events` until the returned
    /// value is dropped.
    ///
    /// # Errors
    /// When the registration is refused.
    #[allow(unsafe_code)]
    pub(crate) fn watch(&self, events: Sender<Event>) -> windows_core::Result<Watch> {
        let client: IMMNotificationClient = Notifier { events }.into();
        // SAFETY: the enumerator and the client are alive; the enumerator keeps a reference to the
        // client until it is unregistered, which `Watch::drop` does before either is released.
        unsafe { self.0.RegisterEndpointNotificationCallback(&client) }?;
        Ok(Watch {
            enumerator: self.0.clone(),
            client,
        })
    }
}

/// A registration of [`Notifier`] with the enumerator; unregistered when dropped.
pub(crate) struct Watch {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

impl Drop for Watch {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: both are alive (owned by `self`), and this is the client registered in
        // `Enumerator::watch`. Once this returns no callback is running or will run.
        if let Err(error) = unsafe {
            self.enumerator
                .UnregisterEndpointNotificationCallback(&self.client)
        } {
            log::debug!("unregistering the endpoint notifications: {error}");
        }
    }
}

/// The notification client: every endpoint change and every default change, as an [`Event`] on
/// the control thread's channel.
///
/// Its methods run on threads of the system's, and must not block or call back into the
/// enumerator (the original's comments record the deadlocks that come of it): each one only sends,
/// on an unbounded channel, which never blocks. Endpoints that come and go are one event however
/// many of them there are — a USB headset is a dozen state changes (`sndDevicesDeviceCallbacks.cpp:225`)
/// — and the control thread reads the endpoints afresh once the burst is over. Property changes
/// are not listened to, as the original does not (`:271-309`): they arrive for every volume and
/// mute change.
#[windows_core::implement(IMMNotificationClient)]
struct Notifier {
    events: Sender<Event>,
}

impl IMMNotificationClient_Impl for Notifier_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows_core::Result<()> {
        let _ = self.events.send(Event::Devices);
        Ok(())
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows_core::Result<()> {
        let _ = self.events.send(Event::Devices);
        Ok(())
    }

    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows_core::Result<()> {
        let _ = self.events.send(Event::Devices);
        Ok(())
    }

    #[allow(unsafe_code)]
    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        id: &PCWSTR,
    ) -> windows_core::Result<()> {
        let direction = match flow {
            f if f == eRender => DeviceDirection::Output,
            f if f == eCapture => DeviceDirection::Input,
            _ => return Ok(()),
        };
        let role = match role {
            r if r == eConsole => Role::Console,
            r if r == eMultimedia => Role::Multimedia,
            r if r == eCommunications => Role::Communications,
            _ => return Ok(()),
        };
        let id = if id.is_null() {
            None
        } else {
            // SAFETY: a non-null `pwstrDefaultDeviceId` is a NUL-terminated string Windows keeps
            // alive for the duration of the call; it is copied here and not kept.
            unsafe { id.to_string() }.ok()
        };
        let _ = self.events.send(Event::DefaultChanged {
            direction,
            role,
            id,
        });
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows_core::Result<()> {
        Ok(())
    }
}

/// An endpoint Windows remembers ([`Enumerator::every_endpoint`]).
pub(crate) struct KnownEndpoint {
    pub(crate) endpoint: Endpoint,
    /// Its `DEVICE_STATE`.
    pub(crate) state: u32,
    /// "Listen to this device" is ticked: Windows plays this microphone to a playback device.
    pub(crate) listens: bool,
}

/// "Listen to this device" on a microphone's Listen tab: Windows' own key, in no header.
const PKEY_LISTEN: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows_core::GUID::from_u128(0x24dbb0fc_9311_4b3d_9cf0_18ff155639d4),
    pid: 1,
};

/// One endpoint.
pub(crate) struct Device(IMMDevice);

impl Device {
    /// Activate the endpoint's CAPX property store for the context `context` (rev 4 R4-D37/D38):
    /// `IMMDevice::Activate` with the activation `PROPVARIANT` `VT_CLSID` = context GUID. The
    /// activation parameters are allocated with `CoTaskMemAlloc` and released by the
    /// `PROPVARIANT`'s own `Drop` (`PropVariantClear`) after the call.
    #[allow(unsafe_code)]
    pub(crate) fn activate_system_effects_property_store(
        &self,
        context: GUID,
    ) -> windows_core::Result<IAudioSystemEffectsPropertyStore> {
        let mut pv = PROPVARIANT::default();
        // SAFETY: `CoTaskMemAlloc` allocates `size_of::<GUID>()` bytes; `pv` owns the pointer and
        // its `Drop` clears it with `PropVariantClear`. `self.0` is a live `IMMDevice` owned by
        // `self`, and `pv` outlives the `Activate` call.
        unsafe {
            let mem = CoTaskMemAlloc(size_of::<GUID>()).cast::<GUID>();
            if mem.is_null() {
                return Err(windows_core::Error::from_hresult(
                    windows::Win32::Foundation::E_OUTOFMEMORY,
                ));
            }
            mem.write(context);
            (*pv.Anonymous.Anonymous).vt = VT_CLSID;
            (*pv.Anonymous.Anonymous).Anonymous.puuid = mem;
            self.0.Activate(CLSCTX_ALL, Some(&raw const pv))
        }
    }

    /// Whether "Listen to this device" is ticked for it; not where that cannot be read.
    #[allow(unsafe_code)]
    fn listens(&self) -> bool {
        use windows::Win32::System::Com::StructuredStorage::PropVariantToBoolean;
        // SAFETY: the device is alive; the store and the variant, which clears itself when dropped
        // (see `describe`), are owned by this frame.
        unsafe {
            self.0
                .OpenPropertyStore(STGM_READ)
                .and_then(|store| store.GetValue(&PKEY_LISTEN))
                .and_then(|value| PropVariantToBoolean(&raw const value))
        }
        .is_ok_and(|on| on.as_bool())
    }

    /// The endpoint ID (`IMMDevice::GetId`).
    #[allow(unsafe_code)]
    pub(crate) fn id(&self) -> windows_core::Result<String> {
        // SAFETY: the device is alive; the string is ours to free, which `take_string` does.
        unsafe { self.0.GetId() }.map(take_string)
    }

    /// The endpoint as [`Endpoint`] describes it: its ID and what its property store says.
    #[allow(unsafe_code)]
    fn describe(&self, direction: DeviceDirection) -> windows_core::Result<Endpoint> {
        let id = self.id()?;
        // SAFETY: the device is alive; the store is owned by this frame.
        let store = unsafe { self.0.OpenPropertyStore(STGM_READ) }?;
        // The `PROPVARIANT` the store returns owns what it holds and clears itself when dropped
        // (the `windows` crate's own `Drop`, which calls `PropVariantClear`): each one below is
        // read through a pointer that does not outlive it, and cleared once, by that `Drop`.
        let read = |key: &PROPERTYKEY| -> Option<PROPVARIANT> {
            // SAFETY: the store is alive and `key` is a static key; the variant returned is ours.
            unsafe { store.GetValue(key) }.ok()
        };
        let text = |key: &PROPERTYKEY| -> String {
            read(key)
                .and_then(|value| {
                    // SAFETY: `value` is a live variant; the string allocated is ours to free,
                    // which `take_string` does. An empty variant reads as an error, and as "".
                    unsafe { PropVariantToStringAlloc(&raw const value) }.ok()
                })
                .map(take_string)
                .unwrap_or_default()
        };
        let form_factor = read(&PKEY_AudioEndpoint_FormFactor).and_then(|value| {
            // SAFETY: `value` is a live variant, read and not kept.
            unsafe { PropVariantToUInt32(&raw const value) }.ok()
        });
        let container = read(&PKEY_Device_ContainerId).and_then(|value| {
            // SAFETY: as above.
            unsafe { PropVariantToGUID(&raw const value) }
                .ok()
                .map(|guid| format!("{guid:?}"))
        });
        // The driver's devnode behind it, which the classifier decides on, service first.
        let parent = cfgmgr::parent_of(&id);
        Ok(Endpoint {
            id,
            direction,
            friendly_name: text(&PKEY_Device_FriendlyName),
            description: text(&PKEY_Device_DeviceDesc),
            interface_name: text(&PKEY_DeviceInterface_FriendlyName),
            name_was: None,
            adapter_was: None,
            enumerator: text(&PKEY_Device_EnumeratorName),
            container,
            form_factor,
            jack_subtype: text(&PKEY_AudioEndpoint_JackSubType),
            parent,
        })
    }

    /// A fresh, uninitialised audio client on the endpoint. WASAPI forbids initialising one
    /// twice, so every attempt at a stream takes a new one (`sndDevicesSetupDevices.cpp:425-431`).
    #[allow(unsafe_code)]
    fn client(&self) -> windows_core::Result<IAudioClient> {
        // SAFETY: the device is alive; no activation parameters.
        unsafe { self.0.Activate::<IAudioClient>(CLSCTX_ALL, None) }
    }

    /// The endpoint's shared-mode mix format, from a throw-away audio client
    /// (`sndDevicesGet.cpp:431-459`).
    ///
    /// # Errors
    /// When the endpoint will not give a client, or the client no format.
    pub(crate) fn mix_format(&self) -> windows_core::Result<MixFormat> {
        MixFormatPtr::of(&self.client()?).map(|format| format.read())
    }

    /// The endpoint's default shared-mode period (`IAudioClient::GetDevicePeriod` of a client
    /// that is never initialised, so nothing is opened on the device): twice it is the echo
    /// canceller's guess at how long what the far end's loopback carries takes to be heard
    /// (`super::far_end::delay_hint_ms`).
    ///
    /// # Errors
    /// When the endpoint will not give a client, or the client no period.
    #[allow(unsafe_code)]
    pub(crate) fn default_period(&self) -> windows_core::Result<Duration> {
        let mut period = 0_i64;
        // SAFETY: a fresh client, which `GetDevicePeriod` may be asked before `Initialize`;
        // `period` is a local.
        unsafe { self.client()?.GetDevicePeriod(Some(&raw mut period), None) }?;
        Ok(Duration::from_nanos(
            u64::try_from(period).unwrap_or(0).saturating_mul(100),
        ))
    }

    /// Shared-mode Initialize-only capture probe (§4.4): creates a fresh capture client in
    /// shared mode, shared flags, no RAW option, initializes it, never starts it and reads no
    /// sound. `AUDCLNT_E_DEVICE_IN_USE` means the endpoint is held in exclusive mode (an
    /// exclusive stream bypasses every APO and must never count as a negative load transition).
    #[allow(unsafe_code)]
    pub(crate) fn probe_shared_capture(&self) -> super::capture_apo::SharedCaptureProbe {
        use super::capture_apo::SharedCaptureProbe;
        let Ok(client) = self.client() else {
            return SharedCaptureProbe::Unavailable;
        };
        let Ok(mix) = MixFormatPtr::of(&client) else {
            return SharedCaptureProbe::Unavailable;
        };
        // SAFETY: fresh client, not initialised; `mix.0` points at its mix WAVEFORMATEX, owned by
        // `mix` and alive for the call; flags 0 = shared, eventless, no RAW option.
        match unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                0,
                CAPTURE_BUFFER_HNS,
                0,
                mix.0.cast_const(),
                None,
            )
        } {
            Ok(()) => SharedCaptureProbe::Shared,
            Err(error) if is_device_in_use(&error) => SharedCaptureProbe::Exclusive,
            Err(_) => SharedCaptureProbe::Unavailable,
        }
    }

    /// Open this microphone as an ordinary program would — shared, not RAW, so that Windows runs
    /// its effects on it — for a stream that is never read ([`super::capture_meters`]).
    ///
    /// # Errors
    /// When it cannot be opened: refused by the privacy setting, held in exclusive mode, gone.
    #[allow(unsafe_code)]
    pub(crate) fn open_unread_capture(&self) -> windows_core::Result<UnreadCapture> {
        let client = self.client()?;
        let mix = MixFormatPtr::of(&client)?;
        // SAFETY: fresh client, not initialised; `mix.0` points at its mix WAVEFORMATEX, owned by
        // `mix` and alive for the call; shared mode, eventless, no RAW option.
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                HIDDEN,
                CAPTURE_BUFFER_HNS,
                0,
                mix.0.cast_const(),
                None,
            )
        }?;
        Ok(UnreadCapture { client })
    }

    /// What the endpoint says of capturing it RAW, without Windows' own processing
    /// (`PKEY_Devices_AudioDevice_RawProcessingSupported` in its property store; `super::raw`).
    #[allow(unsafe_code)]
    pub(crate) fn raw_support(&self) -> RawSupport {
        // SAFETY: the device is alive; the store is owned by this frame and only read. The
        // variant returned owns what it holds and clears itself when dropped; its type tag is
        // read first, and its `boolVal` only when the tag says `VT_BOOL`.
        let value = unsafe {
            self.0
                .OpenPropertyStore(STGM_READ)
                .and_then(|store| store.GetValue(&PKEY_RAW_PROCESSING_SUPPORTED))
        };
        RawSupport::of(value.ok().map(|value| {
            // SAFETY: as above.
            let tag = unsafe { value.Anonymous.Anonymous.vt };
            if tag == VT_EMPTY {
                PropertyValue::Empty
            } else if tag == VT_BOOL {
                // SAFETY: a `VT_BOOL` variant holds a `VARIANT_BOOL`: 0 false, -1 true.
                PropertyValue::Bool(unsafe { value.Anonymous.Anonymous.Anonymous.boolVal }.0 != 0)
            } else {
                PropertyValue::Other
            }
        }))
    }

    /// The endpoint's volume as it stands — the slider's position, its level in decibels, the
    /// mute — and which of volume, mute and meter the device does itself
    /// (`ENDPOINT_HARDWARE_SUPPORT_*`). Read, and nothing registered: for the probe.
    ///
    /// # Errors
    /// When the endpoint has no volume control.
    #[allow(unsafe_code)]
    pub(crate) fn volume_levels(&self) -> windows_core::Result<(f32, f32, bool, u32)> {
        // SAFETY: the device is alive; the control is owned by this frame and only read.
        unsafe {
            let volume = self.0.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)?;
            Ok((
                volume.GetMasterVolumeLevelScalar()?,
                volume.GetMasterVolumeLevel()?,
                volume.GetMute()?.as_bool(),
                volume.QueryHardwareSupport()?,
            ))
        }
    }

    /// Set the endpoint's master volume scalar to `scalar`, with CrossFX's own event context
    /// ([`VOLUME_CONTEXT`]), so that the change notification it makes is known for CrossFX's. Only
    /// ever called on the FxSound endpoint by 18.3's rule (`super::level`).
    ///
    /// # Errors
    /// When the endpoint has no volume control, or refuses the level.
    #[allow(unsafe_code)]
    pub(crate) fn set_volume_scalar(&self, scalar: f32) -> windows_core::Result<()> {
        // SAFETY: the device is alive; the control is owned by this frame; the context GUID is a
        // constant that outlives the call.
        let context = VOLUME_CONTEXT;
        unsafe {
            let volume = self.0.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)?;
            volume.SetMasterVolumeLevelScalar(scalar.clamp(0.0, 1.0), &raw const context)
        }
    }

    /// The endpoint's volume in full. Read, and nothing registered.
    ///
    /// # Errors
    /// When the endpoint has no volume control, or will not say.
    #[allow(unsafe_code)]
    pub(crate) fn endpoint_level(&self) -> windows_core::Result<EndpointLevel> {
        // SAFETY: the device is alive; the control is owned by this frame and only read; the range
        // is written into three locals that outlive the call.
        unsafe {
            let volume = self.0.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)?;
            let (lowest, highest) = volume_range(&volume)?;
            Ok(EndpointLevel {
                muted: volume.GetMute()?.as_bool(),
                scalar: volume.GetMasterVolumeLevelScalar()?,
                master: volume.GetMasterVolumeLevel()?,
                channels: (0..volume.GetChannelCount()?)
                    .map(|channel| volume.GetChannelVolumeLevel(channel))
                    .collect::<windows_core::Result<_>>()?,
                lowest,
                highest,
                own: is_own(&volume),
            })
        }
    }

    /// Set the endpoint's volume, with CrossFX's own event context. Only ever called by
    /// `super::levelling`: of the real devices, for those the user had levelled.
    ///
    /// # Errors
    /// When the endpoint has no volume control, or refuses a level: some channels may be set then.
    #[allow(unsafe_code)]
    pub(crate) fn set_endpoint_level(&self, write: &LevelWrite) -> windows_core::Result<()> {
        let context = VOLUME_CONTEXT;
        // SAFETY: the device is alive; the control is owned by this frame; the context GUID
        // outlives the calls.
        unsafe {
            let volume = self.0.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)?;
            match write {
                LevelWrite::Master(level) => {
                    volume.SetMasterVolumeLevel(*level, &raw const context)
                }
                LevelWrite::Channels(levels) => {
                    (0_u32..).zip(levels).try_for_each(|(channel, level)| {
                        volume.SetChannelVolumeLevel(channel, *level, &raw const context)
                    })
                }
            }
        }
    }

    /// The endpoint's own volume, watched: every change sent to `events` as
    /// `event`, until the returned value is dropped: which device's it is, the event says.
    ///
    /// # Errors
    /// When the endpoint has no volume control, or refuses the registration.
    #[allow(unsafe_code)]
    pub(crate) fn volume(
        &self,
        events: Sender<Event>,
        event: Event,
    ) -> windows_core::Result<EndpointVolume> {
        // SAFETY: the device is alive; no activation parameters.
        let volume = unsafe { self.0.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }?;
        let callback: IAudioEndpointVolumeCallback = VolumeNotifier { events, event }.into();
        // SAFETY: both are alive; the endpoint keeps a reference to the callback until it is
        // unregistered, which `EndpointVolume::drop` does first.
        unsafe { volume.RegisterControlChangeNotify(&callback) }?;
        Ok(EndpointVolume { volume, callback })
    }
}

/// A mix format as `IAudioClient::GetMixFormat` allocated it, freed when dropped. Kept, rather
/// than read and freed at once, so that a stream can be opened with the very structure the
/// endpoint handed out: a copy of it is refused by some drivers (`sndDevicesSetupDevices.cpp:450`).
struct MixFormatPtr(*mut WAVEFORMATEX);

impl MixFormatPtr {
    #[allow(unsafe_code)]
    fn of(client: &IAudioClient) -> windows_core::Result<Self> {
        // SAFETY: the client is alive; the format is ours to free, which `drop` does.
        let format = unsafe { client.GetMixFormat() }?;
        if format.is_null() {
            return Err(windows::Win32::Foundation::E_POINTER.into());
        }
        Ok(Self(format))
    }

    /// What the format says.
    #[allow(unsafe_code)]
    fn read(&self) -> MixFormat {
        // SAFETY: the pointer is non-null and points at the format GetMixFormat allocated, at
        // least a `WAVEFORMATEX` long and, when its tag and `cbSize` say so, a whole
        // `WAVEFORMATEXTENSIBLE`; both are `packed(1)`, read unaligned.
        unsafe {
            let head = self.0.read_unaligned();
            let extensible = head.wFormatTag == WAVE_FORMAT_EXTENSIBLE
                && usize::from(head.cbSize)
                    >= size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>();
            if extensible {
                MixFormat::from_extensible(&self.0.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned())
            } else {
                MixFormat::from_ex(&head)
            }
        }
    }
}

impl Drop for MixFormatPtr {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: the `CoTaskMemAlloc`ed format `of` received, freed once.
        unsafe { CoTaskMemFree(Some(self.0.cast_const().cast())) };
    }
}

// ---------------------------------------------------------------------------------------------
// The endpoint volume
// ---------------------------------------------------------------------------------------------

/// The event context CrossFX's volume writes carry (`Device::set_volume_scalar`,
/// `Device::set_endpoint_level`): what tells its own change notifications from the user's and from
/// the original FxSound's, each of which arrives with a context of its own.
pub(crate) const VOLUME_CONTEXT: GUID = GUID::from_u128(0x6b1f_0c3e_5a2d_4c8e_9f17_3d4a_8b2e_7c61);

/// An endpoint's volume control, watched (`Device::volume`).
pub(crate) struct EndpointVolume {
    volume: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
}

impl EndpointVolume {
    /// The gain the endpoint's volume asks for, as an amplitude: `0.0` when it is muted or at the
    /// bottom of its slider, and otherwise its level in decibels — the curve its own driver
    /// gives the slider — as an amplitude up to unity.
    ///
    /// # Errors
    /// When the endpoint will not say.
    #[allow(unsafe_code)]
    pub(crate) fn gain(&self) -> windows_core::Result<f32> {
        // SAFETY: the control is alive (owned by `self`); each call returns a value.
        let (muted, scalar, decibels) = unsafe {
            (
                self.volume.GetMute()?.as_bool(),
                self.volume.GetMasterVolumeLevelScalar()?,
                self.volume.GetMasterVolumeLevel()?,
            )
        };
        Ok(gain_of(muted, scalar, decibels))
    }

    /// The endpoint's mute and its slider's position, as Windows shows them.
    ///
    /// # Errors
    /// When the endpoint will not say.
    #[allow(unsafe_code)]
    pub(crate) fn levels(&self) -> windows_core::Result<Option<Levels>> {
        // SAFETY: the control is alive (owned by `self`); each call returns a value.
        let (muted, scalar) = unsafe {
            (
                self.volume.GetMute()?.as_bool(),
                self.volume.GetMasterVolumeLevelScalar()?,
            )
        };
        Ok(Levels::new(muted, scalar))
    }

    /// Whether the device applies its volume itself ([`is_own`]).
    pub(crate) fn own(&self) -> bool {
        is_own(&self.volume)
    }

    /// By how many decibels it could be raised to its full level (`super::levelling::full`).
    ///
    /// # Errors
    /// When the endpoint will not say.
    #[allow(unsafe_code)]
    pub(crate) fn room(&self) -> windows_core::Result<f32> {
        let (_, highest) = volume_range(&self.volume)?;
        // SAFETY: the control is alive (owned by `self`).
        let level = unsafe { self.volume.GetMasterVolumeLevel() }?;
        Ok(super::levelling::full(highest) - level)
    }
}

/// Whether the device applies its volume itself, rather than Windows: taken so too when it will not
/// say.
#[allow(unsafe_code)]
fn is_own(volume: &IAudioEndpointVolume) -> bool {
    // SAFETY: the control is alive, and only asked.
    unsafe { volume.QueryHardwareSupport() }.map_or(true, |support| {
        support & ENDPOINT_HARDWARE_SUPPORT_VOLUME != 0
    })
}

/// The lowest and the highest level `volume` can be set to, in decibels.
#[allow(unsafe_code)]
fn volume_range(volume: &IAudioEndpointVolume) -> windows_core::Result<(f32, f32)> {
    let (mut lowest, mut highest, mut step) = (0.0, 0.0, 0.0);
    // SAFETY: the control is alive; each value is written into a local that outlives the call.
    unsafe { volume.GetVolumeRange(&raw mut lowest, &raw mut highest, &raw mut step) }?;
    Ok((lowest, highest))
}

impl Drop for EndpointVolume {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: both alive; this is the callback `Device::volume` registered.
        if let Err(error) = unsafe { self.volume.UnregisterControlChangeNotify(&self.callback) } {
            log::debug!("unregistering the volume notifications: {error}");
        }
    }
}

/// The gain of a volume that is `muted` or not, its slider at `scalar` and its level `decibels`.
///
/// The loopback capture the output lane plays is tapped before the virtual device's volume and
/// mute (`AUDCLNT_STREAMOPTIONS_POST_VOLUME_LOOPBACK`'s documentation: "the default behavior is
/// for the loopback stream to be tapped before volume and/or mute"), and FxSound's own driver
/// keeps its volume in hardware besides (`ENDPOINT_HARDWARE_SUPPORT_VOLUME`), where nothing
/// applies it to the sound at all. So the volume keys, which move the default device's volume —
/// the virtual device's — would change nothing the user hears unless the lane applied it: it does,
/// after the chain, as the Linux lanes apply their node's volume. The level in decibels, not the
/// slider's position, is what a device with that volume would play at.
pub(crate) fn gain_of(muted: bool, scalar: f32, decibels: f32) -> f32 {
    if muted || scalar.is_nan() || scalar <= 0.0 || !decibels.is_finite() {
        return 0.0;
    }
    10.0_f32.powf(decibels.min(0.0) / 20.0).clamp(0.0, 1.0)
}

/// The volume callback: like [`Notifier`], it only sends.
#[windows_core::implement(IAudioEndpointVolumeCallback)]
struct VolumeNotifier {
    events: Sender<Event>,
    /// [`Event::Volume`] or [`Event::RealVolume`].
    event: Event,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeNotifier_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows_core::Result<()> {
        let _ = self.events.send(self.event.clone());
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Audio sessions
// ---------------------------------------------------------------------------------------------

/// An endpoint's audio sessions, watched. Every session another process opens there is sent to the
/// control thread as [`Event::Session`]: the original FxSound's loopback capture of its driver
/// above all, which shows that it has started (`Device::watch_sessions`). A watch of who records
/// from a recording endpoint (`Device::watch_recorders`) also follows every session of another
/// process's there — its starting, its stopping and its going are an [`Event::Session`] too — and
/// says who records ([`Self::recorders`]). Unregistered when dropped, on the control thread that
/// made it: never from inside a callback.
pub(crate) struct SessionWatch {
    manager: IAudioSessionManager2,
    /// What tells of new sessions; `None` when the manager refused it.
    client: Option<IAudioSessionNotification>,
    events: Sender<Event>,
    endpoint: String,
    /// For a watch of who records: the sessions followed.
    followed: Option<Vec<Followed>>,
}

/// A session of another process's, followed (`SessionWatch::recorders`): its starting, stopping
/// and going sent to the control thread. Unregistered when dropped.
struct Followed {
    /// `IAudioSessionControl2::GetSessionInstanceIdentifier`: the same session from one listing of
    /// them to the next.
    id: String,
    session: IAudioSessionControl,
    client: IAudioSessionEvents,
}

impl Drop for Followed {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: both are alive (owned by `self`), and this is the client registered with this
        // session in `SessionWatch::recorders`. Dropped on the control thread, never from inside
        // the callback.
        if let Err(error) = unsafe {
            self.session
                .UnregisterAudioSessionNotification(&self.client)
        } {
            log::debug!("unregistering a session's notifications: {error}");
        }
    }
}

/// What a recording endpoint's sessions say of who records from it ([`SessionWatch::recorders`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Recorders {
    /// Another process holds a running session there: it records.
    pub(crate) recording: bool,
    /// The processes that do, by the ID that created each running session (`session_pid`):
    /// whose playback the echo canceller looks for (`super::endpoints::far_end`, rule 2).
    pub(crate) pids: Vec<u32>,
    /// Every session of another process's there is followed, and a new one is told of: whatever
    /// changes who records is heard ([`Event::Session`]).
    pub(crate) followed: bool,
}

impl SessionWatch {
    /// Who records from the endpoint now: whether another process holds a running session there
    /// (`AudioSessionStateActive`). This process's own sessions and the system sounds' are not
    /// counted. A watch of who records first follows every session of another process's it does
    /// not follow yet, and lets go of every one no longer listed — it has expired: its process let
    /// go of it, or ended.
    ///
    /// # Errors
    /// When the sessions cannot be listed: the audio service gone, above all.
    #[allow(unsafe_code)]
    pub(crate) fn recorders(&mut self) -> windows_core::Result<Recorders> {
        let Self {
            manager,
            client,
            events,
            endpoint,
            followed,
        } = self;
        let own = own_pid();
        let mut recording = false;
        let mut pids = Vec::new();
        let mut every_one = client.is_some();
        let mut listed = Vec::new();
        // SAFETY: the manager is alive (owned by `self`); the enumerator and every session read
        // from it are owned by this frame, or kept in `followed`, which unregisters them.
        unsafe {
            let sessions = manager.GetSessionEnumerator()?;
            for index in 0..sessions.GetCount()? {
                let Ok(session) = sessions.GetSession(index) else {
                    every_one = false;
                    continue;
                };
                let Ok(control) = session.cast::<IAudioSessionControl2>() else {
                    // A session that says nothing of whose it is: someone's, not ours — and one
                    // whose changes go unheard.
                    recording |= session.GetState().ok() == Some(AudioSessionStateActive);
                    every_one = false;
                    continue;
                };
                // `S_OK` for the system sounds' session, `S_FALSE` for any other.
                let pid = session_pid(&control);
                if control.IsSystemSoundsSession() == S_OK || pid == Some(own) {
                    continue;
                }
                if let Some(followed) = followed.as_mut() {
                    match control.GetSessionInstanceIdentifier().map(take_string) {
                        Ok(id) => {
                            if !followed.iter().any(|known| known.id == id) {
                                match follow(&session, events, endpoint) {
                                    Ok(client) => followed.push(Followed {
                                        id: id.clone(),
                                        session: session.clone(),
                                        client,
                                    }),
                                    Err(error) => {
                                        log::debug!("{endpoint}: a session not followed: {error}");
                                        every_one = false;
                                    }
                                }
                            }
                            listed.push(id);
                        }
                        Err(_) => every_one = false,
                    }
                }
                // Read once the session is followed: a change made since is read here or told.
                if session.GetState().ok() == Some(AudioSessionStateActive) {
                    recording = true;
                    pids.extend(pid);
                }
            }
        }
        let follows = followed.is_some();
        if let Some(followed) = followed.as_mut() {
            followed.retain(|session| listed.contains(&session.id));
        }
        pids.sort_unstable();
        pids.dedup();
        Ok(Recorders {
            recording,
            pids,
            followed: follows && every_one,
        })
    }

    /// The sessions of other processes on the playback endpoint now (item 3.6, design S §2.2):
    /// active or inactive, this process's own, the system sounds' and processes of another
    /// Windows session left out; expired sessions are not listed. Every session is followed
    /// (whatever [`Device::watch_playback`] made) so its starting, stopping and going is an
    /// [`Event::Session`]. With `meters`, each active session's meter and volumes are read too.
    ///
    /// # Errors
    /// When the sessions cannot be listed: the audio service gone, above all.
    #[allow(unsafe_code)]
    pub(crate) fn playback(
        &mut self,
        meters: bool,
    ) -> windows_core::Result<Vec<super::SessionSound>> {
        let Self {
            manager,
            client,
            events,
            endpoint,
            followed,
        } = self;
        let own = own_pid();
        let own_session = session::own_session();
        // One WTS scan gives every session without opening another process.
        let processes = session::processes();
        let session_of = |pid: u32| {
            processes
                .as_ref()
                .and_then(|list| list.iter().find(|process| process.pid == pid))
                .map(|process| process.session)
        };
        let mut listed = Vec::new();
        let mut out = Vec::new();
        // SAFETY: the manager is alive (owned by `self`); the enumerator and every session read
        // from it are owned by this frame, or kept in `followed`, which unregisters them.
        unsafe {
            let sessions = manager.GetSessionEnumerator()?;
            for index in 0..sessions.GetCount()? {
                let Ok(session) = sessions.GetSession(index) else {
                    continue;
                };
                let Ok(control) = session.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                // `S_OK` for the system sounds' session, `S_FALSE` for any other.
                let system_sounds = control.IsSystemSoundsSession() == S_OK;
                let Some(pid) = session_pid(&control) else {
                    continue;
                };
                if !session_is_foreign_app(system_sounds, pid, own, own_session, session_of(pid)) {
                    continue;
                }
                let Ok(state) = session.GetState() else {
                    continue;
                };
                let active = state == AudioSessionStateActive;
                if state != AudioSessionStateActive && state != AudioSessionStateInactive {
                    continue;
                }
                if let Some(followed) = followed.as_mut()
                    && let Ok(id) = control.GetSessionInstanceIdentifier().map(take_string)
                {
                    if !followed.iter().any(|known| known.id == id) {
                        match follow(&session, events, endpoint) {
                            Ok(client) => followed.push(Followed {
                                id: id.clone(),
                                session: session.clone(),
                                client,
                            }),
                            Err(error) => {
                                log::debug!("{endpoint}: a session not followed: {error}");
                            }
                        }
                    }
                    listed.push(id);
                }
                let meter = if meters && active {
                    session_meter(&session)
                } else {
                    None
                };
                out.push(super::SessionSound { pid, active, meter });
            }
        }
        if let Some(followed) = followed.as_mut() {
            followed.retain(|session| listed.contains(&session.id));
        }
        let _ = client;
        Ok(out)
    }
}

/// Whether a session is one of another application of this Windows logon session, for presets by
/// application (item 3.6, design S §2.2): not the system sounds' session, not PID 0, not
/// CrossFX's own process, and not a process of another Windows session. A process whose session
/// cannot be read counts as this session's, as in `running_among`.
pub(crate) const fn session_is_foreign_app(
    system_sounds: bool,
    pid: u32,
    own_pid: u32,
    own_session: Option<u32>,
    pid_session: Option<u32>,
) -> bool {
    if system_sounds || pid == 0 || pid == own_pid {
        return false;
    }
    match (own_session, pid_session) {
        (Some(ours), Some(theirs)) => ours == theirs,
        _ => true,
    }
}

/// A session's meter and volumes, read only (item 3.6, design S §2.2): peak, mute, the master
/// volume and the loudest channel volume. `None` when the meter or volume interface cannot be
/// read — the caller then counts an active session as heard, logged once.
#[allow(unsafe_code)]
fn session_meter(session: &IAudioSessionControl) -> Option<super::SessionMeter> {
    let meter = session.cast::<IAudioMeterInformation>().ok()?;
    // SAFETY: the interfaces are alive (owned by this frame); all calls only read.
    let peak = unsafe { meter.GetPeakValue() }.ok()?;
    let volume = session.cast::<ISimpleAudioVolume>().ok()?;
    // SAFETY: as above.
    let master = unsafe { volume.GetMasterVolume() }.ok()?;
    // SAFETY: as above.
    let muted = unsafe { volume.GetMute() }.ok()?.as_bool();
    let channel_max = match session.cast::<IChannelAudioVolume>() {
        Ok(channels) => {
            // SAFETY: as above; every channel index is below the count the call returned.
            let count = unsafe { channels.GetChannelCount() }.unwrap_or(0);
            let mut loudest = 0.0_f32;
            let mut read_any = false;
            for channel in 0..count {
                // SAFETY: as above.
                if let Ok(level) = unsafe { channels.GetChannelVolume(channel) } {
                    loudest = loudest.max(level);
                    read_any = true;
                }
            }
            if read_any { loudest } else { 1.0 }
        }
        Err(_) => 1.0,
    };
    Some(super::SessionMeter {
        peak,
        muted,
        master,
        channel_max,
    })
}

/// The process a session is of: the one that created it. A session several processes share
/// answers `AUDCLNT_S_NO_SINGLE_PROCESS`, a success code, with its creator's ID — so that is the
/// ID taken for it, as for any other (our check of Qwen's Q3 report, F6). `None` when the session
/// cannot say.
#[allow(unsafe_code)]
fn session_pid(control: &IAudioSessionControl2) -> Option<u32> {
    // SAFETY: the session is alive for the call (the caller holds it); nothing is kept.
    // `windows-core` takes every success code, `AUDCLNT_S_NO_SINGLE_PROCESS` among them, as `Ok`
    // with the value the call wrote.
    unsafe { control.GetProcessId() }
        .ok()
        .filter(|&pid| pid != 0)
}

impl Device {
    /// The processes, other than this one, that hold an active session on this playback endpoint
    /// — that play to it now — by the ID that created each, the system sounds' session left out:
    /// where a call application plays (`super::endpoints::far_end`, rule 2).
    ///
    /// # Errors
    /// As [`Self::sessions`].
    pub(crate) fn playing(&self) -> windows_core::Result<Vec<u32>> {
        let mut pids: Vec<u32> = self
            .sessions()?
            .into_iter()
            .filter_map(|(pid, active)| active.then_some(pid))
            .collect();
        pids.dedup();
        Ok(pids)
    }

    /// The processes, other than this one, that hold a session on this playback endpoint, and
    /// whether it is active, sorted: by the ID that created each (`session_pid`), the system sounds'
    /// session and every one that has ended left out.
    /// Read on the control thread, a fraction of a millisecond.
    ///
    /// # Errors
    /// When the endpoint has no session manager, or its sessions cannot be listed.
    #[allow(unsafe_code)]
    pub(crate) fn sessions(&self) -> windows_core::Result<Vec<(u32, bool)>> {
        let own = own_pid();
        let mut pids = Vec::new();
        // SAFETY: the device is alive; the manager, the enumerator and every session read from it
        // are owned by this frame.
        unsafe {
            let manager = self.0.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            for index in 0..sessions.GetCount()? {
                let Ok(session) = sessions.GetSession(index) else {
                    continue;
                };
                let active = match session.GetState() {
                    Ok(state) if state == AudioSessionStateActive => true,
                    Ok(state) if state == AudioSessionStateInactive => false,
                    _ => continue,
                };
                let Ok(control) = session.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                if control.IsSystemSoundsSession() == S_OK {
                    continue;
                }
                if let Some(pid) = session_pid(&control).filter(|&pid| pid != own) {
                    pids.push((pid, active));
                }
            }
        }
        pids.sort_unstable();
        pids.dedup();
        Ok(pids)
    }

    /// The processes, other than this one, that hold an active session on this playback endpoint,
    /// the system sounds' left out, each with the peak its session's own meter shows now
    /// (`0.0..=1.0`). Only read.
    ///
    /// # Errors
    /// As [`Self::sessions`].
    #[allow(unsafe_code)]
    pub(crate) fn session_peaks(&self) -> windows_core::Result<Vec<(u32, f32)>> {
        let own = own_pid();
        let mut peaks = Vec::new();
        // SAFETY: the device is alive; the manager, the enumerator and every session read from it
        // are owned by this frame.
        unsafe {
            let manager = self.0.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            for index in 0..sessions.GetCount()? {
                let Ok(session) = sessions.GetSession(index) else {
                    continue;
                };
                if !matches!(session.GetState(), Ok(state) if state == AudioSessionStateActive) {
                    continue;
                }
                let Ok(control) = session.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                if control.IsSystemSoundsSession() == S_OK {
                    continue;
                }
                let peak = session
                    .cast::<IAudioMeterInformation>()
                    .and_then(|meter| meter.GetPeakValue());
                if let (Some(pid), Ok(peak)) = (session_pid(&control), peak)
                    && pid != own
                {
                    peaks.push((pid, peak));
                }
            }
        }
        Ok(peaks)
    }

    /// Every session on this endpoint with its owner, whether it is the system sounds' session
    /// and its state — all states, so the PC-sound isolation counts Inactive (open, push-to-talk)
    /// streams too and ignores only expired ones. `pid` is `None` when the session cannot say
    /// (PID 0, `GetProcessId` failed or no control interface): the PC-sound policy fails closed
    /// on it.
    ///
    /// # Errors
    /// When the endpoint has no session manager, its sessions cannot be listed, or a session's
    /// state cannot be read: the caller cannot tell who records or plays.
    #[allow(unsafe_code)]
    pub(crate) fn pc_sessions(&self) -> windows_core::Result<Vec<crate::pc_mix::SessionEntry>> {
        use crate::pc_mix::{SessionEntry, SessionState};
        let mut found = Vec::new();
        // SAFETY: the device is alive; the manager, the enumerator and every session read from
        // it are owned by this frame.
        unsafe {
            let manager = self.0.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            for index in 0..sessions.GetCount()? {
                let session = sessions.GetSession(index)?;
                let state = match session.GetState()? {
                    state if state == AudioSessionStateActive => SessionState::Active,
                    state if state == AudioSessionStateInactive => SessionState::Inactive,
                    state if state == AudioSessionStateExpired => SessionState::Expired,
                    // An unknown state counts (fail closed) instead of being ignored.
                    _ => SessionState::Active,
                };
                let Ok(control) = session.cast::<IAudioSessionControl2>() else {
                    found.push(SessionEntry {
                        pid: None,
                        system: false,
                        state,
                    });
                    continue;
                };
                let system = control.IsSystemSoundsSession() == S_OK;
                let pid = if system {
                    None
                } else {
                    control.GetProcessId().ok().filter(|&pid| pid != 0)
                };
                found.push(SessionEntry { pid, system, state });
            }
        }
        Ok(found)
    }

    /// Tell `wake` whenever a session is created on this endpoint (`RegisterSessionNotification`),
    /// so the PC-sound thread re-checks who records without waiting for its poll. Unregistered
    /// when the watch is dropped, on the thread that made it, never from inside a callback.
    ///
    /// # Errors
    /// When the endpoint has no session manager or refuses the registration.
    pub(crate) fn watch_pc_sessions(
        &self,
        wake: std::sync::Arc<WaitEvent>,
    ) -> windows_core::Result<PcSessionWatch> {
        let manager = self.session_manager()?;
        let client: IAudioSessionNotification = PcSessionNotifier { wake }.into();
        // SAFETY: both are alive; the manager keeps a reference until the watch unregisters it
        // in `Drop`.
        unsafe { manager.RegisterSessionNotification(&client) }?;
        Ok(PcSessionWatch { manager, client })
    }

    /// Whether a loopback of this playback endpoint can be opened for the echo canceller's far
    /// end now: one is opened and closed at once, on a probe's own thread (`super::deadline`), so
    /// that a far device another application held in exclusive mode is tried without touching the
    /// running microphone stream (integration design §2.2).
    ///
    /// # Errors
    /// Why it cannot: `AUDCLNT_E_DEVICE_IN_USE` while it is held ([`is_device_in_use`]).
    pub(crate) fn probe_loopback(&self) -> windows_core::Result<()> {
        CaptureStream::open(self, Source::FarEnd).map(drop)
    }
}

impl Drop for SessionWatch {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        let Some(client) = self.client.as_ref() else {
            return;
        };
        // SAFETY: both are alive (owned by `self`), and this is the client registered with this
        // manager (`notify_sessions`). Dropped on the control thread, never from inside the
        // callback.
        if let Err(error) = unsafe { self.manager.UnregisterSessionNotification(client) } {
            log::debug!("unregistering the session notifications: {error}");
        }
    }
}

/// The PC-sound capture session watch: a session created on a capture endpoint signals the PC
/// sound thread's event at once (any session; the thread re-classifies who records).
pub(crate) struct PcSessionWatch {
    manager: IAudioSessionManager2,
    client: IAudioSessionNotification,
}

impl Drop for PcSessionWatch {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: both are alive; unregistered on the thread that registered it.
        if let Err(error) = unsafe { self.manager.UnregisterSessionNotification(&self.client) } {
            log::debug!("unregistering a PC-sound session notification: {error}");
        }
    }
}

#[windows_core::implement(IAudioSessionNotification)]
struct PcSessionNotifier {
    wake: std::sync::Arc<WaitEvent>,
}

impl IAudioSessionNotification_Impl for PcSessionNotifier_Impl {
    fn OnSessionCreated(
        &self,
        _session: windows_core::Ref<IAudioSessionControl>,
    ) -> windows_core::Result<()> {
        self.wake.set();
        Ok(())
    }
}

/// The session callback: like [`Notifier`], it only sends — and only for a session of another
/// process's, so that the lanes' own streams wake nothing.
#[windows_core::implement(IAudioSessionNotification)]
struct SessionNotifier {
    events: Sender<Event>,
    endpoint: String,
    own_pid: u32,
}

impl IAudioSessionNotification_Impl for SessionNotifier_Impl {
    #[allow(unsafe_code)]
    fn OnSessionCreated(
        &self,
        session: windows_core::Ref<IAudioSessionControl>,
    ) -> windows_core::Result<()> {
        let pid = session
            .as_ref()
            .and_then(|session| session.cast::<IAudioSessionControl2>().ok())
            // SAFETY: the session Windows hands over is alive for the call; read and not kept.
            .and_then(|session| unsafe { session.GetProcessId() }.ok());
        if pid != Some(self.own_pid) {
            let _ = self.events.send(Event::Session(self.endpoint.clone()));
        }
        Ok(())
    }
}

/// A followed session's callback ([`Followed`]): like [`Notifier`], it only sends — for the only
/// changes that say who records: the session starting or stopping, and going.
#[windows_core::implement(IAudioSessionEvents)]
struct StateNotifier {
    events: Sender<Event>,
    endpoint: String,
}

impl StateNotifier_Impl {
    fn tell(&self) {
        let _ = self.events.send(Event::Session(self.endpoint.clone()));
    }
}

impl IAudioSessionEvents_Impl for StateNotifier_Impl {
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnSimpleVolumeChanged(&self, _: f32, _: BOOL, _: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnChannelVolumeChanged(
        &self,
        _: u32,
        _: *const f32,
        _: u32,
        _: *const GUID,
    ) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnStateChanged(&self, _: AudioSessionState) -> windows_core::Result<()> {
        self.tell();
        Ok(())
    }

    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> windows_core::Result<()> {
        self.tell();
        Ok(())
    }
}

/// Have `session`'s starting, stopping and going sent to `events` as an [`Event::Session`] of
/// `endpoint`; the client registered, to unregister ([`Followed`]).
#[allow(unsafe_code)]
fn follow(
    session: &IAudioSessionControl,
    events: &Sender<Event>,
    endpoint: &str,
) -> windows_core::Result<IAudioSessionEvents> {
    let client: IAudioSessionEvents = StateNotifier {
        events: events.clone(),
        endpoint: endpoint.to_owned(),
    }
    .into();
    // SAFETY: both are alive; the session keeps a reference to the client until it is
    // unregistered, which `Followed::drop` does.
    unsafe { session.RegisterAudioSessionNotification(&client) }?;
    Ok(client)
}

/// Whether a session ended for the reason the exclusive-mode back-off acts on: another application
/// took the endpoint in exclusive mode (`DisconnectReasonExclusiveModeOverride`; the driver design
/// §4.6, item 5).
fn ends_for_exclusive_use(reason: AudioSessionDisconnectReason) -> bool {
    use windows::Win32::Media::Audio::DisconnectReasonExclusiveModeOverride;
    reason == DisconnectReasonExclusiveModeOverride
}

/// A lane's own session's callback ([`LaneSession`]): it sends [`Event::ExclusiveOverride`] when
/// the session is disconnected because another application took the endpoint exclusively, and
/// nothing else.
#[windows_core::implement(IAudioSessionEvents)]
struct OverrideNotifier {
    events: Sender<Event>,
    direction: DeviceDirection,
    generation: u64,
    endpoint: String,
}

impl IAudioSessionEvents_Impl for OverrideNotifier_Impl {
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnSimpleVolumeChanged(&self, _: f32, _: BOOL, _: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnChannelVolumeChanged(
        &self,
        _: u32,
        _: *const f32,
        _: u32,
        _: *const GUID,
    ) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnStateChanged(&self, _: AudioSessionState) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnSessionDisconnected(
        &self,
        reason: AudioSessionDisconnectReason,
    ) -> windows_core::Result<()> {
        if ends_for_exclusive_use(reason) {
            let _ = self.events.send(Event::ExclusiveOverride {
                direction: self.direction,
                generation: self.generation,
                endpoint: self.endpoint.clone(),
            });
        }
        Ok(())
    }
}

/// The session of one of a lane's own streams, watched for being taken over by an exclusive-mode
/// client (the driver design §4.6, item 5). Unregistered when dropped, on the stream's thread that
/// made it, never from inside the callback.
pub(crate) struct LaneSession {
    session: IAudioSessionControl,
    client: IAudioSessionEvents,
}

impl LaneSession {
    /// Watch the session of `client`, an initialised stream of the lane of `direction` on
    /// `endpoint`, stream `generation`; `None`, logged, when the session will not tell.
    #[allow(unsafe_code)]
    fn of(
        client: &IAudioClient,
        events: &Sender<Event>,
        direction: DeviceDirection,
        generation: u64,
        endpoint: &str,
    ) -> Option<Self> {
        let watch = || -> windows_core::Result<Self> {
            // SAFETY: the client is initialised (by its owner's `open`) and alive.
            let session = unsafe { client.GetService::<IAudioSessionControl>() }?;
            let notifier: IAudioSessionEvents = OverrideNotifier {
                events: events.clone(),
                direction,
                generation,
                endpoint: endpoint.to_owned(),
            }
            .into();
            // SAFETY: both are alive; the session keeps a reference to the notifier until it is
            // unregistered, which `Drop` does.
            unsafe { session.RegisterAudioSessionNotification(&notifier) }?;
            Ok(Self {
                session,
                client: notifier,
            })
        };
        watch()
            .map_err(|error| {
                log::debug!(
                    "{endpoint}: the lane's session is not watched for exclusive use: {error}"
                );
            })
            .ok()
    }
}

impl Drop for LaneSession {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: both are alive (owned by `self`), and this is the client registered in `of`.
        if let Err(error) = unsafe {
            self.session
                .UnregisterAudioSessionNotification(&self.client)
        } {
            log::debug!("unregistering a lane's session notifications: {error}");
        }
    }
}

/// Have every session another process opens on `manager`'s endpoint sent to `events` as an
/// [`Event::Session`] of `endpoint`; the client registered, to unregister ([`SessionWatch`]).
#[allow(unsafe_code)]
fn notify_sessions(
    manager: &IAudioSessionManager2,
    events: &Sender<Event>,
    endpoint: &str,
) -> windows_core::Result<IAudioSessionNotification> {
    let client: IAudioSessionNotification = SessionNotifier {
        events: events.clone(),
        endpoint: endpoint.to_owned(),
        own_pid: own_pid(),
    }
    .into();
    // SAFETY: both are alive; the manager keeps a reference to the client until it is
    // unregistered, which `SessionWatch::drop` does.
    unsafe { manager.RegisterSessionNotification(&client) }?;
    Ok(client)
}

impl Device {
    /// The endpoint's session manager, its sessions listed once: it tells of no session created
    /// until they have been — a documented quirk of `RegisterSessionNotification`.
    #[allow(unsafe_code)]
    fn session_manager(&self) -> windows_core::Result<IAudioSessionManager2> {
        // SAFETY: the device is alive; no activation parameters.
        let manager = unsafe { self.0.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }?;
        // SAFETY: the manager is alive; the enumerator is dropped at once.
        drop(unsafe { manager.GetSessionEnumerator() }?);
        Ok(manager)
    }

    /// The endpoint's audio sessions, watched ([`SessionWatch`]) under the name `endpoint`: every
    /// session another process opens there told of.
    ///
    /// # Errors
    /// When the endpoint has no session manager, or refuses the registration.
    pub(crate) fn watch_sessions(
        &self,
        events: Sender<Event>,
        endpoint: &str,
    ) -> windows_core::Result<SessionWatch> {
        let manager = self.session_manager()?;
        let client = notify_sessions(&manager, &events, endpoint)?;
        Ok(SessionWatch {
            manager,
            client: Some(client),
            events,
            endpoint: endpoint.to_owned(),
            followed: None,
        })
    }

    /// Who records from the endpoint, watched under the name `endpoint`: every session another
    /// process opens there, and every one's starting, stopping and going, told of
    /// ([`SessionWatch::recorders`] follows them). A manager that will not tell of new sessions is
    /// kept all the same, to be asked: [`Recorders::followed`] then says that changes go unheard.
    ///
    /// # Errors
    /// When the endpoint has no session manager.
    pub(crate) fn watch_recorders(
        &self,
        events: Sender<Event>,
        endpoint: &str,
    ) -> windows_core::Result<SessionWatch> {
        self.watch_following(events, endpoint)
    }

    /// Watch who plays into the playback endpoint `endpoint` (item 3.6, design S §2.2): every
    /// session another process opens, starts, stops or closes there is an [`Event::Session`],
    /// and [`SessionWatch::playback`] lists who plays and what their meters say.
    ///
    /// # Errors
    /// When the endpoint has no session manager.
    pub(crate) fn watch_playback(
        &self,
        events: Sender<Event>,
        endpoint: &str,
    ) -> windows_core::Result<SessionWatch> {
        self.watch_following(events, endpoint)
    }

    /// A watch that follows every session of another process's there (`followed`).
    fn watch_following(
        &self,
        events: Sender<Event>,
        endpoint: &str,
    ) -> windows_core::Result<SessionWatch> {
        let manager = self.session_manager()?;
        let client = notify_sessions(&manager, &events, endpoint)
            .map_err(|error| log::info!("{endpoint}: new sessions are not told of ({error})"))
            .ok();
        Ok(SessionWatch {
            manager,
            client,
            events,
            endpoint: endpoint.to_owned(),
            followed: Some(Vec::new()),
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Streams
// ---------------------------------------------------------------------------------------------

/// How much the capture buffer holds: a fifth of a second, far more than a packet. It costs no
/// latency — packets are taken as they arrive — and lets a thread that was held up a moment find
/// what arrived meanwhile.
const CAPTURE_BUFFER_HNS: i64 = 2_000_000;

/// How much the render buffer may hold: a tenth of a second. The lane keeps it holding far less
/// (`super::ring::Targets::padding`); the rest is room.
const RENDER_BUFFER_HNS: i64 = 1_000_000;

/// The session flag every stream of a lane is opened with: its session is left out of the volume
/// mixer, as the original left its own out (`sndDevicesSetupDevices.cpp:169-173`, `:444-448`).
/// Listed, CrossFX's render session would be a second slider beside the speakers' own, and one the
/// user muted there — which Windows then keeps for the application, run after run — would silence
/// everything CrossFX plays with no CrossFX control to say why. The volume the user hears through
/// CrossFX is the virtual device's, the one the volume keys move.
const HIDDEN: u32 = AUDCLNT_SESSIONFLAGS_DISPLAY_HIDE;

/// A microphone stream that is only kept running ([`Device::open_unread_capture`]). It has no
/// capture service, which is what a stream's sound is read through; it stops when dropped.
pub(crate) struct UnreadCapture {
    client: IAudioClient,
}

impl UnreadCapture {
    /// Start it: from here on the microphone is on.
    ///
    /// # Errors
    /// When Windows refuses, or took the device away meanwhile.
    #[allow(unsafe_code)]
    pub(crate) fn start(&self) -> windows_core::Result<()> {
        // SAFETY: the client is alive and initialised.
        unsafe { self.client.Start() }
    }

    /// Whether Windows still has it.
    ///
    /// # Errors
    /// When the device went, or another program took it in exclusive mode.
    #[allow(unsafe_code)]
    pub(crate) fn check(&self) -> windows_core::Result<()> {
        // SAFETY: the client is alive and initialised; it answers with a count of frames.
        unsafe { self.client.GetCurrentPadding() }.map(|_| ())
    }
}

impl Drop for UnreadCapture {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: the client is alive; one that was never started or has gone says so, and there
        // is nothing more to do about it.
        let _ = unsafe { self.client.Stop() };
    }
}

/// What a capture stream records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    /// What applications play into a playback endpoint (`AUDCLNT_STREAMFLAGS_LOOPBACK`): the
    /// output lane, on the virtual device, at that device's own format.
    Loopback,
    /// A microphone: the input lane, at 48 kHz and a stereo pair at least.
    Microphone,
    /// A microphone strictly RAW for the capture-only calibration stream; refuses to fall back
    /// to Windows' processed signal (the caller must fail honestly rather than measure the APO).
    MicrophoneRaw,
    /// A microphone strictly non-RAW (shared processing, no RAW property) for the calibration
    /// measurement stream while the capture blob is disengaged.
    MicrophoneProcessed,
    /// What a real playback endpoint plays, looped back: the echo canceller's far end, on the
    /// input lane's thread (`super::far_end`). Asked for at 48 kHz, as the microphone is, so that
    /// the two nominal rates match and only the clocks' drift is left; at the endpoint's own mix
    /// format when it refuses the conversion.
    FarEnd,
}

/// A shared-mode capture stream, started and stopped by its owner.
pub(crate) struct CaptureStream {
    // Field order is drop order: the client goes before the event it was given.
    capture: IAudioCaptureClient,
    client: IAudioClient,
    event: Option<WaitEvent>,
    format: StreamFormat,
    period: usize,
    /// The rate the endpoint itself runs at: its mix format's.
    native_rate: u32,
    /// The channels the endpoint itself carries: its mix format's (a mono microphone is opened
    /// as a pair, `StreamFormat::for_microphone`).
    native_channels: u16,
    /// The performance counter's frequency, for the packets' time stamps; 0 without one.
    counter_hz: i64,
    /// The stream's latency (`IAudioClient::GetStreamLatency`), in frames; 0 when it gave none.
    latency: usize,
    /// For a microphone, whether it was opened RAW ([`CaptureStream::raw`]).
    raw: Option<bool>,
}

/// The client properties a RAW microphone is opened with: no offload, the category the
/// microphone was always opened in (Other, a client's default when it is given none), and
/// `AUDCLNT_STREAMOPTIONS_RAW` (`super::raw`).
fn raw_properties() -> AudioClientProperties {
    AudioClientProperties {
        cbSize: u32::try_from(size_of::<AudioClientProperties>()).unwrap_or(u32::MAX),
        bIsOffload: BOOL(0),
        eCategory: AudioCategory_Other,
        Options: AUDCLNT_STREAMOPTIONS_RAW,
    }
}

/// Give a fresh, uninitialised client `properties` (`IAudioClient2::SetClientProperties`, which
/// must come before `Initialize`).
///
/// # Errors
/// When the client has no `IAudioClient2` (before Windows 8), or refuses the properties.
#[allow(unsafe_code)]
fn set_properties(
    client: &IAudioClient,
    properties: &AudioClientProperties,
) -> windows_core::Result<()> {
    let client = client.cast::<IAudioClient2>()?;
    // SAFETY: the client is alive and not yet initialised; `properties` outlives the call.
    unsafe { client.SetClientProperties(properties) }
}

/// One packet the capture stream had for the lane.
pub(crate) enum Packet<'a> {
    /// Samples: little-endian `f32`, interleaved, whole frames.
    Samples(&'a [u8]),
    /// So many frames of silence (`AUDCLNT_BUFFERFLAGS_SILENT`): the buffer holds nothing to read.
    Silence(usize),
}

impl CaptureStream {
    /// Watch this stream's session for an exclusive-mode client taking the endpoint over
    /// ([`LaneSession`]).
    pub(crate) fn watch_session(
        &self,
        events: &Sender<Event>,
        direction: DeviceDirection,
        generation: u64,
        endpoint: &str,
    ) -> Option<LaneSession> {
        LaneSession::of(&self.client, events, direction, generation, endpoint)
    }

    /// Open a capture stream of `source` on `device`.
    ///
    /// The stream is event-driven when the endpoint allows it — a loopback stream signals its
    /// packets from Windows 10 on, a microphone always — and polled otherwise: the lane's thread
    /// wakes for the render stream's events in any case, and reads whatever arrived.
    ///
    /// # Errors
    /// The `HRESULT` the endpoint refused the stream with, for the caller to name.
    pub(crate) fn open(device: &Device, source: Source) -> windows_core::Result<Self> {
        let mix = MixFormatPtr::of(&device.client()?)?;
        let mix_format = mix.read();
        let at_mix = || {
            StreamFormat::for_loopback(&mix_format)
                .ok_or(windows::Win32::Media::Audio::AUDCLNT_E_UNSUPPORTED_FORMAT)
        };
        match source {
            Source::Loopback => Self::open_at(device, &mix, at_mix()?, true, None),
            // RAW where the endpoint supports it, as in 1.0 otherwise (`super::raw`): only the
            // microphone's own stream, never a loopback.
            Source::Microphone => {
                let id = device.id().unwrap_or_default();
                raw::open_microphone(
                    &id,
                    device.raw_support(),
                    || Self::open_raw_microphone(device),
                    || {
                        Self::open_at(
                            device,
                            &mix,
                            StreamFormat::for_microphone(&mix_format),
                            false,
                            None,
                        )
                    },
                    is_device_in_use,
                )
                .map(|(mut stream, capture)| {
                    stream.raw = Some(capture.is_raw());
                    stream
                })
            }
            Source::MicrophoneRaw => match Self::open_raw_microphone(device) {
                Ok(mut stream) => {
                    stream.raw = Some(true);
                    Ok(stream)
                }
                Err(raw::RawRefusal::Properties(error) | raw::RawRefusal::Open(error)) => {
                    Err(error)
                }
            },
            Source::MicrophoneProcessed => Self::open_at(
                device,
                &mix,
                StreamFormat::for_microphone(&mix_format),
                false,
                None,
            )
            .map(|mut stream| {
                stream.raw = Some(false);
                stream
            }),
            // 48 kHz with the endpoint's channels, as the microphone is asked for (the canceller
            // downmixes the far end itself); the endpoint's own format when it will not convert —
            // the canceller then resamples the nominal rate inside (`crossfx_aec::AecConfig`).
            Source::FarEnd => {
                match Self::open_at(
                    device,
                    &mix,
                    StreamFormat::for_microphone(&mix_format),
                    true,
                    None,
                ) {
                    Err(error) if is_format_refused(&error) => {
                        log::debug!("far end: no 48 kHz loopback ({error}); at the mix format");
                        Self::open_at(device, &mix, at_mix()?, true, None)
                    }
                    opened => opened,
                }
            }
        }
    }

    /// Open a temporary read-only RAW microphone stream for a K5 measurement: only RAW is
    /// accepted. An endpoint that does not advertise RAW is [`CaptureError::RawUnsupported`]; a
    /// RAW property or stream refusal is also [`CaptureError::RawUnsupported`] (the engine refuses
    /// it as `MicNotRaw` rather than measuring processed audio); an endpoint held exclusively is
    /// [`CaptureError::Busy`]. No processed fallback is ever opened here.
    ///
    /// # Errors
    /// [`CaptureError`] as described.
    pub(crate) fn open_measurement(
        device: &Device,
    ) -> Result<Self, crate::measure_capture::CaptureError> {
        use crate::measure_capture::CaptureError;
        if device.raw_support() != RawSupport::Supported {
            return Err(CaptureError::RawUnsupported);
        }
        match Self::open_raw_microphone(device) {
            Ok(mut stream) => {
                stream.raw = Some(true);
                Ok(stream)
            }
            Err(error) => Err(measurement_open_error(error, is_device_in_use)),
        }
    }

    /// The microphone on `device`, RAW: every client it is opened on is given
    /// [`raw_properties`] before `Initialize`, and the mix format is read from a client that has
    /// them, since the raw format may differ from the processed one; the period is the
    /// initialised client's, as for every stream.
    fn open_raw_microphone(device: &Device) -> Result<Self, RawRefusal<windows_core::Error>> {
        let properties = raw_properties();
        let probe = device.client().map_err(RawRefusal::Open)?;
        set_properties(&probe, &properties).map_err(RawRefusal::Properties)?;
        let mix = MixFormatPtr::of(&probe).map_err(RawRefusal::Open)?;
        let format = StreamFormat::for_microphone(&mix.read());
        Self::open_at(device, &mix, format, false, Some(&properties)).map_err(RawRefusal::Open)
    }

    /// Open a capture stream on `device` at `format`, looped back or not, `mix` being the
    /// endpoint's mix format, each fresh client given `properties` first when there are some.
    #[allow(unsafe_code)]
    fn open_at(
        device: &Device,
        mix: &MixFormatPtr,
        format: StreamFormat,
        looped: bool,
        properties: Option<&AudioClientProperties>,
    ) -> windows_core::Result<Self> {
        let fresh = || -> windows_core::Result<IAudioClient> {
            let client = device.client()?;
            if let Some(properties) = properties {
                set_properties(&client, properties)?;
            }
            Ok(client)
        };
        let mix_format = mix.read();
        let wave = format.to_wave_format();
        let (pointer, convert) = if format.is(&mix_format) {
            (mix.0.cast_const(), 0)
        } else {
            (
                (&raw const wave).cast::<WAVEFORMATEX>(),
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            )
        };
        let loopback = if looped {
            AUDCLNT_STREAMFLAGS_LOOPBACK
        } else {
            0
        };
        // Event-driven first; a fresh client without the event when that is refused. The event is
        // made before the client, so that on every early return below the client — a local made
        // after it — is released first: tidiness, since the client holds a handle of its own to
        // the event (`WaitEvent`'s `Drop`).
        let event = WaitEvent::new()?;
        let evented = fresh()?;
        // SAFETY: a fresh client (with `properties` set, when given); `pointer` points at a format
        // that outlives the call (`mix` or `wave`, both locals of this frame).
        let started = unsafe {
            evented.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                loopback | convert | HIDDEN | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                CAPTURE_BUFFER_HNS,
                0,
                pointer,
                None,
            )
        }
        .and_then(|()| {
            // SAFETY: the client was initialised event-driven just now, and takes a handle of its
            // own to the event, live: closing `event`'s is no matter to it (`WaitEvent`'s `Drop`).
            unsafe { evented.SetEventHandle(event.0) }
        });
        // `event` bound before `client`, so dropped after it on the early returns below: tidiness.
        let (event, client) = match started {
            Ok(()) => (Some(event), evented),
            // Held in exclusive mode by another application: a second client would only be refused
            // again, and the lane backs off on the first refusal (the driver design §4.6, item 2).
            Err(error) if !polls_after(&error) => return Err(error),
            Err(error) => {
                log::debug!("capture without an event ({error}); polling instead");
                let polled = fresh()?;
                // SAFETY: as above, on another fresh client.
                unsafe {
                    polled.Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        loopback | convert | HIDDEN,
                        CAPTURE_BUFFER_HNS,
                        0,
                        pointer,
                        None,
                    )
                }?;
                (None, polled)
            }
        };
        let mut period = 0_i64;
        // SAFETY: the client is initialised; `period` is a local.
        unsafe { client.GetDevicePeriod(Some(&raw mut period), None) }?;
        // SAFETY: the client is initialised.
        let capture = unsafe { client.GetService::<IAudioCaptureClient>() }?;
        let mut counter_hz = 0_i64;
        // SAFETY: `counter_hz` is a local. It cannot fail from Windows XP on; were it to, the
        // packets come without time stamps.
        if unsafe { QueryPerformanceFrequency(&raw mut counter_hz) }.is_err() {
            counter_hz = 0;
        }
        // SAFETY: the client is initialised. A client that gives none reports 0.
        let latency = unsafe { client.GetStreamLatency() }.unwrap_or(0);
        Ok(Self {
            capture,
            client,
            event,
            format,
            period: format.frames_in(period),
            native_rate: mix_format.rate,
            native_channels: mix_format.channels,
            counter_hz,
            latency: format.frames_in(latency),
            raw: None,
        })
    }

    /// For a microphone, whether it is captured RAW, without Windows' own processing
    /// (`super::raw`); `None` for a loopback, which is never opened RAW.
    pub(crate) const fn raw(&self) -> Option<bool> {
        self.raw
    }

    /// The stream's latency as WASAPI gives it (`IAudioClient::GetStreamLatency`), in frames: logged
    /// beside the echo canceller's delay hint, which leaves it out (`super::far_end::delay_hint_ms`).
    pub(crate) const fn latency(&self) -> usize {
        self.latency
    }

    pub(crate) const fn format(&self) -> StreamFormat {
        self.format
    }

    /// The rate the endpoint itself runs at, when it says: what a microphone really carries,
    /// recorded at 48 kHz whatever that is — the de-esser's source rate
    /// (`crate::lane_dsp::InputDsp::set_source_rate`).
    pub(crate) const fn native_rate(&self) -> Option<u32> {
        if self.native_rate == 0 {
            None
        } else {
            Some(self.native_rate)
        }
    }

    /// Whether the endpoint itself carries one channel, which the stream gives as several equal
    /// ones: the echo canceller then cancels it once (`crossfx_aec::EchoCanceller::with_identical_capture_channels`).
    pub(crate) const fn native_mono(&self) -> bool {
        self.native_channels == 1 && self.format.channels > 1
    }

    /// The frames one packet carries, about: the endpoint's period.
    pub(crate) const fn period(&self) -> usize {
        self.period
    }

    pub(crate) const fn event(&self) -> Option<&WaitEvent> {
        self.event.as_ref()
    }

    #[allow(unsafe_code)]
    pub(crate) fn start(&self) -> windows_core::Result<()> {
        // SAFETY: the client is initialised and alive.
        unsafe { self.client.Start() }
    }

    #[allow(unsafe_code)]
    pub(crate) fn stop(&self) {
        // SAFETY: as above. A stream already stopped answers `S_FALSE`.
        let _ = unsafe { self.client.Stop() };
    }

    /// Hand every packet waiting to `take`, oldest first, releasing each once it has been taken,
    /// with how long ago its first frame was recorded when the stream says, in seconds
    /// ([`stamp_age`]): `GetBuffer`'s performance-counter position, against the counter read once
    /// before the first packet. Less than nothing for a stamp ahead of now, as a virtual device's
    /// loopback gives them: when the device will play the packet. `None` for a packet whose stamp
    /// the stream marks wrong (`AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR`) or gives as nothing.
    ///
    /// Real-time safe: a read of the counter, two calls into WASAPI per packet and the closure,
    /// no allocation.
    ///
    /// # Errors
    /// The `HRESULT` of a stream that has failed — `AUDCLNT_E_DEVICE_INVALIDATED` above all.
    pub(crate) fn drain(
        &self,
        mut take: impl FnMut(Packet<'_>, Option<f64>),
    ) -> windows_core::Result<()> {
        self.drain_flagged(|packet, age, _| take(packet, age))
    }

    /// [`Self::drain`], with whether the stream marks each packet as following a gap in its data
    /// (`AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY`: a glitch, or frames the endpoint lost). The
    /// echo canceller's far end counts them (`super::far_end`); its time stamps say how long the
    /// gap was. The flag on a stream's first packet after its start says nothing: WASAPI may set
    /// it there for no gap at all (Chromium's `audio_low_latency_input_win.cc` ignores it there
    /// too), and the far end does not count it.
    ///
    /// # Errors
    /// As [`Self::drain`].
    #[allow(unsafe_code)]
    pub(crate) fn drain_flagged(
        &self,
        mut take: impl FnMut(Packet<'_>, Option<f64>, bool),
    ) -> windows_core::Result<()> {
        let block_align = self.format.block_align();
        // The counter now, in the 100-nanosecond units the stamps come in.
        let now = (self.counter_hz > 0)
            .then(|| {
                let mut count = 0_i64;
                // SAFETY: `count` is a local.
                unsafe { QueryPerformanceCounter(&raw mut count) }.ok()?;
                Some(i128::from(count) * 10_000_000 / i128::from(self.counter_hz))
            })
            .flatten();
        loop {
            // SAFETY: the capture client is alive.
            if unsafe { self.capture.GetNextPacketSize() }? == 0 {
                return Ok(());
            }
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut frames = 0_u32;
            let mut flags = 0_u32;
            let mut stamp = 0_u64;
            // SAFETY: the out-pointers are locals; the buffer returned is valid until the
            // `ReleaseBuffer` below and is read only before it.
            unsafe {
                self.capture.GetBuffer(
                    &raw mut data,
                    &raw mut frames,
                    &raw mut flags,
                    None,
                    Some(&raw mut stamp),
                )
            }?;
            if frames == 0 {
                // `AUDCLNT_S_BUFFER_EMPTY`: nothing to release.
                return Ok(());
            }
            let age = now
                .filter(|_| flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0)
                .and_then(|now| stamp_age(now, stamp));
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
            let gap = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
            if silent || data.is_null() {
                take(Packet::Silence(frames as usize), age, gap);
            } else {
                // SAFETY: WASAPI hands `frames` whole frames of the stream's format at `data`,
                // valid until the release below; the slice does not outlive this iteration.
                let bytes =
                    unsafe { std::slice::from_raw_parts(data, frames as usize * block_align) };
                take(Packet::Samples(bytes), age, gap);
            }
            // SAFETY: releases exactly the packet taken above.
            unsafe { self.capture.ReleaseBuffer(frames) }?;
        }
    }
}

/// How long before `now` a packet stamped `stamp` was recorded, in seconds, both on the performance
/// counter in 100-nanosecond units: less than nothing for a stamp ahead of now. `None` for a stamp
/// of nothing, and for one more than a second off either way: not the packet's.
fn stamp_age(now: i128, stamp: u64) -> Option<f64> {
    let age = i32::try_from(now - i128::from(stamp)).ok()?;
    (stamp > 0 && age.unsigned_abs() <= 10_000_000).then(|| f64::from(age) * 1e-7)
}

/// A shared-mode, event-driven render stream.
pub(crate) struct RenderStream {
    render: IAudioRenderClient,
    client: IAudioClient,
    event: WaitEvent,
    buffer: usize,
    period: usize,
    block_align: usize,
}

impl RenderStream {
    /// Watch this stream's session for an exclusive-mode client taking the endpoint over
    /// ([`LaneSession`]).
    pub(crate) fn watch_session(
        &self,
        events: &Sender<Event>,
        direction: DeviceDirection,
        generation: u64,
        endpoint: &str,
    ) -> Option<LaneSession> {
        LaneSession::of(&self.client, events, direction, generation, endpoint)
    }

    /// Open a render stream on `device` at `format` — the lane's own, whatever the device mixes
    /// at: `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM` with the default-quality resampler has the engine
    /// convert the rate and the channels, so the ring and the chain never do. That is what lets
    /// the output lane run at the virtual device's rate whatever the speakers run at, and replaces
    /// the original's integer up-sampler (`sndDevicesDoPlayback.cpp:79-89`, never ported).
    ///
    /// # Errors
    /// The `HRESULT` the endpoint refused the stream with: `AUDCLNT_E_DEVICE_IN_USE` for a device
    /// another application holds in exclusive mode, above all.
    #[allow(unsafe_code)]
    pub(crate) fn open(device: &Device, format: &StreamFormat) -> windows_core::Result<Self> {
        // The event first, the client after it: on every early return below the client, the
        // later local, is released before the event it was handed — tidiness, since the client
        // holds a handle of its own to the event (`WaitEvent`'s `Drop`).
        let event = WaitEvent::new()?;
        let client = device.client()?;
        let wave = format.to_wave_format();
        // SAFETY: a fresh client; `wave` is a local that outlives the call.
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
                    | HIDDEN,
                RENDER_BUFFER_HNS,
                0,
                (&raw const wave).cast::<WAVEFORMATEX>(),
                None,
            )
        }?;
        // SAFETY: the client was initialised event-driven, and takes a handle of its own to the
        // event: closing `event`'s is no matter to it (`WaitEvent`'s `Drop`).
        unsafe { client.SetEventHandle(event.0) }?;
        // SAFETY: the client is initialised.
        let buffer = unsafe { client.GetBufferSize() }? as usize;
        let mut period = 0_i64;
        // SAFETY: as above; `period` is a local.
        unsafe { client.GetDevicePeriod(Some(&raw mut period), None) }?;
        // SAFETY: as above.
        let render = unsafe { client.GetService::<IAudioRenderClient>() }?;
        Ok(Self {
            render,
            client,
            event,
            buffer,
            period: format.frames_in(period).max(1),
            block_align: format.block_align(),
        })
    }

    pub(crate) const fn event(&self) -> &WaitEvent {
        &self.event
    }

    /// The buffer's size, in frames.
    pub(crate) const fn buffer(&self) -> usize {
        self.buffer
    }

    /// The frames the engine takes each time it wakes the stream.
    pub(crate) const fn period(&self) -> usize {
        self.period
    }

    /// Frames written and not yet played.
    ///
    /// # Errors
    /// The `HRESULT` of a stream that has failed.
    #[allow(unsafe_code)]
    pub(crate) fn padding(&self) -> windows_core::Result<usize> {
        // SAFETY: the client is alive.
        unsafe { self.client.GetCurrentPadding() }.map(|frames| frames as usize)
    }

    /// Write `frames` frames, filled by `fill` as little-endian `f32` bytes.
    ///
    /// Real-time safe: two calls into WASAPI and the closure.
    ///
    /// # Errors
    /// The `HRESULT` of a stream that has failed, or of a write past the free space.
    #[allow(unsafe_code)]
    pub(crate) fn write(
        &self,
        frames: usize,
        fill: impl FnOnce(&mut [u8]),
    ) -> windows_core::Result<()> {
        let Ok(count) = u32::try_from(frames) else {
            return Err(windows::Win32::Foundation::E_INVALIDARG.into());
        };
        if count == 0 {
            return Ok(());
        }
        // SAFETY: the render client is alive; the buffer returned holds `frames` frames and is
        // valid until the release below, and the slice made of it does not outlive this call.
        unsafe {
            let data = self.render.GetBuffer(count)?;
            if data.is_null() {
                return self.render.ReleaseBuffer(0, 0);
            }
            fill(std::slice::from_raw_parts_mut(
                data,
                frames * self.block_align,
            ));
            self.render.ReleaseBuffer(count, 0)
        }
    }

    #[allow(unsafe_code)]
    pub(crate) fn start(&self) -> windows_core::Result<()> {
        // SAFETY: the client is initialised and alive.
        unsafe { self.client.Start() }
    }

    #[allow(unsafe_code)]
    pub(crate) fn stop(&self) {
        // SAFETY: as above; a stream already stopped answers `S_FALSE`.
        let _ = unsafe { self.client.Stop() };
    }
}

// ---------------------------------------------------------------------------------------------
// The default endpoints
// ---------------------------------------------------------------------------------------------

/// The system's default-device policy: `crossfx_policy`'s `IPolicyConfig` wrapper (that crate's
/// docs), shared with the driver helper, under this module's roles and mix formats.
pub(crate) struct PolicyConfig(crossfx_policy::PolicyConfig);

impl PolicyConfig {
    /// # Errors
    /// When the class is not there, or does not have the interface — a Windows that changed it.
    pub(crate) fn new() -> windows_core::Result<Self> {
        crossfx_policy::PolicyConfig::new().map(Self)
    }

    /// Make the endpoint `id` the default of its direction for `role`.
    ///
    /// # Errors
    /// The `HRESULT` the policy refused with.
    pub(crate) fn set_default(&self, id: &str, role: Role) -> windows_core::Result<()> {
        self.0.set_default(id, self::role(role))
    }

    /// The mix format of the endpoint `id`, read through the policy: what the live check holds
    /// to `IAudioClient::GetMixFormat` to prove the class and the vtable right without changing
    /// anything.
    ///
    /// # Errors
    /// The `HRESULT` the policy answered with.
    pub(crate) fn mix_format(&self, id: &str) -> windows_core::Result<MixFormat> {
        let format = self.0.mix_format(id)?;
        Ok(MixFormatPtr(format.into_raw()).read())
    }
}

// ---------------------------------------------------------------------------------------------
// Processes
// ---------------------------------------------------------------------------------------------

/// A handle closed when dropped.
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: a handle this module opened and owns, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// This process's ID.
#[allow(unsafe_code)]
pub(crate) fn own_pid() -> u32 {
    // SAFETY: no arguments, no failure.
    unsafe { GetCurrentProcessId() }
}

/// The full path of the image process `pid` runs, as `QueryFullProcessImageNameW` gives it; `None`
/// when it cannot be read — a protected process, one that has exited.
#[allow(unsafe_code)]
pub(crate) fn process_image(pid: u32) -> Option<String> {
    // SAFETY: no handle is inherited; a failure is an error, not a handle.
    let process =
        OwnedHandle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?);
    let mut path = [0_u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: `path` is a local buffer of `length` characters, which the call fills and updates.
    unsafe {
        QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &raw mut length,
        )
    }
    .ok()?;
    path.get(..length as usize).map(String::from_utf16_lossy)
}

/// A process watched for its end: a handle that can be waited on, which also keeps the process's
/// ID from being given to another while it is held. What the original FxSound is watched with once
/// it has been found, so that its exit is seen without taking the process list again.
pub(crate) struct ProcessWatch(OwnedHandle);

impl ProcessWatch {
    /// Watch process `pid`; `None` when it cannot be opened for that — it has exited, or is
    /// another user's.
    #[allow(unsafe_code)]
    pub(crate) fn open(pid: u32) -> Option<Self> {
        // SAFETY: no handle is inherited; a failure is an error, not a handle.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.ok()?;
        Some(Self(OwnedHandle(handle)))
    }

    /// Whether the process has ended — or can no longer be waited on, which is taken for the same.
    #[allow(unsafe_code)]
    pub(crate) fn has_exited(&self) -> bool {
        // SAFETY: the handle is alive (owned by `self`); a wait of no time.
        (unsafe { WaitForSingleObject(self.0.0, 0) }) != WAIT_TIMEOUT
    }
}

/// Every running process, by ID and executable name, with the image path of those that are
/// called `FxSound.exe` ([`original::IMAGE_NAME`]): what [`original::find`] looks among. Empty
/// when the snapshot cannot be taken.
#[allow(unsafe_code)]
pub(crate) fn processes() -> Vec<Process> {
    // SAFETY: a snapshot of every process; a failure is an error, not a handle.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return Vec::new();
    };
    let snapshot = OwnedHandle(snapshot);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    // SAFETY: `entry` is a local whose `dwSize` says how large it is, as the call requires.
    let mut more = unsafe { Process32FirstW(snapshot.0, &raw mut entry) }.is_ok();
    while more {
        let name = &entry.szExeFile;
        let length = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        let exe = String::from_utf16_lossy(&name[..length]);
        let pid = entry.th32ProcessID;
        let image = (exe.to_lowercase() == original::IMAGE_NAME)
            .then(|| process_image(pid))
            .flatten();
        found.push(Process { pid, exe, image });
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot.0, &raw mut entry) }.is_ok();
    }
    found
}

/// Every running process with its parent, for the PC-sound isolation (`super::pc_mix::decide`):
/// `None` when the snapshot cannot be taken: the caller must fail closed.
#[allow(unsafe_code)]
pub(crate) fn process_snapshot() -> Option<Vec<crate::pc_mix::ProcessInfo>> {
    // SAFETY: a snapshot of every process; a failure is an error, not a handle.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
    let snapshot = OwnedHandle(snapshot);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    // SAFETY: `entry` is a local whose `dwSize` says how large it is, as the call requires.
    let mut more = unsafe { Process32FirstW(snapshot.0, &raw mut entry) }.is_ok();
    while more {
        let name = &entry.szExeFile;
        let length = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        let exe = String::from_utf16_lossy(&name[..length]);
        found.push(crate::pc_mix::ProcessInfo {
            pid: entry.th32ProcessID,
            parent: entry.th32ParentProcessID,
            exe,
        });
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot.0, &raw mut entry) }.is_ok();
    }
    (!found.is_empty()).then_some(found)
}

/// The executable's file name of `pid`, read cheaply: `QueryFullProcessImageNameW` first, then
/// the process list.
fn exe_name_of(pid: u32) -> Option<String> {
    if let Some(image) = process_image(pid) {
        let name = image.rsplit(['\\', '/']).next().unwrap_or_default().trim();
        if !name.is_empty() {
            return Some(name.to_owned());
        }
    }
    processes()
        .into_iter()
        .find(|process| process.pid == pid)
        .map(|process| process.exe)
}

/// The process whose window is in front (item 3.6, design S §2.4): `GetForegroundWindow`'s PID;
/// for an `ApplicationFrameHost.exe` window, the PID of its child window (the hosted application).
/// `None` when there is no foreground window or its process cannot be read.
#[allow(unsafe_code)]
pub(crate) fn foreground_pid() -> Option<u32> {
    // SAFETY: no arguments; a null handle when there is no foreground window.
    let window = unsafe { GetForegroundWindow() };
    if window.0.is_null() {
        return None;
    }
    let mut pid = 0_u32;
    // SAFETY: `window` is a window handle Windows returned; the out-pointer is a local.
    unsafe { GetWindowThreadProcessId(window, Some(&raw mut pid)) };
    if pid == 0 {
        return None;
    }
    if exe_name_of(pid).is_some_and(|name| name.eq_ignore_ascii_case("ApplicationFrameHost.exe")) {
        return child_window_pid(window, pid).or(Some(pid));
    }
    Some(pid)
}

/// The PID of the first child window of `parent` owned by another process: for a UWP app's window
/// hosted by `ApplicationFrameHost.exe`, its real application process.
#[allow(unsafe_code)]
fn child_window_pid(parent: HWND, host_pid: u32) -> Option<u32> {
    struct Search {
        host_pid: u32,
        found: Option<u32>,
    }
    unsafe extern "system" fn visit(window: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` is the `&mut Search` passed below, alive for the enumeration.
        let search = unsafe { &mut *(lparam.0 as *mut Search) };
        let mut pid = 0_u32;
        // SAFETY: `window` is a child window handle Windows hands over; out-pointer is a local.
        unsafe { GetWindowThreadProcessId(window, Some(&raw mut pid)) };
        if pid != 0 && pid != search.host_pid {
            search.found = Some(pid);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut search = Search {
        host_pid,
        found: None,
    };
    // SAFETY: `parent` is alive; `visit` writes only into `search`, which outlives the call.
    let _ = unsafe {
        EnumChildWindows(
            Some(parent),
            Some(visit),
            LPARAM((&raw mut search) as isize),
        )
    };
    search.found
}

/// Whether `error` is a stream's device going away under it (`AUDCLNT_E_DEVICE_INVALIDATED`,
/// `AUDCLNT_E_RESOURCES_INVALIDATED`) or not being there ([`E_NOTFOUND`]): a reason to read the
/// endpoints again and choose afresh, not a failure to report.
pub(crate) fn is_device_gone(error: &windows_core::Error) -> bool {
    use windows::Win32::Media::Audio::{
        AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_RESOURCES_INVALIDATED,
    };
    let code = error.code();
    code == AUDCLNT_E_DEVICE_INVALIDATED
        || code == AUDCLNT_E_RESOURCES_INVALIDATED
        || code == E_NOTFOUND
}

/// Whether `error` is the audio service having gone (`AUDCLNT_E_SERVICE_NOT_RUNNING`, or the RPC
/// to it broken): the Windows face of PipeWire's socket closing (`docs/spec/12-audio-io.md` §22).
pub(crate) fn is_service_gone(error: &windows_core::Error) -> bool {
    use windows::Win32::Media::Audio::AUDCLNT_E_SERVICE_NOT_RUNNING;
    /// `RPC_E_DISCONNECTED`: the object's server went away.
    const RPC_E_DISCONNECTED: HRESULT = HRESULT(0x8001_0108_u32 as i32);
    /// `HRESULT_FROM_WIN32(RPC_S_SERVER_UNAVAILABLE)`.
    const RPC_S_SERVER_UNAVAILABLE: HRESULT = HRESULT(0x8007_06BA_u32 as i32);
    let code = error.code();
    code == AUDCLNT_E_SERVICE_NOT_RUNNING
        || code == RPC_E_DISCONNECTED
        || code == RPC_S_SERVER_UNAVAILABLE
}

/// Whether `error` is the format being refused.
pub(crate) fn is_format_refused(error: &windows_core::Error) -> bool {
    use windows::Win32::Media::Audio::AUDCLNT_E_UNSUPPORTED_FORMAT;
    error.code() == AUDCLNT_E_UNSUPPORTED_FORMAT
}

/// Whether `error` is the device being held by another application in exclusive mode.
pub(crate) fn is_device_in_use(error: &windows_core::Error) -> bool {
    in_use_code(error.code())
}

/// How a failed temporary RAW measurement open reports: a refused RAW property or stream is
/// [`CaptureError::RawUnsupported`] (the engine refuses `MicNotRaw`), an exclusive hold is
/// [`CaptureError::Busy`]; never a processed fallback.
fn measurement_open_error<E>(
    error: RawRefusal<E>,
    in_use: impl Fn(&E) -> bool,
) -> crate::measure_capture::CaptureError {
    use crate::measure_capture::CaptureError;
    match error {
        RawRefusal::Properties(_) => CaptureError::RawUnsupported,
        RawRefusal::Open(error) if in_use(&error) => CaptureError::Busy,
        RawRefusal::Open(_) => CaptureError::RawUnsupported,
    }
}

/// Whether `code` is `AUDCLNT_E_DEVICE_IN_USE`.
fn in_use_code(code: windows_core::HRESULT) -> bool {
    use windows::Win32::Media::Audio::AUDCLNT_E_DEVICE_IN_USE;
    code == AUDCLNT_E_DEVICE_IN_USE
}

/// Whether a capture stream whose event-driven `Initialize` failed with `error` is tried again
/// polled, on a second client: for any reason but the device being held exclusively (the driver
/// design §4.6, item 2), which a second client would only meet again.
fn polls_after(error: &windows_core::Error) -> bool {
    !in_use_code(error.code())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_says_how_long_ago_or_how_far_ahead_and_never_by_more_than_a_second() {
        let now = 1_812_125_007_427_i128;
        let age = |stamp: i128| stamp_age(now, u64::try_from(stamp).expect("a stamp"));
        assert_eq!(age(now), Some(0.0));
        assert!(age(now - 100_000).is_some_and(|age| (age - 0.01).abs() < 1e-12));
        assert!(age(now + 359_000).is_some_and(|age| (age + 0.035_9).abs() < 1e-12));
        assert!(age(now - 10_000_000).is_some() && age(now + 10_000_000).is_some());
        assert_eq!(age(now - 10_000_001), None);
        assert_eq!(age(now + 10_000_001), None);
        assert_eq!(age(0), None);
        assert_eq!(stamp_age(5, 0), None);
        assert_eq!(stamp_age(5, u64::MAX), None);
    }

    #[test]
    fn a_volume_is_its_level_as_an_amplitude_and_nothing_when_muted_or_at_the_bottom() {
        assert_eq!(gain_of(false, 1.0, 0.0), 1.0);
        assert!((gain_of(false, 0.5, -6.0) - 0.501).abs() < 1e-3);
        assert_eq!(gain_of(true, 1.0, 0.0), 0.0, "muted");
        assert_eq!(gain_of(false, 0.0, -96.0), 0.0, "the slider at the bottom");
        assert_eq!(gain_of(false, f32::NAN, 0.0), 0.0);
        assert_eq!(gain_of(false, 1.0, f32::NEG_INFINITY), 0.0);
        assert_eq!(gain_of(false, 1.0, 6.0), 1.0, "never above unity");
    }

    /// T-U13, the polled-fallback rule on its own (the driver design §4.6, item 2): a second,
    /// polled client only after an event-mode refusal for another reason than the exclusive hold.
    #[test]
    fn a_capture_stream_is_polled_after_any_refusal_but_an_exclusive_hold() {
        use windows::Win32::Media::Audio::{
            AUDCLNT_E_DEVICE_IN_USE, AUDCLNT_E_EVENTHANDLE_NOT_EXPECTED,
            AUDCLNT_E_UNSUPPORTED_FORMAT,
        };
        let held = windows_core::Error::from(AUDCLNT_E_DEVICE_IN_USE);
        assert!(is_device_in_use(&held));
        assert!(!polls_after(&held), "held: no second client");
        for other in [
            windows_core::Error::from(AUDCLNT_E_UNSUPPORTED_FORMAT),
            windows_core::Error::from(AUDCLNT_E_EVENTHANDLE_NOT_EXPECTED),
            windows_core::Error::from(windows::Win32::Foundation::E_INVALIDARG),
        ] {
            assert!(!is_device_in_use(&other));
            assert!(polls_after(&other), "{other}: polled on a second client");
        }
    }

    /// The pure filters of presets by application (item 3.6, design S §2.2): own process, PID 0,
    /// system sounds and another Windows session are left out; an unreadable session counts as
    /// this session's, as in `running_among`.
    #[test]
    fn a_session_is_considered_an_application_of_this_windows_session_only() {
        assert!(session_is_foreign_app(false, 100, 7, Some(1), Some(1)));
        assert!(
            session_is_foreign_app(false, 100, 7, Some(1), None),
            "unreadable session belongs to ours"
        );
        assert!(session_is_foreign_app(false, 100, 7, None, Some(2)));
        assert!(
            !session_is_foreign_app(true, 100, 7, Some(1), Some(1)),
            "system sounds"
        );
        assert!(
            !session_is_foreign_app(false, 0, 7, Some(1), Some(1)),
            "PID 0"
        );
        assert!(
            !session_is_foreign_app(false, 7, 7, Some(1), Some(1)),
            "CrossFX itself"
        );
        assert!(
            !session_is_foreign_app(false, 100, 7, Some(1), Some(2)),
            "another Windows logon session"
        );
    }

    #[test]
    fn a_raw_measurement_open_refusal_maps_property_refusals_to_raw_unsupported_and_holds_to_busy()
    {
        use crate::measure_capture::CaptureError;
        assert_eq!(
            measurement_open_error(RawRefusal::Properties("E_NOINTERFACE"), |_: &&str| false),
            CaptureError::RawUnsupported,
            "property refusal is non-RAW, never NoCapture"
        );
        assert_eq!(
            measurement_open_error(RawRefusal::Open("unsupported"), |_: &&str| false),
            CaptureError::RawUnsupported
        );
        assert_eq!(
            measurement_open_error(RawRefusal::Open("held"), |error: &&str| *error == "held"),
            CaptureError::Busy
        );
    }

    #[test]
    fn a_wide_string_ends_in_its_nul() {
        assert_eq!(wide("ab"), [97, 98, 0]);
        assert_eq!(wide(""), [0]);
        assert_eq!(*wide("Ж").first().expect("a character"), 0x0416);
    }
}

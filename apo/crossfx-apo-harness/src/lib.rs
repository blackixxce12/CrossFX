//! Integration harness for `crossfx-apo` (design rev 4): COM aggregation, format negotiation,
//! `Initialize` + CAPX property stores, DEFAULT-only processing, zero allocations in
//! `APOProcess`, the watcher poll path, lease expiry and fail-closed malformed blobs.

#![allow(non_snake_case)]

#[cfg(test)]
mod tests {
    use core::ffi::c_void;
    use core::mem::{ManuallyDrop, size_of};
    use core::ptr::null_mut;
    use core::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use crossfx_apo::{
        CLSID_CROSSFX_RENDER_APO, DllCanUnloadNow, DllGetClassObject, crossfx_apo_arm_fault,
        crossfx_apo_context_key_add, crossfx_apo_context_keys_clear,
        crossfx_apo_context_keys_reset, crossfx_apo_disable_watcher, crossfx_apo_live_objects,
        crossfx_apo_thread_allocs,
    };
    use crossfx_core::apo::{
        APO_CONTEXT_GUID, APO_CONTEXT_GUID_U128, APO_DISCOVERY_GUID_U128, APO_HEARTBEAT_PID,
        APO_LEASE_MS, APO_METERS_PID, APO_PARAMS_FMTID_U128, APO_PARAMS_PID, ApoAckState,
        ApoControlBlob, MODE_COMMUNICATIONS_U128, MODE_DEFAULT_U128, MODE_MEDIA_U128,
        MODE_MOVIE_U128, MODE_RAW_U128, decode_apo_blob, decode_apo_heartbeat, decode_apo_meters,
        encode_apo_blob,
    };
    use crossfx_core::messages::{DspParams, ModeReverb};
    use crossfx_dsp::Engine;
    use windows::Win32::Foundation::{
        CLASS_E_NOAGGREGATION, E_INVALIDARG, E_NOINTERFACE, HANDLE, PROPERTYKEY, S_FALSE, S_OK,
    };
    use windows::Win32::Media::Audio::Apo::{
        APO_BUFFER_FLAGS, APO_CONNECTION_BUFFER_TYPE_ALLOCATED, APO_CONNECTION_DESCRIPTOR,
        APO_CONNECTION_PROPERTY, APO_NOTIFICATION,
        APO_NOTIFICATION_TYPE_SYSTEM_EFFECTS_PROPERTY_CHANGE, APOInitBaseStruct,
        APOInitSystemEffects, APOInitSystemEffects2, APOInitSystemEffects3,
        AUDIO_SYSTEMEFFECT_STATE_OFF, AUDIO_SYSTEMEFFECT_STATE_ON,
        AUDIO_SYSTEMEFFECTS_PROPERTY_CHANGE_NOTIFICATION, BUFFER_SILENT, BUFFER_VALID,
        IAudioMediaType, IAudioMediaType_Impl, IAudioProcessingObject,
        IAudioProcessingObjectConfiguration, IAudioProcessingObjectNotifications,
        IAudioProcessingObjectRT, IAudioSystemEffects, IAudioSystemEffects2, IAudioSystemEffects3,
        UNCOMPRESSEDAUDIOFORMAT,
    };
    use windows::Win32::Media::Audio::{
        AUDIO_SYSTEMEFFECTS_PROPERTYSTORE_TYPE_USER, IAudioSystemEffectsPropertyStore,
        IAudioSystemEffectsPropertyStore_Impl, IMMDevice, IMMDevice_Impl, IMMDeviceCollection,
        IMMDeviceCollection_Impl, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0,
    };
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{CLSCTX, CoTaskMemAlloc, CoTaskMemFree, IClassFactory, STGM};
    use windows::Win32::System::Variant::{VT_BLOB, VT_CLSID};
    use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, IPropertyStore_Impl};
    use windows_core::{BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PWSTR, implement};

    const SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x0000_0003_0000_0010_8000_00aa_0038_9b71);
    const SUBTYPE_PCM: GUID = GUID::from_u128(0x0000_0001_0000_0010_8000_00aa_0038_9b71);
    const CONTEXT_GUID: GUID = GUID::from_u128(APO_CONTEXT_GUID_U128);
    const DISCOVERY_GUID: GUID = GUID::from_u128(APO_DISCOVERY_GUID_U128);
    const MODE_DEFAULT: GUID = GUID::from_u128(MODE_DEFAULT_U128);
    const MODE_MEDIA: GUID = GUID::from_u128(MODE_MEDIA_U128);
    const MODE_MOVIE: GUID = GUID::from_u128(MODE_MOVIE_U128);
    const MODE_COMMUNICATIONS: GUID = GUID::from_u128(MODE_COMMUNICATIONS_U128);
    const MODE_RAW: GUID = GUID::from_u128(MODE_RAW_U128);
    const PARAMS_FMTID: GUID = GUID::from_u128(APO_PARAMS_FMTID_U128);
    static RENDER_CLSID: GUID = CLSID_CROSSFX_RENDER_APO;
    static TEST_SERIAL: Mutex<()> = Mutex::new(());

    fn now_ft() -> u64 {
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let unix_100ns = since
            .as_secs()
            .saturating_mul(10_000_000)
            .saturating_add(u64::from(since.subsec_nanos()) / 100);
        unix_100ns.saturating_add(116_444_736_000_000_000)
    }

    fn blob_bytes(engaged: bool, generation: u32, params: DspParams) -> Vec<u8> {
        let blob = ApoControlBlob {
            engaged,
            generation,
            renewed_at: if engaged { now_ft() } else { 32 },
            lease_ms: if engaged { APO_LEASE_MS } else { 0 },
            params,
            ..ApoControlBlob::default()
        };
        encode_apo_blob(&blob)
    }

    #[implement(IAudioMediaType)]
    struct FakeMediaType {
        wfx: WAVEFORMATEXTENSIBLE,
        fmt: UNCOMPRESSEDAUDIOFORMAT,
    }

    impl FakeMediaType {
        fn float32(channels: u32, rate: u32) -> IAudioMediaType {
            Self::make(SUBTYPE_IEEE_FLOAT, 32, channels, rate)
        }
        fn pcm16(channels: u32, rate: u32) -> IAudioMediaType {
            Self::make(SUBTYPE_PCM, 16, channels, rate)
        }
        fn make(subtype: GUID, bits: u16, channels: u32, rate: u32) -> IAudioMediaType {
            let align = (u32::from(bits) / 8 * channels) as u16;
            let wfx = WAVEFORMATEXTENSIBLE {
                Format: WAVEFORMATEX {
                    wFormatTag: 0xFFFE,
                    nChannels: channels as u16,
                    nSamplesPerSec: rate,
                    nAvgBytesPerSec: rate * u32::from(align),
                    nBlockAlign: align,
                    wBitsPerSample: bits,
                    cbSize: 22,
                },
                Samples: WAVEFORMATEXTENSIBLE_0 {
                    wValidBitsPerSample: bits,
                },
                dwChannelMask: if channels == 2 { 0x3 } else { 0 },
                SubFormat: subtype,
            };
            let fmt = UNCOMPRESSEDAUDIOFORMAT {
                guidFormatType: subtype,
                dwSamplesPerFrame: channels,
                dwBytesPerSampleContainer: u32::from(bits) / 8,
                dwValidBitsPerSample: u32::from(bits),
                fFramesPerSecond: rate as f32,
                dwChannelMask: if channels == 2 { 0x3 } else { 0 },
            };
            Self { wfx, fmt }.into()
        }
    }

    impl IAudioMediaType_Impl for FakeMediaType_Impl {
        fn IsCompressedFormat(&self) -> windows_core::Result<BOOL> {
            Ok(BOOL(0))
        }
        fn IsEqual(&self, _other: windows_core::Ref<IAudioMediaType>) -> windows_core::Result<u32> {
            Ok(0)
        }
        fn GetAudioFormat(&self) -> *mut WAVEFORMATEX {
            &raw const self.wfx.Format as *mut WAVEFORMATEX
        }
        fn GetUncompressedAudioFormat(
            &self,
            out: *mut UNCOMPRESSEDAUDIOFORMAT,
        ) -> windows_core::Result<()> {
            unsafe { *out = self.fmt };
            Ok(())
        }
    }

    #[derive(Default)]
    struct StoreState {
        user_blob: Option<Vec<u8>>,
        volatile_heartbeat: Option<Vec<u8>>,
        volatile_meters: Option<Vec<u8>>,
    }

    #[implement(IPropertyStore)]
    struct FakePropertyStore {
        volatile: bool,
        state: Arc<Mutex<StoreState>>,
    }

    impl IPropertyStore_Impl for FakePropertyStore_Impl {
        fn GetCount(&self) -> windows_core::Result<u32> {
            Ok(1)
        }
        fn GetAt(&self, _iprop: u32, pkey: *mut PROPERTYKEY) -> windows_core::Result<()> {
            unsafe {
                *pkey = PROPERTYKEY {
                    fmtid: PARAMS_FMTID,
                    pid: if self.volatile {
                        APO_HEARTBEAT_PID
                    } else {
                        APO_PARAMS_PID
                    },
                };
            }
            Ok(())
        }
        fn GetValue(&self, key: *const PROPERTYKEY) -> windows_core::Result<PROPVARIANT> {
            let key = unsafe { &*key };
            let state = self.state.lock().unwrap();
            let bytes = if !self.volatile && key.fmtid == PARAMS_FMTID && key.pid == APO_PARAMS_PID
            {
                state.user_blob.as_deref()
            } else if self.volatile && key.fmtid == PARAMS_FMTID && key.pid == APO_HEARTBEAT_PID {
                state.volatile_heartbeat.as_deref()
            } else if self.volatile && key.fmtid == PARAMS_FMTID && key.pid == APO_METERS_PID {
                state.volatile_meters.as_deref()
            } else {
                None
            };
            let mut pv = PROPVARIANT::default();
            if let Some(data) = bytes {
                unsafe {
                    let mem = CoTaskMemAlloc(data.len()) as *mut u8;
                    assert!(!mem.is_null());
                    core::ptr::copy_nonoverlapping(data.as_ptr(), mem, data.len());
                    (*pv.Anonymous.Anonymous).vt = VT_BLOB;
                    (*pv.Anonymous.Anonymous).Anonymous.blob.cbSize = data.len() as u32;
                    (*pv.Anonymous.Anonymous).Anonymous.blob.pBlobData = mem;
                }
            }
            Ok(pv)
        }
        fn SetValue(
            &self,
            key: *const PROPERTYKEY,
            propvar: *const PROPVARIANT,
        ) -> windows_core::Result<()> {
            let key = unsafe { &*key };
            let pv = unsafe { &*propvar };
            let inner = unsafe { &*pv.Anonymous.Anonymous };
            if inner.vt == VT_BLOB {
                let blob = unsafe { inner.Anonymous.blob };
                let slice =
                    unsafe { core::slice::from_raw_parts(blob.pBlobData, blob.cbSize as usize) };
                let mut state = self.state.lock().unwrap();
                if self.volatile && key.fmtid == PARAMS_FMTID && key.pid == APO_HEARTBEAT_PID {
                    state.volatile_heartbeat = Some(slice.to_vec());
                } else if self.volatile && key.fmtid == PARAMS_FMTID && key.pid == APO_METERS_PID {
                    state.volatile_meters = Some(slice.to_vec());
                } else if !self.volatile && key.fmtid == PARAMS_FMTID && key.pid == APO_PARAMS_PID {
                    state.user_blob = Some(slice.to_vec());
                }
            }
            Ok(())
        }
        fn Commit(&self) -> windows_core::Result<()> {
            Ok(())
        }
    }

    #[implement(IAudioSystemEffectsPropertyStore)]
    struct FakeFxPropertyStore {
        state: Arc<Mutex<StoreState>>,
    }

    impl IAudioSystemEffectsPropertyStore_Impl for FakeFxPropertyStore_Impl {
        fn OpenDefaultPropertyStore(&self, _stgm: u32) -> windows_core::Result<IPropertyStore> {
            Ok(FakePropertyStore {
                volatile: false,
                state: Arc::clone(&self.state),
            }
            .into())
        }
        fn OpenUserPropertyStore(&self, _stgm: u32) -> windows_core::Result<IPropertyStore> {
            Ok(FakePropertyStore {
                volatile: false,
                state: Arc::clone(&self.state),
            }
            .into())
        }
        fn OpenVolatilePropertyStore(&self, _stgm: u32) -> windows_core::Result<IPropertyStore> {
            Ok(FakePropertyStore {
                volatile: true,
                state: Arc::clone(&self.state),
            }
            .into())
        }
        fn ResetUserPropertyStore(&self) -> windows_core::Result<()> {
            Ok(())
        }
        fn ResetVolatilePropertyStore(&self) -> windows_core::Result<()> {
            Ok(())
        }
        fn RegisterPropertyChangeNotification(
            &self,
            _cb: windows_core::Ref<
                windows::Win32::Media::Audio::IAudioSystemEffectsPropertyChangeNotificationClient,
            >,
        ) -> windows_core::Result<()> {
            Ok(())
        }
        fn UnregisterPropertyChangeNotification(
            &self,
            _cb: windows_core::Ref<
                windows::Win32::Media::Audio::IAudioSystemEffectsPropertyChangeNotificationClient,
            >,
        ) -> windows_core::Result<()> {
            Ok(())
        }
    }

    #[implement(IMMDevice)]
    struct FakeDevice {
        id: &'static str,
        store: Arc<Mutex<StoreState>>,
    }

    impl IMMDevice_Impl for FakeDevice_Impl {
        fn Activate(
            &self,
            iid: *const GUID,
            _clsctx: CLSCTX,
            activation_params: *const PROPVARIANT,
            ppinterface: *mut *mut c_void,
        ) -> windows_core::Result<()> {
            unsafe {
                if *iid == IAudioSystemEffectsPropertyStore::IID {
                    assert!(!activation_params.is_null());
                    let inner = &*(*activation_params).Anonymous.Anonymous;
                    assert_eq!(inner.vt, VT_CLSID);
                    assert_eq!(*inner.Anonymous.puuid, CONTEXT_GUID);
                    let fx: IAudioSystemEffectsPropertyStore = FakeFxPropertyStore {
                        state: Arc::clone(&self.store),
                    }
                    .into();
                    *ppinterface = fx.into_raw();
                    Ok(())
                } else {
                    *ppinterface = null_mut();
                    Err(E_NOINTERFACE.into())
                }
            }
        }
        fn OpenPropertyStore(&self, _stgm: STGM) -> windows_core::Result<IPropertyStore> {
            Err(E_NOINTERFACE.into())
        }
        fn GetId(&self) -> windows_core::Result<PWSTR> {
            let units: Vec<u16> = self.id.encode_utf16().chain(core::iter::once(0)).collect();
            unsafe {
                let p = CoTaskMemAlloc(units.len() * 2) as *mut u16;
                core::ptr::copy_nonoverlapping(units.as_ptr(), p, units.len());
                Ok(PWSTR(p))
            }
        }
        fn GetState(&self) -> windows_core::Result<windows::Win32::Media::Audio::DEVICE_STATE> {
            Ok(windows::Win32::Media::Audio::DEVICE_STATE_ACTIVE)
        }
    }

    #[implement(IMMDeviceCollection)]
    struct FakeCollection {
        items: Vec<(&'static str, Arc<Mutex<StoreState>>)>,
    }

    impl IMMDeviceCollection_Impl for FakeCollection_Impl {
        fn GetCount(&self) -> windows_core::Result<u32> {
            Ok(self.items.len() as u32)
        }
        fn Item(&self, ndevice: u32) -> windows_core::Result<IMMDevice> {
            let (id, store) = self.items.get(ndevice as usize).ok_or(E_INVALIDARG)?;
            Ok(FakeDevice {
                id,
                store: Arc::clone(store),
            }
            .into())
        }
    }

    #[repr(C)]
    struct OuterAggregator {
        vtbl: *const IUnknown_Vtbl,
        rc: AtomicU32,
        inner: *mut c_void,
    }

    static VT_OUTER: IUnknown_Vtbl = IUnknown_Vtbl {
        QueryInterface: outer_qi,
        AddRef: outer_add_ref,
        Release: outer_release,
    };

    unsafe extern "system" fn outer_qi(
        this: *mut c_void,
        iid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        let me = this.cast::<OuterAggregator>();
        unsafe {
            if *iid == IUnknown::IID {
                (*me).rc.fetch_add(1, Ordering::Relaxed);
                *ppv = this;
                S_OK
            } else if !(*me).inner.is_null() {
                let v = *((*me).inner as *const *const IUnknown_Vtbl);
                ((*v).QueryInterface)((*me).inner, iid, ppv)
            } else {
                *ppv = null_mut();
                E_NOINTERFACE
            }
        }
    }
    unsafe extern "system" fn outer_add_ref(this: *mut c_void) -> u32 {
        unsafe {
            (*(this.cast::<OuterAggregator>()))
                .rc
                .fetch_add(1, Ordering::Relaxed)
                + 1
        }
    }
    unsafe extern "system" fn outer_release(this: *mut c_void) -> u32 {
        let me = this.cast::<OuterAggregator>();
        let prev = unsafe { (*me).rc.fetch_sub(1, Ordering::AcqRel) };
        if prev == 1 {
            unsafe {
                if !(*me).inner.is_null() {
                    let v = *((*me).inner as *const *const IUnknown_Vtbl);
                    ((*v).Release)((*me).inner);
                }
                drop(Box::from_raw(me));
            }
            0
        } else {
            prev - 1
        }
    }

    fn get_factory() -> IClassFactory {
        let mut raw = null_mut();
        let hr = unsafe {
            DllGetClassObject(&raw const RENDER_CLSID, &IClassFactory::IID, &raw mut raw)
        };
        assert_eq!(hr, S_OK);
        unsafe { IClassFactory::from_raw(raw) }
    }

    fn create_aggregated() -> *mut OuterAggregator {
        let factory = get_factory();
        let outer = Box::into_raw(Box::new(OuterAggregator {
            vtbl: &VT_OUTER,
            rc: AtomicU32::new(1),
            inner: null_mut(),
        }));
        let mut bad = null_mut();
        let hr_bad = unsafe {
            (factory.vtable().CreateInstance)(
                factory.as_raw(),
                outer.cast::<c_void>(),
                &IAudioProcessingObject::IID,
                &raw mut bad,
            )
        };
        assert_eq!(hr_bad, CLASS_E_NOAGGREGATION);
        let mut inner = null_mut();
        let hr = unsafe {
            (factory.vtable().CreateInstance)(
                factory.as_raw(),
                outer.cast::<c_void>(),
                &IUnknown::IID,
                &raw mut inner,
            )
        };
        assert_eq!(hr, S_OK);
        unsafe { (*outer).inner = inner };
        outer
    }

    fn qi_from_outer<I: Interface>(outer: *mut OuterAggregator) -> I {
        let mut p = null_mut();
        let hr = unsafe { outer_qi(outer.cast::<c_void>(), &I::IID, &raw mut p) };
        assert_eq!(hr, S_OK, "QI failed");
        unsafe { I::from_raw(p) }
    }

    struct Fixture {
        outer: *mut OuterAggregator,
        apo: IAudioProcessingObject,
        cfg: IAudioProcessingObjectConfiguration,
        rt: IAudioProcessingObjectRT,
        notif: IAudioProcessingObjectNotifications,
        store_state: Arc<Mutex<StoreState>>,
        endpoint_id: &'static str,
        fmt: IAudioMediaType,
        in_desc: APO_CONNECTION_DESCRIPTOR,
        out_desc: APO_CONNECTION_DESCRIPTOR,
    }

    /// Test-only hook guard: restores the watcher switch or clears the in-memory context-key set
    /// even on panic.
    struct HooksGuard {
        watcher: bool,
        keys: bool,
    }
    impl HooksGuard {
        fn watcher_disabled() -> Self {
            crossfx_apo_disable_watcher(true);
            Self {
                watcher: true,
                keys: false,
            }
        }
        fn context_keys(keys: &[&str]) -> Self {
            crossfx_apo_context_keys_reset();
            for key in keys {
                let units: Vec<u16> = key.encode_utf16().collect();
                assert!(unsafe { crossfx_apo_context_key_add(units.as_ptr(), units.len()) });
            }
            Self {
                watcher: false,
                keys: true,
            }
        }
    }
    impl Drop for HooksGuard {
        fn drop(&mut self) {
            if self.watcher {
                crossfx_apo_disable_watcher(false);
            }
            if self.keys {
                crossfx_apo_context_keys_clear();
            }
        }
    }

    /// Publish a fresh user blob to the object through `HandleNotification` (the watcher's
    /// registry notification path, deterministic without polling).
    fn notify_refresh(f: &Fixture) {
        let dev: IMMDevice = FakeDevice {
            id: f.endpoint_id,
            store: Arc::clone(&f.store_state),
        }
        .into();
        let user_store: IPropertyStore = FakePropertyStore {
            volatile: false,
            state: Arc::clone(&f.store_state),
        }
        .into();
        let mut notif_msg = APO_NOTIFICATION {
            r#type: APO_NOTIFICATION_TYPE_SYSTEM_EFFECTS_PROPERTY_CHANGE,
            ..Default::default()
        };
        notif_msg.Anonymous.audioSystemEffectsPropertyChange =
            ManuallyDrop::new(AUDIO_SYSTEMEFFECTS_PROPERTY_CHANGE_NOTIFICATION {
                propertyStore: ManuallyDrop::new(Some(user_store)),
                propertyStoreContext: CONTEXT_GUID,
                propertyStoreType: AUDIO_SYSTEMEFFECTS_PROPERTYSTORE_TYPE_USER,
                endpoint: ManuallyDrop::new(Some(dev.clone())),
                propertyKey: PROPERTYKEY {
                    fmtid: PARAMS_FMTID,
                    pid: APO_PARAMS_PID,
                },
            });
        unsafe { f.notif.HandleNotification(&raw const notif_msg) };
        unsafe {
            core::ptr::drop_in_place(&mut notif_msg.Anonymous.audioSystemEffectsPropertyChange);
        }
        drop(dev);
    }

    #[derive(Clone, Copy)]
    enum InitShape {
        V1,
        V2,
        V3,
    }

    fn make_fixture(ep_id: &'static str, mode: GUID, initial_blob: Option<Vec<u8>>) -> Fixture {
        make_fixture_with_init(ep_id, mode, initial_blob, InitShape::V3)
    }

    fn make_fixture_with_init(
        ep_id: &'static str,
        mode: GUID,
        initial_blob: Option<Vec<u8>>,
        shape: InitShape,
    ) -> Fixture {
        let store_state = Arc::new(Mutex::new(StoreState {
            user_blob: initial_blob,
            ..StoreState::default()
        }));
        let coll: IMMDeviceCollection = FakeCollection {
            items: vec![(ep_id, Arc::clone(&store_state))],
        }
        .into();
        let outer = create_aggregated();
        let apo: IAudioProcessingObject = qi_from_outer(outer);
        let cfg: IAudioProcessingObjectConfiguration = qi_from_outer(outer);
        let rt: IAudioProcessingObjectRT = qi_from_outer(outer);
        let notif: IAudioProcessingObjectNotifications = qi_from_outer(outer);
        match shape {
            InitShape::V3 => {
                let init = APOInitSystemEffects3 {
                    APOInit: APOInitBaseStruct {
                        cbSize: size_of::<APOInitSystemEffects3>() as u32,
                        clsid: RENDER_CLSID,
                    },
                    pAPOEndpointProperties: ManuallyDrop::new(None),
                    pServiceProvider: ManuallyDrop::new(None),
                    pDeviceCollection: ManuallyDrop::new(Some(coll)),
                    nSoftwareIoDeviceInCollection: 0,
                    nSoftwareIoConnectorIndex: 0,
                    AudioProcessingMode: mode,
                    InitializeForDiscoveryOnly: BOOL(0),
                };
                let init_bytes = unsafe {
                    core::slice::from_raw_parts(
                        (&raw const init).cast::<u8>(),
                        size_of::<APOInitSystemEffects3>(),
                    )
                };
                unsafe { apo.Initialize(init_bytes) }.expect("Initialize");
                unsafe {
                    ManuallyDrop::drop(
                        &mut (*(&raw const init as *mut APOInitSystemEffects3)).pDeviceCollection,
                    );
                }
            }
            InitShape::V2 => {
                let init = APOInitSystemEffects2 {
                    APOInit: APOInitBaseStruct {
                        cbSize: size_of::<APOInitSystemEffects2>() as u32,
                        clsid: RENDER_CLSID,
                    },
                    pAPOEndpointProperties: ManuallyDrop::new(None),
                    pAPOSystemEffectsProperties: ManuallyDrop::new(None),
                    pReserved: null_mut(),
                    pDeviceCollection: ManuallyDrop::new(Some(coll)),
                    nSoftwareIoDeviceInCollection: 0,
                    nSoftwareIoConnectorIndex: 0,
                    AudioProcessingMode: mode,
                    InitializeForDiscoveryOnly: BOOL(0),
                };
                let init_bytes = unsafe {
                    core::slice::from_raw_parts(
                        (&raw const init).cast::<u8>(),
                        size_of::<APOInitSystemEffects2>(),
                    )
                };
                unsafe { apo.Initialize(init_bytes) }.expect("Initialize");
                unsafe {
                    ManuallyDrop::drop(
                        &mut (*(&raw const init as *mut APOInitSystemEffects2)).pDeviceCollection,
                    );
                }
            }
            InitShape::V1 => {
                let init = APOInitSystemEffects {
                    APOInit: APOInitBaseStruct {
                        cbSize: size_of::<APOInitSystemEffects>() as u32,
                        clsid: RENDER_CLSID,
                    },
                    pAPOEndpointProperties: ManuallyDrop::new(None),
                    pAPOSystemEffectsProperties: ManuallyDrop::new(None),
                    pReserved: null_mut(),
                    pDeviceCollection: ManuallyDrop::new(Some(coll)),
                };
                let init_bytes = unsafe {
                    core::slice::from_raw_parts(
                        (&raw const init).cast::<u8>(),
                        size_of::<APOInitSystemEffects>(),
                    )
                };
                unsafe { apo.Initialize(init_bytes) }.expect("Initialize");
                unsafe {
                    ManuallyDrop::drop(
                        &mut (*(&raw const init as *mut APOInitSystemEffects)).pDeviceCollection,
                    );
                }
            }
        }
        let fmt = FakeMediaType::float32(2, 48_000);
        let in_desc = APO_CONNECTION_DESCRIPTOR {
            Type: APO_CONNECTION_BUFFER_TYPE_ALLOCATED,
            pBuffer: 0,
            u32MaxFrameCount: 480,
            pFormat: ManuallyDrop::new(Some(fmt.clone())),
            u32Signature: 0,
        };
        let out_desc = in_desc.clone();
        Fixture {
            outer,
            apo,
            cfg,
            rt,
            notif,
            store_state,
            endpoint_id: ep_id,
            fmt,
            in_desc,
            out_desc,
        }
    }

    fn lock(f: &Fixture, fmt: &IAudioMediaType) {
        let in_desc = APO_CONNECTION_DESCRIPTOR {
            Type: APO_CONNECTION_BUFFER_TYPE_ALLOCATED,
            pBuffer: 0,
            u32MaxFrameCount: 480,
            pFormat: ManuallyDrop::new(Some(fmt.clone())),
            u32Signature: 0,
        };
        let out_desc = in_desc.clone();
        let in_ptrs = [&raw const in_desc];
        let out_ptrs = [&raw const out_desc];
        unsafe { f.cfg.LockForProcess(&in_ptrs, &out_ptrs) }.expect("LockForProcess");
    }

    fn run_block(
        f: &Fixture,
        input: &[f32],
        output: &mut [f32],
        frames: u32,
        flags: APO_BUFFER_FLAGS,
    ) -> APO_BUFFER_FLAGS {
        let in_prop = APO_CONNECTION_PROPERTY {
            pBuffer: input.as_ptr() as usize,
            u32ValidFrameCount: frames,
            u32BufferFlags: flags,
            u32Signature: 0,
        };
        let mut out_prop = APO_CONNECTION_PROPERTY {
            pBuffer: output.as_mut_ptr() as usize,
            u32ValidFrameCount: 0,
            u32BufferFlags: BUFFER_VALID,
            u32Signature: 0,
        };
        let in_ptrs = [&raw const in_prop];
        let mut out_ptrs = [&raw mut out_prop];
        unsafe {
            f.rt.APOProcess(1, in_ptrs.as_ptr(), 1, out_ptrs.as_mut_ptr())
        };
        out_prop.u32BufferFlags
    }

    fn wait_heartbeat(
        state: &Arc<Mutex<StoreState>>,
        mut ok: impl FnMut(&crossfx_core::apo::ApoHeartbeat) -> bool,
    ) -> crossfx_core::apo::ApoHeartbeat {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(bytes) = state.lock().unwrap().volatile_heartbeat.clone()
                && let Some(hb) = decode_apo_heartbeat(&bytes)
                && ok(&hb)
            {
                return hb;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "heartbeat never matched; last = {:?}",
                state
                    .lock()
                    .unwrap()
                    .volatile_heartbeat
                    .clone()
                    .and_then(|b| decode_apo_heartbeat(&b))
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn com_aggregation_all_interfaces_refcounts_and_dll_unload() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let outer = create_aggregated();
        assert!(crossfx_apo_live_objects() >= 1);
        assert_eq!(DllCanUnloadNow(), S_FALSE);

        let apo: IAudioProcessingObject = qi_from_outer(outer);
        let _rt: IAudioProcessingObjectRT = qi_from_outer(outer);
        let _cfg: IAudioProcessingObjectConfiguration = qi_from_outer(outer);
        let _fx1: IAudioSystemEffects = qi_from_outer(outer);
        let fx2: IAudioSystemEffects2 = qi_from_outer(outer);
        let fx3: IAudioSystemEffects3 = qi_from_outer(outer);
        let _notif: IAudioProcessingObjectNotifications = qi_from_outer(outer);

        unsafe {
            let props = apo.GetRegistrationProperties().expect("reg props");
            assert_eq!((*props).clsid, RENDER_CLSID);
            assert_eq!((*props).Flags.0, 0x0E);
            assert_eq!((*props).u32MajorVersion, 1);
            assert_eq!((*props).u32MinorVersion, 0);
            CoTaskMemFree(Some(props.cast()));

            let mut eff_ids = null_mut();
            let mut eff_count = 0_u32;
            fx2.GetEffectsList(&raw mut eff_ids, &raw mut eff_count, HANDLE::default())
                .expect("GetEffectsList");
            assert_eq!(eff_count, 1);
            assert_eq!(*eff_ids, DISCOVERY_GUID);
            CoTaskMemFree(Some(eff_ids.cast()));

            let mut ctrl_eff = null_mut();
            let mut ctrl_count = 99_u32;
            fx3.GetControllableSystemEffectsList(
                &raw mut ctrl_eff,
                &raw mut ctrl_count,
                Some(HANDLE::default()),
            )
            .expect("GetControllableSystemEffectsList");
            assert_eq!(ctrl_count, 1);
            assert!(!ctrl_eff.is_null());
            assert_eq!((*ctrl_eff).id, DISCOVERY_GUID);
            assert!(!(*ctrl_eff).canSetState.as_bool());
            assert_eq!((*ctrl_eff).state, AUDIO_SYSTEMEFFECT_STATE_ON);
            CoTaskMemFree(Some(ctrl_eff.cast()));

            let err = fx3
                .SetAudioSystemEffectState(DISCOVERY_GUID, AUDIO_SYSTEMEFFECT_STATE_OFF)
                .unwrap_err();
            assert_eq!(err.code(), E_INVALIDARG);
        }

        let factory = get_factory();
        let non_agg: IAudioProcessingObject =
            unsafe { factory.CreateInstance(None) }.expect("non-aggregated APO");
        drop(non_agg);
        drop(factory);

        drop((apo, _rt, _cfg, _fx1, fx2, fx3, _notif));
        unsafe { outer_release(outer.cast::<c_void>()) };

        assert_eq!(crossfx_apo_live_objects(), 0);
        assert_eq!(DllCanUnloadNow(), S_OK);
    }

    #[test]
    fn format_negotiation_accepts_float32_and_suggests_float32_for_pcm() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let outer = create_aggregated();
        let apo: IAudioProcessingObject = qi_from_outer(outer);
        for (ch, rate) in [(2, 48_000), (2, 96_000), (6, 48_000), (10, 192_000)] {
            let fmt = FakeMediaType::float32(ch, rate);
            let mut out: Option<IAudioMediaType> = None;
            let hr = unsafe {
                (apo.vtable().IsInputFormatSupported)(
                    apo.as_raw(),
                    null_mut(),
                    fmt.as_raw(),
                    (&raw mut out).cast(),
                )
            };
            assert_eq!(hr, S_OK, "{ch}ch {rate}Hz");
            assert!(out.is_some());
        }
        let pcm = FakeMediaType::pcm16(2, 44_100);
        let mut suggested_raw = null_mut();
        let hr = unsafe {
            (apo.vtable().IsOutputFormatSupported)(
                apo.as_raw(),
                null_mut(),
                pcm.as_raw(),
                &raw mut suggested_raw,
            )
        };
        assert_eq!(hr, S_FALSE);
        assert!(!suggested_raw.is_null());
        let suggested = unsafe { IAudioMediaType::from_raw(suggested_raw) };
        let mut u = UNCOMPRESSEDAUDIOFORMAT::default();
        unsafe { suggested.GetUncompressedAudioFormat(&raw mut u) }.expect("uncompressed");
        assert_eq!(u.guidFormatType, SUBTYPE_IEEE_FLOAT);
        assert_eq!(u.dwSamplesPerFrame, 2);
        assert_eq!(u.fFramesPerSecond, 44_100.0);
        drop(suggested);
        drop(apo);
        unsafe { outer_release(outer.cast::<c_void>()) };
        assert_eq!(crossfx_apo_live_objects(), 0);
    }

    #[test]
    fn default_processes_with_gain_dip_zero_alloc_and_panic_bypass() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let params = DspParams {
            master_gain_db: 6.0,
            ..DspParams::default()
        };
        let f = make_fixture(
            "{0.0.0.00000000}.{11111111-2222-3333-4444-555555555555}",
            MODE_DEFAULT,
            Some(blob_bytes(true, 1, params)),
        );
        lock(&f, &f.fmt);
        let latency = unsafe { f.apo.GetLatency() }.expect("latency");
        let ref_engine = Engine::new(48_000.0, 480, 2);
        let expected_latency =
            ((ref_engine.latency_frames() as f64 / 48_000.0) * 10_000_000.0).round() as i64;
        assert_eq!(latency, expected_latency);

        let hb = wait_heartbeat(&f.store_state, |hb| hb.state == ApoAckState::Processing);
        assert_eq!(hb.applied_generation, 1);
        assert_eq!(hb.sample_rate, 48_000);
        assert_eq!(hb.channels, 2);
        assert!(hb.budget_left_frames > 0);

        let frames = 480_usize;
        let input: Vec<f32> = (0..frames * 2)
            .map(|i| ((i as f32) * 0.037).sin() * 0.25)
            .collect();
        let input_rms: f32 = input.iter().map(|x| x * x).sum::<f32>().sqrt();
        let mut output_buf = vec![0.0_f32; frames * 2];
        // A few blocks for the dip (fade out, switch, fade in). Zero allocations in every block.
        for block in 0..8 {
            let before = crossfx_apo_thread_allocs();
            let flags = run_block(&f, &input, &mut output_buf, frames as u32, BUFFER_VALID);
            let after = crossfx_apo_thread_allocs();
            assert_eq!(
                after, before,
                "APOProcess must never allocate (block {block})"
            );
            assert_eq!(flags, BUFFER_VALID);
        }
        let out_rms: f32 = output_buf.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!(
            out_rms > input_rms * 1.5,
            "expected about +6 dB: in={input_rms} out={out_rms}"
        );
        // Meters were exported to the Volatile store by the watcher.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(bytes) = f.store_state.lock().unwrap().volatile_meters.clone()
                && decode_apo_meters(&bytes).is_some_and(|m| m.frames_processed > 0)
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "meters never exported"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        // A fresh lease blob through the notification path still engages processing.
        let f2 = &f;
        unsafe {
            let mut descs = null_mut();
            let mut count = 0_u32;
            f2.notif
                .GetApoNotificationRegistrationInfo(&raw mut descs, &raw mut count)
                .expect("GetApoNotificationRegistrationInfo");
            assert_eq!(count, 1);
            assert_eq!(
                (*descs).r#type,
                APO_NOTIFICATION_TYPE_SYSTEM_EFFECTS_PROPERTY_CHANGE
            );
            core::ptr::drop_in_place(&mut (*descs).Anonymous.audioSystemEffectsPropertyChange);
            CoTaskMemFree(Some(descs.cast()));
        }
        let dev: IMMDevice = FakeDevice {
            id: "{0.0.0.00000000}.{11111111-2222-3333-4444-555555555555}",
            store: Arc::clone(&f.store_state),
        }
        .into();
        let user_store: IPropertyStore = FakePropertyStore {
            volatile: false,
            state: Arc::clone(&f.store_state),
        }
        .into();
        let mut notif_msg = APO_NOTIFICATION {
            r#type: APO_NOTIFICATION_TYPE_SYSTEM_EFFECTS_PROPERTY_CHANGE,
            ..Default::default()
        };
        notif_msg.Anonymous.audioSystemEffectsPropertyChange =
            ManuallyDrop::new(AUDIO_SYSTEMEFFECTS_PROPERTY_CHANGE_NOTIFICATION {
                propertyStore: ManuallyDrop::new(Some(user_store)),
                propertyStoreContext: CONTEXT_GUID,
                propertyStoreType: AUDIO_SYSTEMEFFECTS_PROPERTYSTORE_TYPE_USER,
                endpoint: ManuallyDrop::new(Some(dev.clone())),
                propertyKey: PROPERTYKEY {
                    fmtid: PARAMS_FMTID,
                    pid: APO_PARAMS_PID,
                },
            });
        unsafe { f.notif.HandleNotification(&raw const notif_msg) };
        unsafe {
            core::ptr::drop_in_place(&mut notif_msg.Anonymous.audioSystemEffectsPropertyChange);
        }

        // Silent input with no active tail and no delayed audio is marked silent.
        let silence_in = vec![0.0_f32; frames * 2];
        for _ in 0..4 {
            output_buf.fill(0.0);
            run_block(
                &f,
                &silence_in,
                &mut output_buf,
                frames as u32,
                BUFFER_SILENT,
            );
        }
        output_buf.fill(0.0);
        let flags = run_block(
            &f,
            &silence_in,
            &mut output_buf,
            frames as u32,
            BUFFER_SILENT,
        );
        assert_eq!(flags, BUFFER_SILENT);

        // A caught panic falls back to a bit-exact copy; after the fault has been taken,
        // APOProcess keeps processing allocation-free.
        let fresh_in = vec![0.25_f32; frames * 2];
        output_buf.fill(0.0);
        crossfx_apo_arm_fault();
        run_block(&f, &fresh_in, &mut output_buf, frames as u32, BUFFER_VALID);
        assert_eq!(output_buf, fresh_in, "caught panic must bypass bit-exact");
        // After the panic backstop, the next block processes normally and allocates nothing
        // (the induced panic itself runs the runtime's one payload allocation; APO code does not
        // allocate on the bypass or on the resumed hot path).
        let before = crossfx_apo_thread_allocs();
        let flags = run_block(&f, &fresh_in, &mut output_buf, frames as u32, BUFFER_VALID);
        let after = crossfx_apo_thread_allocs();
        assert_eq!(
            after, before,
            "APOProcess allocated after the panic backstop"
        );
        assert_eq!(flags, BUFFER_VALID);
        let out_rms: f32 = output_buf.iter().map(|x| x * x).sum::<f32>().sqrt();
        let in_rms: f32 = fresh_in.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!(
            out_rms > in_rms * 1.5,
            "processing resumes after the panic backstop: in={in_rms} out={out_rms}"
        );

        unsafe { f.cfg.UnlockForProcess() }.expect("Unlock");
        drop((
            f.apo, f.cfg, f.rt, f.notif, f.fmt, f.in_desc, f.out_desc, dev,
        ));
        unsafe { outer_release(f.outer.cast::<c_void>()) };
        assert_eq!(crossfx_apo_live_objects(), 0);
        assert_eq!(DllCanUnloadNow(), S_OK);
    }

    #[test]
    fn non_default_modes_unknown_init_and_wide_formats_pass_through_with_zero_latency() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        for (label, mode) in [
            ("MEDIA", MODE_MEDIA),
            ("MOVIE", MODE_MOVIE),
            ("COMMUNICATIONS", MODE_COMMUNICATIONS),
            ("RAW", MODE_RAW),
        ] {
            let f = make_fixture(
                "{0.0.0.00000000}.{22222222-3333-4444-5555-666666666666}",
                mode,
                Some(blob_bytes(
                    true,
                    1,
                    DspParams {
                        master_gain_db: 12.0,
                        ..DspParams::default()
                    },
                )),
            );
            lock(&f, &f.fmt);
            let lat = unsafe { f.apo.GetLatency() }.expect("latency");
            assert_eq!(lat, 0, "{label} must report latency 0");
            let input = vec![0.125_f32; 480 * 2];
            let mut output = vec![0.0_f32; 480 * 2];
            run_block(&f, &input, &mut output, 480, BUFFER_VALID);
            assert_eq!(output, input, "{label} must bypass bit-exact at once");
            unsafe { f.cfg.UnlockForProcess() }.expect("Unlock");
            drop((f.apo, f.cfg, f.rt, f.notif, f.fmt, f.in_desc, f.out_desc));
            unsafe { outer_release(f.outer.cast::<c_void>()) };
        }

        // 10 channels and 8 kHz are outside 16–192 kHz / 2–8 channels: accepted, pass-through,
        // latency 0, heartbeat reports unsupported_format.
        for (ch, rate) in [(10_u32, 48_000_u32), (2, 8_000)] {
            let store_state = Arc::new(Mutex::new(StoreState {
                user_blob: Some(blob_bytes(
                    true,
                    1,
                    DspParams {
                        master_gain_db: 12.0,
                        ..DspParams::default()
                    },
                )),
                ..StoreState::default()
            }));
            let ep_id = "{0.0.0.00000000}.{33333333-4444-5555-6666-777777777777}";
            let coll: IMMDeviceCollection = FakeCollection {
                items: vec![(ep_id, Arc::clone(&store_state))],
            }
            .into();
            let outer = create_aggregated();
            let apo: IAudioProcessingObject = qi_from_outer(outer);
            let cfg: IAudioProcessingObjectConfiguration = qi_from_outer(outer);
            let rt: IAudioProcessingObjectRT = qi_from_outer(outer);
            let init = APOInitSystemEffects3 {
                APOInit: APOInitBaseStruct {
                    cbSize: size_of::<APOInitSystemEffects3>() as u32,
                    clsid: RENDER_CLSID,
                },
                pAPOEndpointProperties: ManuallyDrop::new(None),
                pServiceProvider: ManuallyDrop::new(None),
                pDeviceCollection: ManuallyDrop::new(Some(coll)),
                nSoftwareIoDeviceInCollection: 0,
                nSoftwareIoConnectorIndex: 0,
                AudioProcessingMode: MODE_DEFAULT,
                InitializeForDiscoveryOnly: BOOL(0),
            };
            let bytes = unsafe {
                core::slice::from_raw_parts(
                    (&raw const init).cast::<u8>(),
                    size_of::<APOInitSystemEffects3>(),
                )
            };
            unsafe { apo.Initialize(bytes) }.expect("Initialize");
            let fmt = FakeMediaType::float32(ch, rate);
            let desc = APO_CONNECTION_DESCRIPTOR {
                Type: APO_CONNECTION_BUFFER_TYPE_ALLOCATED,
                pBuffer: 0,
                u32MaxFrameCount: 240,
                pFormat: ManuallyDrop::new(Some(fmt.clone())),
                u32Signature: 0,
            };
            let desc2 = desc.clone();
            let in_ptrs = [&raw const desc];
            let out_ptrs = [&raw const desc2];
            unsafe { cfg.LockForProcess(&in_ptrs, &out_ptrs) }.expect("Lock out of scope");
            assert_eq!(unsafe { apo.GetLatency() }.expect("latency"), 0);
            let hb = wait_heartbeat(&store_state, |hb| {
                hb.state == ApoAckState::UnsupportedFormat
            });
            assert_eq!(hb.channels, ch);
            let input = vec![0.25_f32; 240 * ch as usize];
            let mut output = vec![0.0_f32; input.len()];
            let in_prop = APO_CONNECTION_PROPERTY {
                pBuffer: input.as_ptr() as usize,
                u32ValidFrameCount: 240,
                u32BufferFlags: BUFFER_VALID,
                u32Signature: 0,
            };
            let mut out_prop = APO_CONNECTION_PROPERTY {
                pBuffer: output.as_mut_ptr() as usize,
                u32ValidFrameCount: 0,
                u32BufferFlags: BUFFER_VALID,
                u32Signature: 0,
            };
            let ip = [&raw const in_prop];
            let mut op = [&raw mut out_prop];
            unsafe { rt.APOProcess(1, ip.as_ptr(), 1, op.as_mut_ptr()) };
            assert_eq!(output, input, "{ch}ch {rate}Hz passes through bit-exact");
            unsafe { cfg.UnlockForProcess() }.expect("Unlock");
            unsafe {
                ManuallyDrop::drop(
                    &mut (*(&raw const init as *mut APOInitSystemEffects3)).pDeviceCollection,
                );
            }
            drop((apo, cfg, rt, fmt, desc, desc2));
            unsafe { outer_release(outer.cast::<c_void>()) };
        }
        assert_eq!(DllCanUnloadNow(), S_OK);
    }

    #[test]
    fn watcher_polls_store_updates_and_stale_or_malformed_blobs_disengage() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = make_fixture(
            // No MMDevices key exists for this GUID: the watcher polls the fake store.
            "{0.0.0.00000000}.{abcdefab-2222-3333-4444-555555555555}",
            MODE_DEFAULT,
            Some(blob_bytes(
                true,
                1,
                DspParams {
                    master_gain_db: 6.0,
                    ..DspParams::default()
                },
            )),
        );
        lock(&f, &f.fmt);
        let hb = wait_heartbeat(&f.store_state, |hb| {
            hb.state == ApoAckState::Processing && hb.applied_generation == 1
        });
        assert_eq!(hb.mode, 0);

        // Change the store without any notification: the watcher's poll must publish it.
        let frames = 480_usize;
        let input = vec![0.1_f32; frames * 2];
        let mut output = vec![0.0_f32; frames * 2];
        f.store_state.lock().unwrap().user_blob = Some(blob_bytes(
            true,
            2,
            DspParams {
                master_gain_db: -12.0,
                ..DspParams::default()
            },
        ));
        let hb = wait_heartbeat(&f.store_state, |hb| hb.applied_generation == 2);
        assert_eq!(hb.state, ApoAckState::Processing);
        // After the dip the processed path applies -12 dB.
        for _ in 0..12 {
            output.fill(0.0);
            run_block(&f, &input, &mut output, frames as u32, BUFFER_VALID);
        }
        let peak = output.iter().fold(0.0_f32, |p, &s| p.max(s.abs()));
        assert!(peak < 0.05, "new parameters reach the sound: peak {peak}");

        // A stale lease (a renewed_at in the future is stale too) disengages.
        let mut future = ApoControlBlob {
            engaged: true,
            generation: 3,
            renewed_at: now_ft() + 60_000 * 10_000,
            lease_ms: APO_LEASE_MS,
            params: DspParams {
                master_gain_db: 12.0,
                ..DspParams::default()
            },
            ..ApoControlBlob::default()
        };
        future.params.mode_reverb = ModeReverb::Off;
        f.store_state.lock().unwrap().user_blob = Some(encode_apo_blob(&future));
        let hb = wait_heartbeat(&f.store_state, |hb| hb.applied_generation == 3);
        assert!(
            hb.state == ApoAckState::Disengaged || hb.state == ApoAckState::PassThrough,
            "future stamp must be stale, got {:?}",
            hb.state
        );

        // A malformed blob (wrong size) is disengaged and never panics.
        f.store_state.lock().unwrap().user_blob = Some(vec![1, 2, 3, 4, 5]);
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(bytes) = f.store_state.lock().unwrap().volatile_heartbeat.clone()
                && let Some(hb) = decode_apo_heartbeat(&bytes)
                && hb.state != ApoAckState::Processing
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "malformed blob stays disengaged"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        for _ in 0..4 {
            output.fill(0.0);
            run_block(&f, &input, &mut output, frames as u32, BUFFER_VALID);
        }

        // Renew a valid lease: processing returns without restarting the lock.
        f.store_state.lock().unwrap().user_blob = Some(blob_bytes(
            true,
            4,
            DspParams {
                master_gain_db: 6.0,
                ..DspParams::default()
            },
        ));
        wait_heartbeat(&f.store_state, |hb| {
            hb.applied_generation == 4 && hb.state == ApoAckState::Processing
        });

        unsafe { f.cfg.UnlockForProcess() }.expect("Unlock");
        let after = crossfx_apo_live_objects();
        drop((f.apo, f.cfg, f.rt, f.notif, f.fmt, f.in_desc, f.out_desc));
        unsafe { outer_release(f.outer.cast::<c_void>()) };
        assert_eq!(after, 1);
        assert_eq!(crossfx_apo_live_objects(), 0);
        // The watcher thread exited with the unlock/drop.
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while DllCanUnloadNow() != S_OK && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(DllCanUnloadNow(), S_OK);
    }

    #[test]
    fn heartbeat_clamps_a_future_minor_and_resets_the_version_without_a_blob() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let config =
            crossfx_core::ReverbConfig::for_algorithm(crossfx_core::ReverbAlgorithm::Plate);
        let params = DspParams {
            mode_reverb: config.to_mode_reverb(50),
            ..DspParams::default()
        };
        // A blob from a newer APO with the same major and a future minor's tail: the known v1.1
        // prefix must decode, and the heartbeat must report only the minor this build knows.
        let mut future = blob_bytes(true, 1, params);
        future[6..8].copy_from_slice(&2_u16.to_le_bytes());
        future.extend_from_slice(&[0x5A; 8]);
        let future_body_len = (future.len() - 16) as u32;
        future[8..12].copy_from_slice(&future_body_len.to_le_bytes());
        assert_eq!(decode_apo_blob(&future).expect("known prefix").minor, 2);
        let f = make_fixture(
            "{0.0.0.00000000}.{eeeeeeee-1111-2222-3333-444444444444}",
            MODE_DEFAULT,
            Some(future),
        );
        lock(&f, &f.fmt);
        let hb = wait_heartbeat(&f.store_state, |hb| {
            hb.state == ApoAckState::Processing && hb.applied_generation == 1
        });
        assert_eq!(hb.applied_major, 1);
        assert_eq!(
            hb.applied_minor,
            crossfx_core::apo::APO_BLOB_KNOWN_MINOR,
            "a v1.0 reader reports the known minor, never the future number"
        );
        assert_eq!(
            crossfx_core::apo::APO_BLOB_KNOWN_MINOR,
            crossfx_core::apo::APO_BLOB_MINOR_V1_1
        );

        // The blob disappears: the heartbeat forgets the previously applied version.
        f.store_state.lock().unwrap().user_blob = None;
        let hb = wait_heartbeat(&f.store_state, |hb| {
            hb.state != ApoAckState::Processing && hb.applied_major == 0 && hb.applied_minor == 0
        });
        assert_eq!(hb.state, ApoAckState::PassThrough);

        // A valid minor 1 blob is applied again, then a malformed one resets the pair too.
        let mut valid = blob_bytes(true, 2, params);
        valid[6..8].copy_from_slice(&1_u16.to_le_bytes());
        f.store_state.lock().unwrap().user_blob = Some(valid);
        let hb = wait_heartbeat(&f.store_state, |hb| {
            hb.state == ApoAckState::Processing && hb.applied_generation == 2
        });
        assert_eq!((hb.applied_major, hb.applied_minor), (1, 1));
        f.store_state.lock().unwrap().user_blob = Some(vec![1, 2, 3, 4, 5]);
        let hb = wait_heartbeat(&f.store_state, |hb| {
            hb.state != ApoAckState::Processing && hb.applied_major == 0 && hb.applied_minor == 0
        });
        assert_eq!(hb.state, ApoAckState::PassThrough);

        unsafe { f.cfg.UnlockForProcess() }.expect("Unlock");
        drop((f.apo, f.cfg, f.rt, f.notif, f.fmt, f.in_desc, f.out_desc));
        unsafe { outer_release(f.outer.cast::<c_void>()) };
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while DllCanUnloadNow() != S_OK && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(DllCanUnloadNow(), S_OK);
    }

    #[test]
    fn init_v1_and_zero_mode_v2_v3_are_default_and_processing() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let params = DspParams {
            master_gain_db: 6.0,
            ..DspParams::default()
        };
        for (label, shape, mode) in [
            ("v1", InitShape::V1, MODE_DEFAULT),
            ("v2 zero", InitShape::V2, GUID::zeroed()),
            ("v3 zero", InitShape::V3, GUID::zeroed()),
        ] {
            let f = make_fixture_with_init(
                "{0.0.0.00000000}.{44444444-5555-6666-7777-888888888888}",
                mode,
                Some(blob_bytes(true, 1, params)),
                shape,
            );
            lock(&f, &f.fmt);
            let hb = wait_heartbeat(&f.store_state, |hb| hb.state == ApoAckState::Processing);
            assert_eq!(hb.applied_generation, 1, "{label}");
            let frames = 480_usize;
            let input: Vec<f32> = (0..frames * 2)
                .map(|i| ((i as f32) * 0.037).sin() * 0.25)
                .collect();
            let input_rms: f32 = input.iter().map(|x| x * x).sum::<f32>().sqrt();
            let mut output = vec![0.0_f32; frames * 2];
            for _ in 0..8 {
                run_block(&f, &input, &mut output, frames as u32, BUFFER_VALID);
            }
            let out_rms: f32 = output.iter().map(|x| x * x).sum::<f32>().sqrt();
            assert!(
                out_rms > input_rms * 1.5,
                "{label}: expected about +6 dB processing, in={input_rms} out={out_rms}"
            );
            unsafe { f.cfg.UnlockForProcess() }.expect("Unlock");
            drop((f.apo, f.cfg, f.rt, f.notif, f.fmt, f.in_desc, f.out_desc));
            unsafe { outer_release(f.outer.cast::<c_void>()) };
        }
        assert_eq!(DllCanUnloadNow(), S_OK);
    }

    #[test]
    fn engaged_blob_with_power_false_is_disengaged_pass_through() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = make_fixture(
            "{0.0.0.00000000}.{55555555-6666-7777-8888-999999999999}",
            MODE_DEFAULT,
            Some(blob_bytes(
                true,
                1,
                DspParams {
                    power: false,
                    master_gain_db: 12.0,
                    ..DspParams::default()
                },
            )),
        );
        lock(&f, &f.fmt);
        let hb = wait_heartbeat(&f.store_state, |hb| hb.applied_generation == 1);
        assert_ne!(
            hb.state,
            ApoAckState::Processing,
            "power = false must never report processing"
        );
        let frames = 480_usize;
        let input: Vec<f32> = (0..frames * 2)
            .map(|i| ((i as f32) * 0.037).sin() * 0.25)
            .collect();
        let input_rms: f32 = input.iter().map(|x| x * x).sum::<f32>().sqrt();
        let mut output = vec![0.0_f32; frames * 2];
        for _ in 0..8 {
            run_block(&f, &input, &mut output, frames as u32, BUFFER_VALID);
        }
        let out_rms: f32 = output.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!(
            out_rms <= input_rms * 1.1,
            "power=false must pass through at unity, in={input_rms} out={out_rms}"
        );
        unsafe { f.cfg.UnlockForProcess() }.expect("Unlock");
        // Unlock writes a final pass-through heartbeat and zeroed meters, and the heartbeat
        // contains the 80-byte v1.0 fields.
        let final_hb = f
            .store_state
            .lock()
            .unwrap()
            .volatile_heartbeat
            .clone()
            .and_then(|b| decode_apo_heartbeat(&b))
            .expect("final heartbeat");
        assert!(final_hb.frames_total > 0);
        assert_eq!(final_hb.applied_major, 1);
        assert_eq!(final_hb.state, ApoAckState::PassThrough);
        let final_meters = f
            .store_state
            .lock()
            .unwrap()
            .volatile_meters
            .clone()
            .and_then(|b| decode_apo_meters(&b))
            .expect("inactive meters on unlock");
        assert!(!final_meters.active);
        assert_eq!(final_meters.peak_left, 0.0);
        assert_eq!(final_meters.frames_processed, 0);
        drop((f.apo, f.cfg, f.rt, f.notif, f.fmt, f.in_desc, f.out_desc));
        unsafe { outer_release(f.outer.cast::<c_void>()) };
        assert_eq!(DllCanUnloadNow(), S_OK);
    }

    #[test]
    fn invalid_endpoint_id_stays_pass_through_without_heartbeat() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let f = make_fixture(
            "not-an-endpoint-id",
            MODE_DEFAULT,
            Some(blob_bytes(
                true,
                1,
                DspParams {
                    master_gain_db: 12.0,
                    ..DspParams::default()
                },
            )),
        );
        lock(&f, &f.fmt);
        assert_eq!(unsafe { f.apo.GetLatency() }.expect("latency"), 0);
        let input = vec![0.125_f32; 480 * 2];
        let mut output = vec![0.0_f32; 480 * 2];
        run_block(&f, &input, &mut output, 480, BUFFER_VALID);
        assert_eq!(output, input, "invalid id must pass through bit-exact");
        assert!(f.store_state.lock().unwrap().volatile_heartbeat.is_none());
        assert!(f.store_state.lock().unwrap().volatile_meters.is_none());
        unsafe { f.cfg.UnlockForProcess() }.expect("Unlock");
        drop((f.apo, f.cfg, f.rt, f.notif, f.fmt, f.in_desc, f.out_desc));
        unsafe { outer_release(f.outer.cast::<c_void>()) };
        assert_eq!(DllCanUnloadNow(), S_OK);
    }

    #[test]
    fn three_item_collection_selects_the_context_keyed_item_not_the_last() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        const FIRST_ID: &str = "{0.0.0.00000000}.{aaaaaaaa-1111-2222-3333-444444444444}";
        const MIDDLE_ID: &str = "{0.0.0.00000000}.{bbbbbbbb-1111-2222-3333-444444444444}";
        const LAST_ID: &str = "{0.0.0.00000000}.{cccccccc-1111-2222-3333-444444444444}";
        // The context-key predicate is the in-memory test hook: no HKLM write, no skip, always
        // runs unelevated.
        let guard = HooksGuard::context_keys(&[MIDDLE_ID]);
        let stores: Vec<Arc<Mutex<StoreState>>> = (0..3)
            .map(|_| Arc::new(Mutex::new(StoreState::default())))
            .collect();
        stores[1].lock().unwrap().user_blob = Some(blob_bytes(
            true,
            5,
            DspParams {
                master_gain_db: 6.0,
                ..DspParams::default()
            },
        ));
        let coll: IMMDeviceCollection = FakeCollection {
            items: vec![
                (FIRST_ID, Arc::clone(&stores[0])),
                (MIDDLE_ID, Arc::clone(&stores[1])),
                (LAST_ID, Arc::clone(&stores[2])),
            ],
        }
        .into();
        let outer = create_aggregated();
        let apo: IAudioProcessingObject = qi_from_outer(outer);
        let cfg: IAudioProcessingObjectConfiguration = qi_from_outer(outer);
        let rt: IAudioProcessingObjectRT = qi_from_outer(outer);
        let init = APOInitSystemEffects3 {
            APOInit: APOInitBaseStruct {
                cbSize: size_of::<APOInitSystemEffects3>() as u32,
                clsid: RENDER_CLSID,
            },
            pAPOEndpointProperties: ManuallyDrop::new(None),
            pServiceProvider: ManuallyDrop::new(None),
            pDeviceCollection: ManuallyDrop::new(Some(coll)),
            nSoftwareIoDeviceInCollection: 0,
            nSoftwareIoConnectorIndex: 0,
            AudioProcessingMode: MODE_DEFAULT,
            InitializeForDiscoveryOnly: BOOL(0),
        };
        let bytes = unsafe {
            core::slice::from_raw_parts(
                (&raw const init).cast::<u8>(),
                size_of::<APOInitSystemEffects3>(),
            )
        };
        unsafe { apo.Initialize(bytes) }.expect("Initialize");
        unsafe {
            ManuallyDrop::drop(
                &mut (*(&raw const init as *mut APOInitSystemEffects3)).pDeviceCollection,
            );
        }
        let fmt = FakeMediaType::float32(2, 48_000);
        let desc = APO_CONNECTION_DESCRIPTOR {
            Type: APO_CONNECTION_BUFFER_TYPE_ALLOCATED,
            pBuffer: 0,
            u32MaxFrameCount: 480,
            pFormat: ManuallyDrop::new(Some(fmt.clone())),
            u32Signature: 0,
        };
        let desc2 = desc.clone();
        let in_ptrs = [&raw const desc];
        let out_ptrs = [&raw const desc2];
        unsafe { cfg.LockForProcess(&in_ptrs, &out_ptrs) }.expect("Lock");
        let hb = wait_heartbeat(&stores[1], |hb| {
            hb.state == ApoAckState::Processing && hb.applied_generation == 5
        });
        assert_eq!(hb.applied_major, 1);
        assert_eq!(hb.applied_minor, 0);
        let frames = 480_u32;
        let input = vec![0.2_f32; frames as usize * 2];
        let mut output = vec![0.0_f32; frames as usize * 2];
        let in_prop = APO_CONNECTION_PROPERTY {
            pBuffer: input.as_ptr() as usize,
            u32ValidFrameCount: frames,
            u32BufferFlags: BUFFER_VALID,
            u32Signature: 0,
        };
        let mut out_prop = APO_CONNECTION_PROPERTY {
            pBuffer: output.as_mut_ptr() as usize,
            u32ValidFrameCount: 0,
            u32BufferFlags: BUFFER_VALID,
            u32Signature: 0,
        };
        for _ in 0..8 {
            let ip = [&raw const in_prop];
            let mut op = [&raw mut out_prop];
            unsafe { rt.APOProcess(1, ip.as_ptr(), 1, op.as_mut_ptr()) };
        }
        // The watcher polls (no real registry key here) and exports meters on its own thread.
        let meter_deadline = std::time::Instant::now() + Duration::from_secs(3);
        while stores[1].lock().unwrap().volatile_meters.is_none()
            && std::time::Instant::now() < meter_deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(stores[1].lock().unwrap().volatile_meters.is_some());
        assert!(stores[0].lock().unwrap().volatile_heartbeat.is_none());
        assert!(stores[2].lock().unwrap().volatile_heartbeat.is_none());
        unsafe { cfg.UnlockForProcess() }.expect("Unlock");
        drop((apo, cfg, rt, fmt, desc, desc2));
        unsafe { outer_release(outer.cast::<c_void>()) };
        drop(guard);
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while DllCanUnloadNow() != S_OK && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(DllCanUnloadNow(), S_OK);
    }

    #[test]
    fn higher_minor_blob_reports_only_the_known_applied_minor() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut blob = ApoControlBlob {
            engaged: true,
            generation: 3,
            renewed_at: now_ft(),
            lease_ms: APO_LEASE_MS,
            params: DspParams {
                master_gain_db: 6.0,
                ..DspParams::default()
            },
            minor: 7,
            ..ApoControlBlob::default()
        };
        // A future minor's extra tail must be ignored by the v1.0 prefix decoder.
        blob.params.mode_reverb = ModeReverb::Off;
        let mut bytes = encode_apo_blob(&blob);
        bytes.extend_from_slice(&[0x5A; 12]);
        bytes[8..12].copy_from_slice(
            &((crossfx_core::apo::APO_BLOB_BODY_LEN_V1_0 + 12) as u32).to_le_bytes(),
        );
        let f = make_fixture(
            "{0.0.0.00000000}.{66666666-7777-8888-9999-aaaaaaaaaaaa}",
            MODE_DEFAULT,
            Some(bytes),
        );
        lock(&f, &f.fmt);
        let hb = wait_heartbeat(&f.store_state, |hb| hb.state == ApoAckState::Processing);
        assert_eq!(hb.applied_major, 1);
        assert_eq!(
            hb.applied_minor, 0,
            "the heartbeat reports the minor actually applied, not the writer's header minor"
        );
        assert_eq!(hb.applied_generation, 3);
        unsafe { f.cfg.UnlockForProcess() }.expect("Unlock");
        drop((f.apo, f.cfg, f.rt, f.notif, f.fmt, f.in_desc, f.out_desc));
        unsafe { outer_release(f.outer.cast::<c_void>()) };
    }

    #[test]
    fn frame_budget_lease_expires_without_watcher_and_renewal_resumes_processing() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let _hooks = HooksGuard::watcher_disabled();
        // A lease with about 2 s of audio frames left at lock time; no watcher thread will
        // refresh it, so only the frame budget can stop processing.
        let mut blob = ApoControlBlob {
            engaged: true,
            generation: 1,
            renewed_at: now_ft().saturating_sub((APO_LEASE_MS as u64 - 2_000) * 10_000),
            lease_ms: APO_LEASE_MS,
            params: DspParams {
                master_gain_db: 6.0,
                ..DspParams::default()
            },
            ..ApoControlBlob::default()
        };
        let f = make_fixture(
            "{0.0.0.00000000}.{77777777-8888-9999-aaaa-bbbbbbbbbbbb}",
            MODE_DEFAULT,
            Some(encode_apo_blob(&blob)),
        );
        lock(&f, &f.fmt);
        let hb = wait_heartbeat(&f.store_state, |hb| hb.state == ApoAckState::Processing);
        assert!(hb.budget_left_frames > 0);
        assert_eq!(hb.applied_minor, 0);
        let latency_100ns = unsafe { f.apo.GetLatency() }.expect("latency");
        let latency_frames = ((latency_100ns as f64 * 48_000.0 / 10_000_000.0).round()) as usize;
        assert!(latency_frames > 0);
        let frames = 480_usize;
        let mut output = vec![0.0_f32; frames * 2];
        // Feed more frames than the remaining lease budget plus the 10 ms fade-out.
        let blocks_before_expiry = 220;
        for _ in 0..blocks_before_expiry {
            // Constant input makes delayed bit-exact pass-through easy to assert: after the
            // latency has elapsed every output sample equals the input sample.
            let input = vec![0.125_f32; frames * 2];
            run_block(&f, &input, &mut output, frames as u32, BUFFER_VALID);
        }
        assert!(
            output.iter().all(|&sample| sample == 0.125),
            "expired frame budget must be delayed bit-exact pass-through"
        );
        // Renewal (generation and renewed_at change) resets the frame budget and processing
        // returns, including the fade-in, with the +6 dB gain.
        blob.generation = 2;
        blob.renewed_at = now_ft();
        f.store_state.lock().unwrap().user_blob = Some(encode_apo_blob(&blob));
        notify_refresh(&f);
        let hb = wait_heartbeat(&f.store_state, |hb| {
            hb.applied_generation == 2 && hb.state == ApoAckState::Processing
        });
        assert!(hb.budget_left_frames > 0);
        let input = vec![0.125_f32; frames * 2];
        for _ in 0..40 {
            output.fill(0.0);
            run_block(&f, &input, &mut output, frames as u32, BUFFER_VALID);
        }
        let peak = output.iter().fold(0.0_f32, |peak, &s| peak.max(s.abs()));
        assert!(
            peak > 0.2,
            "renewal must resume processed output (+6 dB of 0.125 is about 0.25): peak {peak}"
        );
        unsafe { f.cfg.UnlockForProcess() }.expect("Unlock");
        drop((f.apo, f.cfg, f.rt, f.notif, f.fmt, f.in_desc, f.out_desc));
        unsafe { outer_release(f.outer.cast::<c_void>()) };
    }

    #[test]
    fn heavy_effects_hall_events_and_silent_tail_allocate_nothing_in_process() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let heavy = DspParams {
            master_gain_db: -3.0,
            eq_on: true,
            effects: [0.8, 0.6, 0.5, 0.4, 0.9],
            mode_reverb: ModeReverb::Hall { strength: 90 },
            ..DspParams::default()
        };
        let f = make_fixture(
            "{0.0.0.00000000}.{88888888-9999-aaaa-bbbb-cccccccccccc}",
            MODE_DEFAULT,
            Some(blob_bytes(true, 1, heavy)),
        );
        lock(&f, &f.fmt);
        wait_heartbeat(&f.store_state, |hb| {
            hb.state == ApoAckState::Processing && hb.applied_generation == 1
        });
        let frames = 480_usize;
        let input: Vec<f32> = (0..frames * 2)
            .map(|i| ((i as f32) * 0.043).sin() * 0.3)
            .collect();
        let mut output = vec![0.0_f32; frames * 2];
        // Settle into the processed phase before counting.
        for _ in 0..12 {
            run_block(&f, &input, &mut output, frames as u32, BUFFER_VALID);
        }
        // Events through a refreshed blob with the heavy effects and Hall still active.
        let mut evented = ApoControlBlob {
            engaged: true,
            generation: 2,
            renewed_at: now_ft(),
            lease_ms: APO_LEASE_MS,
            reset_filter_seq: 1,
            params: heavy,
            ..ApoControlBlob::default()
        };
        evented.events[crossfx_core::apo::APO_EVENT_RESET_FILTER_STATE] = 1;
        evented.events[crossfx_core::apo::APO_EVENT_RESET_SPECTRUM] = 1;
        evented.events[crossfx_core::apo::APO_EVENT_RESET_PROCESSED_TIME] = 1;
        f.store_state.lock().unwrap().user_blob = Some(encode_apo_blob(&evented));
        notify_refresh(&f);
        wait_heartbeat(&f.store_state, |hb| {
            hb.applied_generation == 2 && hb.state == ApoAckState::Processing
        });
        for block in 0..16 {
            let before = crossfx_apo_thread_allocs();
            run_block(&f, &input, &mut output, frames as u32, BUFFER_VALID);
            let after = crossfx_apo_thread_allocs();
            assert_eq!(after, before, "heavy APOProcess allocated at block {block}");
            assert!(output.iter().all(|sample| sample.is_finite()));
        }
        // Silent input with a live Hall tail and delayed audio: still allocation-free.
        let silence = vec![0.0_f32; frames * 2];
        for block in 0..8 {
            let before = crossfx_apo_thread_allocs();
            run_block(&f, &silence, &mut output, frames as u32, BUFFER_SILENT);
            let after = crossfx_apo_thread_allocs();
            assert_eq!(
                after, before,
                "silent tail APOProcess allocated at block {block}"
            );
            assert!(output.iter().all(|sample| sample.is_finite()));
        }
        unsafe { f.cfg.UnlockForProcess() }.expect("Unlock");
        drop((f.apo, f.cfg, f.rt, f.notif, f.fmt, f.in_desc, f.out_desc));
        unsafe { outer_release(f.outer.cast::<c_void>()) };
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while DllCanUnloadNow() != S_OK && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(DllCanUnloadNow(), S_OK);
    }

    #[test]
    fn repeated_lock_unlock_cycles_leave_no_watcher_or_live_object() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        for cycle in 0..4 {
            let f = make_fixture(
                "{0.0.0.00000000}.{99999999-aaaa-bbbb-cccc-dddddddddddd}",
                MODE_DEFAULT,
                Some(blob_bytes(true, 1, DspParams::default())),
            );
            for _ in 0..2 {
                lock(&f, &f.fmt);
                let input = vec![0.1_f32; 480 * 2];
                let mut output = vec![0.0_f32; 480 * 2];
                for _ in 0..4 {
                    run_block(&f, &input, &mut output, 480, BUFFER_VALID);
                }
                unsafe { f.cfg.UnlockForProcess() }.expect("Unlock");
            }
            drop((f.apo, f.cfg, f.rt, f.notif, f.fmt, f.in_desc, f.out_desc));
            unsafe { outer_release(f.outer.cast::<c_void>()) };
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while DllCanUnloadNow() != S_OK && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(DllCanUnloadNow(), S_OK, "cycle {cycle}");
        }
    }

    #[test]
    fn custom_reverb_blob_reaches_the_apo_and_turning_it_off_is_safe() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let config =
            crossfx_core::ReverbConfig::for_algorithm(crossfx_core::ReverbAlgorithm::Cathedral);
        let mut params = DspParams {
            mode_reverb: config.to_mode_reverb(75),
            ..DspParams::default()
        };
        let f = make_fixture(
            "{0.0.0.00000000}.{dddddddd-1111-2222-3333-444444444444}",
            MODE_DEFAULT,
            Some(blob_bytes(true, 1, params)),
        );
        lock(&f, &f.fmt);
        let hb = wait_heartbeat(&f.store_state, |hb| {
            hb.state == ApoAckState::Processing && hb.applied_generation == 1
        });
        assert_eq!(
            hb.applied_minor,
            crossfx_core::apo::APO_BLOB_MINOR_V1_1,
            "the custom reverb extension arrives as v1.1"
        );
        let frames = 480_usize;
        let input: Vec<f32> = (0..frames * 2)
            .map(|i| ((i as f32) * 0.04).sin() * 0.2)
            .collect();
        let mut output = vec![0.0_f32; frames * 2];
        for block in 0..12 {
            output.fill(0.0);
            run_block(&f, &input, &mut output, frames as u32, BUFFER_VALID);
            assert!(
                output.iter().all(|s| s.is_finite()),
                "custom reverb block {block}: non-finite output"
            );
        }
        // Turn the reverb off through the same wire and keep processing: the fade-out must not
        // fault or emit non-finite samples.
        params.mode_reverb = ModeReverb::Off;
        f.store_state.lock().unwrap().user_blob = Some(blob_bytes(true, 2, params));
        let hb = wait_heartbeat(&f.store_state, |hb| hb.applied_generation == 2);
        assert_eq!(hb.state, ApoAckState::Processing);
        for block in 0..45 {
            output.fill(0.0);
            let flags = run_block(&f, &input, &mut output, frames as u32, BUFFER_VALID);
            assert_eq!(flags.0, BUFFER_VALID.0, "block {block}");
            assert!(
                output.iter().all(|s| s.is_finite()),
                "off block {block}: non-finite output"
            );
        }
        unsafe { f.cfg.UnlockForProcess() }.expect("Unlock");
        drop((f.apo, f.cfg, f.rt, f.notif, f.fmt, f.in_desc, f.out_desc));
        unsafe { outer_release(f.outer.cast::<c_void>()) };
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while DllCanUnloadNow() != S_OK && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(DllCanUnloadNow(), S_OK);
    }
}

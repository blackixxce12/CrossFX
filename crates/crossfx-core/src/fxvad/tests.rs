//! The FxSound driver's constants, the classifier (T-U20), ownership (T-U19) and the record reader
//! (driver design rev 3 §4.3, rev 2 §3.3, §4.3, §6.1).

use std::collections::BTreeMap;

use super::*;

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

/// The ids each INF of FxSound LLC's gives a devnode (`%DEV_NAME%` expanded), and its service
/// (`AddService=%DEV_NAME%`): fxsound-app `Installer/Drivers/…`.
fn inf_rows() -> Vec<(&'static str, Vec<String>, &'static str, DriverKind)> {
    vec![
        (
            "Version14/win10/x64/fxvad.inf",
            ids(&[r"Root\FXVAD", "*FXVAD"]),
            "FXVAD",
            DriverKind::Fxvad,
        ),
        (
            "Version14/win10/x86/fxvad.inf",
            ids(&[r"Root\FXVAD", "*FXVAD"]),
            "FXVAD",
            DriverKind::Fxvad,
        ),
        (
            "Version14/win10/arm64/fxvad.inf",
            ids(&[r"root\fxvad"]),
            "FXVAD",
            DriverKind::Fxvad,
        ),
        (
            "Version14/win7/x64/fxvad.inf",
            ids(&[r"Root\FXVAD", "*FXVAD"]),
            "FXVAD",
            DriverKind::Fxvad,
        ),
        (
            "Version13/dfx12x64.inf",
            ids(&["*DFX12"]),
            "DFX12",
            DriverKind::Dfx,
        ),
        (
            "Version11/dfx11_1x64.inf",
            ids(&["*DFX11_1"]),
            "DFX11_1",
            DriverKind::Dfx,
        ),
        (
            "Version11/unsigned/dfx11_0x64.inf",
            ids(&["*DFX11_0"]),
            "DFX11_0",
            DriverKind::Dfx,
        ),
    ]
}

#[test]
fn t_u20_every_inf_is_classified_with_and_without_its_service() {
    for (inf, hardware, service, kind) in inf_rows() {
        // A name that says nothing, so that only the service or the ids can decide.
        let base = DeviceFacts {
            hardware_ids: &hardware,
            friendly_name: "Speakers",
            adapter_name: "",
            ..DeviceFacts::default()
        };
        let bound = DeviceFacts {
            service: Some(service),
            ..base
        };
        assert_eq!(
            classify(&bound),
            Some(Classification {
                kind,
                basis: Basis::Service
            }),
            "{inf} with its service bound"
        );
        assert_eq!(
            classify(&base),
            Some(Classification {
                kind,
                basis: Basis::DeviceId
            }),
            "{inf} with no service bound"
        );
        // The ids as compatible ids instead of hardware ids, and in another case.
        let lower: Vec<String> = hardware.iter().map(|id| id.to_lowercase()).collect();
        let compatible = DeviceFacts {
            hardware_ids: &[],
            compatible_ids: &lower,
            ..base
        };
        assert_eq!(
            classify(&compatible).map(|c| c.kind),
            Some(kind),
            "{inf} by its compatible ids, lower-cased"
        );
        // The service in another case, with spaces round it (as a careless reader might pass it).
        let spaced = format!("  {}  ", service.to_lowercase());
        let lower_service = DeviceFacts {
            service: Some(&spaced),
            ..base
        };
        assert_eq!(
            classify(&lower_service).map(|c| c.kind),
            Some(kind),
            "{inf}"
        );
    }
}

#[test]
fn ids_revision_1_matched_wrongly_are_not_fxsounds() {
    // No DFX INF gives Root\DFX12 or Root\DFX11_1 (rev 2 §4.3).
    for id in [
        r"Root\DFX12",
        r"Root\DFX11_1",
        "FXVAD",
        r"ROOT\MEDIA\0000",
        "*FXVAD2",
    ] {
        let list = ids(&[id]);
        let facts = DeviceFacts {
            hardware_ids: &list,
            friendly_name: "Speakers",
            ..DeviceFacts::default()
        };
        assert_eq!(classify(&facts), None, "{id}");
    }
}

#[test]
fn a_foreign_service_decides_against_the_ids_and_the_names() {
    let hardware = ids(&[r"Root\FXVAD", "*FXVAD"]);
    let facts = DeviceFacts {
        service: Some("VBAudioVACMME"),
        hardware_ids: &hardware,
        friendly_name: "Speakers (FxSound Audio Enhancer)",
        adapter_name: "FxSound Audio Enhancer",
        ..DeviceFacts::default()
    };
    assert_eq!(classify(&facts), None);
    // An empty service is no service: the ids decide.
    let empty = DeviceFacts {
        service: Some("  "),
        ..facts
    };
    assert_eq!(
        classify(&empty).map(|c| c.basis),
        Some(Basis::DeviceId),
        "an empty service string is no service"
    );
}

#[test]
fn the_names_decide_last_as_in_1_0_and_never_on_a_hardware_bus() {
    let cases = [
        (
            "FxSound Speakers (FxSound Audio Enhancer)",
            "",
            Some(DriverKind::Fxvad),
        ),
        (
            "2- FxSound Speakers",
            "FxSound Audio Enhancer",
            Some(DriverKind::Fxvad),
        ),
        (
            "Speakers (DFX Audio Enhancer 11.1)",
            "",
            Some(DriverKind::Dfx),
        ),
        ("Speakers", "dfx audio enhancer", Some(DriverKind::Dfx)),
        // The endpoint's own name alone, without the driver's, is not enough (as in 1.0).
        ("FxSound Speakers", "", None),
        ("Speakers (Realtek(R) Audio)", "Realtek(R) Audio", None),
    ];
    for (friendly, adapter, expected) in cases {
        let facts = DeviceFacts {
            friendly_name: friendly,
            adapter_name: adapter,
            ..DeviceFacts::default()
        };
        let got = classify(&facts);
        assert_eq!(got.map(|c| c.kind), expected, "{friendly} / {adapter}");
        if got.is_some() {
            assert_eq!(got.map(|c| c.basis), Some(Basis::Name));
        }
        let usb = DeviceFacts {
            on_hardware_bus: true,
            ..facts
        };
        assert_eq!(classify(&usb), None, "{friendly} on a hardware bus");
    }
    // A service or an id still decides on a hardware bus: no USB device is bound to FXVAD by
    // naming itself.
    let facts = DeviceFacts {
        service: Some("FXVAD"),
        on_hardware_bus: true,
        ..DeviceFacts::default()
    };
    assert_eq!(classify(&facts).map(|c| c.kind), Some(DriverKind::Fxvad));
}

#[test]
fn a_crossfx_created_endpoint_with_a_name_that_says_nothing_is_found_by_service_or_id() {
    // The risk of §4.3: neither name contains "FxSound Audio Enhancer".
    let hardware = ids(&[HARDWARE_ID]);
    let facts = DeviceFacts {
        hardware_ids: &hardware,
        friendly_name: "Speakers",
        adapter_name: "Audio device",
        ..DeviceFacts::default()
    };
    assert_eq!(
        classify(&facts),
        Some(Classification {
            kind: DriverKind::Fxvad,
            basis: Basis::DeviceId
        })
    );
}

// ---- T-U19: ownership ------------------------------------------------------------------------

const RID: &str = "{6b1f0d1c-4a1e-4f43-9d6f-5f0c1d2e3a4b}";
const FIRST: u64 = 134_090_000_000_000_000;

fn record() -> RecordKeys {
    RecordKeys {
        record_id: RID.to_owned(),
        device_instance_id: r"ROOT\MEDIA\0001".to_owned(),
        device_first_install_date: Some(FIRST),
    }
}

fn tag(record_id: Option<&str>, created: bool, first: Option<u64>) -> TagRead {
    TagRead::Read(Tag {
        record_id: record_id.map(str::to_owned),
        created_by_crossfx: created,
        first_install_date: first,
    })
}

fn devnode(instance: &str, hardware: &str, first: Option<u64>, tag: TagRead) -> Devnode {
    Devnode {
        instance_id: instance.to_owned(),
        hardware_ids: vec![hardware.to_owned(), "*FXVAD".to_owned()],
        first_install_date: first,
        tag,
    }
}

#[test]
fn t_u19_with_a_record_the_tag_decides_where_it_can_be_read() {
    let rec = record();
    let ours = devnode(
        r"ROOT\MEDIA\0001",
        HARDWARE_ID,
        Some(FIRST),
        tag(Some(RID), true, Some(FIRST)),
    );
    assert_eq!(ownership(Some(&rec), &ours), Ownership::CrossFx);

    // The RecordId compares as a GUID: braces and case aside.
    let upper = devnode(
        r"root\media\0001",
        HARDWARE_ID,
        Some(FIRST),
        tag(Some("6B1F0D1C-4A1E-4F43-9D6F-5F0C1D2E3A4B"), true, None),
    );
    assert_eq!(ownership(Some(&rec), &upper), Ownership::CrossFx);

    // A tag of another run (another RecordId) — never ours, whatever else agrees.
    let other_run = devnode(
        r"ROOT\MEDIA\0001",
        HARDWARE_ID,
        Some(FIRST),
        tag(
            Some("{00000000-0000-0000-0000-000000000001}"),
            true,
            Some(FIRST),
        ),
    );
    assert_eq!(ownership(Some(&rec), &other_run), Ownership::Other);

    // A tag read without pid 2 is not ours, and does not fall back to (b).
    let partial = devnode(
        r"ROOT\MEDIA\0001",
        HARDWARE_ID,
        Some(FIRST),
        tag(None, true, Some(FIRST)),
    );
    assert_eq!(ownership(Some(&rec), &partial), Ownership::Other);

    // Another instance id, even with our tag on it: the record names one devnode.
    let elsewhere = devnode(
        r"ROOT\MEDIA\0000",
        HARDWARE_ID,
        Some(FIRST),
        tag(Some(RID), true, Some(FIRST)),
    );
    assert_eq!(ownership(Some(&rec), &elsewhere), Ownership::Other);
}

#[test]
fn t_u19_with_a_record_and_no_readable_tag_the_spelling_and_first_install_decide() {
    let rec = record();
    for tag_state in [TagRead::Absent, TagRead::Unreadable] {
        let ours = devnode(
            r"ROOT\MEDIA\0001",
            HARDWARE_ID,
            Some(FIRST),
            tag_state.clone(),
        );
        assert_eq!(
            ownership(Some(&rec), &ours),
            Ownership::CrossFx,
            "{tag_state:?}"
        );

        // FxSound's spellings: x64's Root\FXVAD and ARM64's root\fxvad.
        for foreign in [r"Root\FXVAD", r"root\fxvad", "*FXVAD"] {
            let theirs = devnode(r"ROOT\MEDIA\0001", foreign, Some(FIRST), tag_state.clone());
            assert_eq!(
                ownership(Some(&rec), &theirs),
                Ownership::Other,
                "{foreign}, {tag_state:?}"
            );
        }

        // A devnode re-created at the recorded instance id: our spelling, a later first install.
        let recreated = devnode(
            r"ROOT\MEDIA\0001",
            HARDWARE_ID,
            Some(FIRST + 1),
            tag_state.clone(),
        );
        assert_eq!(ownership(Some(&rec), &recreated), Ownership::Other);

        // A first-install date missing on either side never agrees.
        let unknown = devnode(r"ROOT\MEDIA\0001", HARDWARE_ID, None, tag_state.clone());
        assert_eq!(ownership(Some(&rec), &unknown), Ownership::Other);
        let before_e6 = RecordKeys {
            device_first_install_date: None,
            ..record()
        };
        assert_eq!(ownership(Some(&before_e6), &ours), Ownership::Other);

        // The first hardware id only: our spelling second in the list is not ours.
        let mut second = ours.clone();
        second.hardware_ids = vec![r"Root\FXVAD".to_owned(), HARDWARE_ID.to_owned()];
        assert_eq!(ownership(Some(&rec), &second), Ownership::Other);

        // No hardware ids at all.
        let mut none = ours.clone();
        none.hardware_ids.clear();
        assert_eq!(ownership(Some(&rec), &none), Ownership::Other);
    }
}

#[test]
fn t_u19_a_record_without_an_instance_id_owns_nothing() {
    let rec = RecordKeys {
        device_instance_id: String::new(),
        ..record()
    };
    let node = devnode(
        "",
        HARDWARE_ID,
        Some(FIRST),
        tag(Some(RID), true, Some(FIRST)),
    );
    assert_eq!(ownership(Some(&rec), &node), Ownership::Other);
}

#[test]
fn t_u19_without_a_record_only_a_crossfx_tag_with_the_same_first_install_owns() {
    let ours = devnode(
        r"ROOT\MEDIA\0003",
        HARDWARE_ID,
        Some(FIRST),
        tag(Some(RID), true, Some(FIRST)),
    );
    assert_eq!(ownership(None, &ours), Ownership::CrossFx);

    let not_created = devnode(
        r"ROOT\MEDIA\0003",
        HARDWARE_ID,
        Some(FIRST),
        tag(Some(RID), false, Some(FIRST)),
    );
    assert_eq!(ownership(None, &not_created), Ownership::Other);

    let other_first = devnode(
        r"ROOT\MEDIA\0003",
        HARDWARE_ID,
        Some(FIRST + 10),
        tag(Some(RID), true, Some(FIRST)),
    );
    assert_eq!(ownership(None, &other_first), Ownership::Other);

    let no_first = devnode(
        r"ROOT\MEDIA\0003",
        HARDWARE_ID,
        None,
        tag(Some(RID), true, Some(FIRST)),
    );
    assert_eq!(ownership(None, &no_first), Ownership::Other);

    // Without a record and without a tag nothing is ours, our spelling included.
    for tag_state in [TagRead::Absent, TagRead::Unreadable] {
        let bare = devnode(r"ROOT\MEDIA\0003", HARDWARE_ID, Some(FIRST), tag_state);
        assert_eq!(ownership(None, &bare), Ownership::Other);
    }
}

// ---- the constants -----------------------------------------------------------------------------

#[test]
fn the_constants_hold_the_designs_values() {
    assert_eq!(HARDWARE_ID, r"ROOT\FXVAD");
    assert_eq!(RECORD_KEY, r"SOFTWARE\CrossFX\Fxvad");
    assert_eq!(INSTALL_KEY, r"SOFTWARE\CrossFX");
    assert_eq!(SOURCE_TAG, "v14.1.0.0");
    assert!(SOURCE_COMMIT.starts_with("2771cd28") && SOURCE_COMMIT.len() == 40);
    assert_eq!(
        FXSOUND_UPGRADE_CODE,
        "{1CA2081B-0D5A-41DF-86E8-2788204CE340}"
    );
    let x64 = bundled_for("X64").expect("x64 is bundled");
    assert_eq!(x64.version.to_string(), "14.1.0.0");
    assert_eq!(x64.date, "2021-03-17");
    assert_eq!(bundled_for("arm64"), None, "no ARM64 build yet (§2.9)");
    assert_eq!(
        TAG_CATEGORY.to_string(),
        "{80ee8085-ea11-4706-85cc-23d4fcf00597}"
    );
    // Custom properties need pid ≥ 2, and every pid is its own.
    let pids = [
        tag_pid::RECORD_ID,
        tag_pid::CREATED_BY,
        tag_pid::INSTALL_TIME,
        tag_pid::PACKAGES,
        tag_pid::INF_SHA256,
        tag_pid::ARCH,
        tag_pid::CREATED_BY_CROSSFX,
        tag_pid::FIRST_INSTALL_DATE,
        tag_pid::KEPT_AT_UNINSTALL,
    ];
    assert_eq!(pids, [2, 3, 4, 5, 6, 7, 8, 9, 10]);
    // Our spelling is none of FxSound's, but Windows takes it for the same id.
    assert_eq!(device_id_kind(HARDWARE_ID), Some(DriverKind::Fxvad));
    assert!(!DEVICE_IDS.iter().any(|(id, _)| *id == HARDWARE_ID));
}

#[test]
fn driver_versions_parse_and_order_part_by_part() {
    let v = |t: &str| DriverVersion::parse(t).expect(t);
    assert_eq!(v("14.1.0.0"), DriverVersion([14, 1, 0, 0]));
    assert_eq!(v(" 12.0.0.0 "), DriverVersion([12, 0, 0, 0]));
    assert_eq!(v("14.1"), DriverVersion([14, 1, 0, 0]));
    assert!(v("14.2.0.0") > v("14.1.0.0"));
    assert!(v("14.1.0.10") > v("14.1.0.9"));
    assert!(v("14.0.0.1") < v("14.1.0.0"), "the ARM64 package is older");
    for bad in ["", "14..0", "a.b", "1.2.3.4.5", "70000.0", "-1"] {
        assert_eq!(DriverVersion::parse(bad), None, "{bad:?}");
    }
    assert_eq!(v("14.1.0.0").cmp_bundled("x64"), Some(Ordering::Equal));
    assert_eq!(v("14.2.0.0").cmp_bundled("x64"), Some(Ordering::Greater));
    assert_eq!(v("14.2.0.0").cmp_bundled("arm64"), None);
}

// ---- the record reader -------------------------------------------------------------------------

fn values(pairs: &[(&str, RegValue)]) -> BTreeMap<String, RegValue> {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect()
}

fn read(map: &BTreeMap<String, RegValue>) -> Option<Record> {
    Record::from_values(|name| map.get(name).cloned())
}

#[test]
fn a_full_record_reads_back() {
    let first = filetime_to_iso(FIRST);
    let map = values(&[
        (value::RECORD_VERSION, RegValue::Dword(1)),
        (value::RECORD_ID, RegValue::Sz(RID.to_owned())),
        (value::STATE, RegValue::Sz("RebootPending".to_owned())),
        (
            value::DEVICE_INSTANCE_ID,
            RegValue::Sz(r"ROOT\MEDIA\0001".to_owned()),
        ),
        (value::HARDWARE_ID, RegValue::Sz(HARDWARE_ID.to_owned())),
        (
            value::PACKAGES,
            RegValue::MultiSz(ids(&["oem42.inf;ABCDEF;added=1;14.1.0.0", "garbage"])),
        ),
        (
            value::INSTALLED_VERSION,
            RegValue::Sz("14.1.0.0".to_owned()),
        ),
        (value::INSTALLED_DATE, RegValue::Sz("2021-03-17".to_owned())),
        (value::DEVICE_FIRST_INSTALL_DATE, RegValue::Sz(first)),
        (
            value::DEFAULTS_BEFORE,
            RegValue::MultiSz(ids(&[
                "console={0.0.0.00000000}.{aaaa}",
                "multimedia={0.0.0.00000000}.{aaaa}",
                "communications=",
            ])),
        ),
        (value::DEFAULTS_RESTORE, RegValue::Sz("pending".to_owned())),
        (
            value::DEFAULTS_USER,
            RegValue::Sz("S-1-5-21-1-2-3-1001".to_owned()),
        ),
    ]);
    let record = read(&map).expect("a record");
    assert_eq!(record.version, 1);
    assert_eq!(record.keys, record_keys_for(&record.keys.record_id));
    assert_eq!(record.state, Some(RecordState::RebootPending));
    assert_eq!(record.hardware_id.as_deref(), Some(HARDWARE_ID));
    assert_eq!(
        record.packages,
        vec![PackageEntry {
            published_name: "oem42.inf".to_owned(),
            inf_sha256: "abcdef".to_owned(),
            added: true,
            version: "14.1.0.0".to_owned(),
        }]
    );
    assert_eq!(record.installed_version, DriverVersion::parse("14.1.0.0"));
    assert_eq!(
        record.installed_date,
        crate::fxvad::DriverDate::parse_iso("2021-03-17")
    );
    assert_eq!(
        record.defaults_before.get(Role::Console),
        Some("{0.0.0.00000000}.{aaaa}")
    );
    assert_eq!(record.defaults_before.get(Role::Communications), None);
    assert_eq!(record.defaults_restore, Some(DefaultsRestore::Pending));
    assert_eq!(record.defaults_user.as_deref(), Some("S-1-5-21-1-2-3-1001"));
}

fn record_keys_for(id: &str) -> RecordKeys {
    RecordKeys {
        record_id: id.to_owned(),
        ..record()
    }
}

#[test]
fn a_record_is_read_leniently_and_only_a_version_and_an_id_make_one() {
    let base = [
        (value::RECORD_VERSION, RegValue::Dword(1)),
        (value::RECORD_ID, RegValue::Sz(RID.to_owned())),
    ];
    let record = read(&values(&base)).expect("version and id suffice");
    assert_eq!(record.keys.device_instance_id, "");
    assert_eq!(record.keys.device_first_install_date, None);
    assert!(record.defaults_before.is_none());
    assert_eq!(record.state, None);

    // A later version's record is read by the fields this one knows.
    let mut later = values(&base);
    later.insert(value::RECORD_VERSION.to_owned(), RegValue::Dword(7));
    later.insert(value::STATE.to_owned(), RegValue::Sz("Adopting".to_owned()));
    later.insert("SomethingNew".to_owned(), RegValue::Qword(5));
    let record = read(&later).expect("a later version");
    assert_eq!(record.version, 7);
    assert_eq!(
        record.state,
        Some(RecordState::Other("Adopting".to_owned()))
    );
    assert_eq!(RecordState::Other("Adopting".to_owned()).key(), "Adopting");

    // No version, version 0, a version of the wrong type, no id: no record.
    for broken in [
        vec![(value::RECORD_ID, RegValue::Sz(RID.to_owned()))],
        vec![
            (value::RECORD_VERSION, RegValue::Dword(0)),
            (value::RECORD_ID, RegValue::Sz(RID.to_owned())),
        ],
        vec![
            (value::RECORD_VERSION, RegValue::Sz("1".to_owned())),
            (value::RECORD_ID, RegValue::Sz(RID.to_owned())),
        ],
        vec![(value::RECORD_VERSION, RegValue::Dword(1))],
        vec![
            (value::RECORD_VERSION, RegValue::Dword(1)),
            (value::RECORD_ID, RegValue::Sz("  ".to_owned())),
        ],
    ] {
        assert_eq!(read(&values(&broken)), None, "{broken:?}");
    }

    // Values of the wrong type or form are left out, never an error.
    let mut odd = values(&base);
    odd.insert(value::DEVICE_INSTANCE_ID.to_owned(), RegValue::Dword(3));
    odd.insert(
        value::DEVICE_FIRST_INSTALL_DATE.to_owned(),
        RegValue::Sz("yesterday".to_owned()),
    );
    odd.insert(
        value::DEFAULTS_BEFORE.to_owned(),
        RegValue::Sz("console=x".to_owned()),
    );
    odd.insert(
        value::DEFAULTS_RESTORE.to_owned(),
        RegValue::Sz("maybe".to_owned()),
    );
    odd.insert(
        value::INSTALLED_VERSION.to_owned(),
        RegValue::Sz("new".to_owned()),
    );
    odd.insert(
        value::INSTALLED_DATE.to_owned(),
        RegValue::Sz("17.03.2021".to_owned()),
    );
    let record = read(&odd).expect("still a record");
    assert_eq!(record.keys.device_instance_id, "");
    assert_eq!(record.keys.device_first_install_date, None);
    assert!(record.defaults_before.is_none());
    assert_eq!(record.defaults_restore, None);
    assert_eq!(record.installed_version, None);
    assert_eq!(record.installed_date, None);
}

#[test]
fn the_defaults_before_lines_round_trip_and_none_is_an_empty_id() {
    let mut defaults = DefaultsBefore::default();
    assert!(defaults.is_none());
    assert_eq!(
        defaults.to_lines(),
        ids(&["console=", "multimedia=", "communications="])
    );
    defaults.set(Role::Console, Some("{a}".to_owned()));
    defaults.set(Role::Communications, Some("{c}".to_owned()));
    defaults.set(Role::Multimedia, Some("   ".to_owned()));
    assert_eq!(defaults.get(Role::Multimedia), None);
    let lines = defaults.to_lines();
    assert_eq!(
        lines,
        ids(&["console={a}", "multimedia=", "communications={c}"])
    );
    assert_eq!(DefaultsBefore::from_lines(&lines), defaults);
    // Unknown and malformed lines are ignored; names compare without case.
    let read = DefaultsBefore::from_lines(&ids(&["Console={x}", "speakers={y}", "nonsense"]));
    assert_eq!(read.get(Role::Console), Some("{x}"));
    assert_eq!(read.get(Role::Multimedia), None);
    assert_eq!(
        Role::ALL.map(Role::key),
        ["console", "multimedia", "communications"]
    );
}

#[test]
fn package_entries_round_trip_and_refuse_other_forms() {
    let entry = PackageEntry::parse("oem7.inf;0A1B;added=0;14.1.0.0").expect("an entry");
    assert!(!entry.added);
    assert_eq!(entry.inf_sha256, "0a1b");
    assert_eq!(entry.to_string(), "oem7.inf;0a1b;added=0;14.1.0.0");
    assert_eq!(PackageEntry::parse(&entry.to_string()), Some(entry));
    for bad in [
        "",
        "oem7.inf;0a1b;added=2;14.1.0.0",
        "oem7.inf;0a1b;14.1.0.0",
        "oem7.inf;0a1b;added=1;14.1.0.0;extra",
        ";0a1b;added=1;14.1.0.0",
    ] {
        assert_eq!(PackageEntry::parse(bad), None, "{bad:?}");
    }
    assert_eq!(
        DefaultsRestore::parse(" Done "),
        Some(DefaultsRestore::Done)
    );
    assert_eq!(DefaultsRestore::Pending.key(), "pending");
}

#[test]
fn filetimes_are_written_exact_to_the_tick_and_read_back() {
    // 1970-01-01, the Unix epoch.
    assert_eq!(
        filetime_to_iso(116_444_736_000_000_000),
        "1970-01-01T00:00:00.0000000Z"
    );
    // 2021-03-17 00:00:00 UTC is 1615939200 Unix seconds.
    let driver_date = 116_444_736_000_000_000 + 1_615_939_200 * 10_000_000;
    assert_eq!(filetime_to_iso(driver_date), "2021-03-17T00:00:00.0000000Z");
    // A leap day with a fraction.
    let leap = 116_444_736_000_000_000 + 1_709_210_096 * 10_000_000 + 1_234_567;
    let text = filetime_to_iso(leap);
    assert_eq!(text, "2024-02-29T12:34:56.1234567Z");
    assert_eq!(iso_to_filetime(&text), Some(leap));
    for t in [FIRST, FIRST + 1, driver_date, 133_000_000_000_000_001] {
        assert_eq!(iso_to_filetime(&filetime_to_iso(t)), Some(t), "{t}");
    }
    for bad in [
        "",
        "2024-02-30T00:00:00.0000000Z",
        "2023-02-29T00:00:00.0000000Z",
        "2024-13-01T00:00:00.0000000Z",
        "2024-01-01T24:00:00.0000000Z",
        "2024-01-01 00:00:00.0000000Z",
        "2024-01-01T00:00:00Z",
        "1969-12-31T23:59:59.0000000Z",
        "2024-01-01T00:00:00.000000xZ",
        "+024-01-01T00:00:00.0000000Z",
    ] {
        assert_eq!(iso_to_filetime(bad), None, "{bad:?}");
    }
}

/// T-U27's reading side and R11's restart (driver design §3.2 item 8, §4.2): `FxvadOutcome` 12,
/// 13, 20 and 21 are the failures entry 3 shows; 30 waits for a boot newer than its time.
#[test]
fn the_outcome_reads_as_a_failure_or_a_restart_still_due() {
    for code in [12, 13, 20, 21] {
        assert_eq!(install_failed(Some(code)), Some(code));
    }
    for code in [0, 1, 3, 5, 9, 11, 14, 22, 30] {
        assert_eq!(install_failed(Some(code)), None, "{code}");
    }
    assert_eq!(install_failed(None), None);
    let written = 133_000_000_000_000_000;
    assert!(restart_pending(Some(30), Some(written), Some(written - 1)));
    assert!(restart_pending(Some(30), Some(written), Some(written)));
    assert!(
        !restart_pending(Some(30), Some(written), Some(written + 1)),
        "booted since"
    );
    assert!(
        restart_pending(Some(30), Some(written), None),
        "no boot time: still due"
    );
    assert!(
        !restart_pending(Some(30), None, Some(written)),
        "no time: nothing waits"
    );
    assert!(!restart_pending(Some(0), Some(written), Some(written - 1)));
    assert!(!restart_pending(None, Some(written), Some(written - 1)));
}

/// The `.msi`'s restart (driver design rev 3 §3.5 item 5, open point 6): only this run's exit 30.
#[test]
fn the_msi_asks_for_a_restart_only_after_its_own_runs_exit_30() {
    let start = 133_000_000_000_000_000;
    assert!(restart_after_run(Some(30), Some(start), start));
    assert!(restart_after_run(Some(30), Some(start + 1), start));
    assert!(
        !restart_after_run(Some(30), Some(start - 1), start),
        "an earlier run's"
    );
    assert!(!restart_after_run(Some(30), None, start), "no time");
    assert!(!restart_after_run(None, Some(start + 1), start));
    for code in [0, 2, 3, 12, 13, 20, 21] {
        assert!(
            !restart_after_run(Some(code), Some(start + 1), start),
            "{code}"
        );
    }
}

/// R2: a run whose helper left no outcome of its own is recorded as the helper's "failed, nothing
/// left" (20), which entry 3 reads as `install_failed`; a run that has its own outcome keeps it.
#[test]
fn a_run_without_an_outcome_of_its_own_is_recorded_as_failed() {
    assert!(install_failed(Some(OUTCOME_INSTALLER_FAILED)).is_some());
    assert!(OUTCOME_FAILURES.contains(&OUTCOME_INSTALLER_FAILED));
    let start = 133_000_000_000_000_000;
    assert!(run_wrote_outcome(Some(0), Some(start), start));
    assert!(run_wrote_outcome(Some(2), Some(start + 1), start));
    assert!(run_wrote_outcome(Some(30), Some(start + 9), start));
    assert!(
        !run_wrote_outcome(Some(0), Some(start - 1), start),
        "an earlier run's value does not stand for this run"
    );
    assert!(!run_wrote_outcome(Some(0), None, start), "no time");
    assert!(!run_wrote_outcome(None, Some(start + 1), start), "no code");
    assert!(!run_wrote_outcome(None, None, start), "nothing at all");
}

/// The product rule the helper and the engine share (wave 2 fix round 2, r3): only a per-machine
/// registration of FxSound's UpgradeCode counts; a failed query counts as installed (fail closed).
#[test]
fn only_a_per_machine_registration_counts_as_fxsound_installed() {
    use MachineRegistration as M;
    assert_eq!(M::from_answer(0), M::Registered);
    assert_eq!(M::from_answer(234), M::Registered, "ERROR_MORE_DATA");
    assert_eq!(
        M::from_answer(1605),
        M::NotPerMachine,
        "ERROR_UNKNOWN_PRODUCT"
    );
    assert_eq!(M::from_answer(5), M::Failed(5));

    let cases = [
        (None, vec![], ProductQuery::NotInstalled, false),
        (Some(1610), vec![], ProductQuery::Failed(1610), true),
        (None, vec![M::Registered], ProductQuery::Installed, true),
        (
            None,
            vec![M::NotPerMachine, M::Registered],
            ProductQuery::Installed,
            true,
        ),
        (
            None,
            vec![M::NotPerMachine],
            ProductQuery::PerUserOnly,
            false,
        ),
        (
            None,
            vec![M::NotPerMachine, M::NotPerMachine],
            ProductQuery::PerUserOnly,
            false,
        ),
        (
            None,
            vec![M::NotPerMachine, M::Failed(5)],
            ProductQuery::Failed(5),
            true,
        ),
    ];
    for (error, related, answer, installed) in cases {
        let got = product_query(error, &related);
        assert_eq!(got, answer, "{error:?} {related:?}");
        assert_eq!(got.installed(), installed, "{got:?}");
    }
}

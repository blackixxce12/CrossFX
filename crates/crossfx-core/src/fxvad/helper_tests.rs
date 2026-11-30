//! The helper's formats: T-U2 (DriverVer and the PnP order) and T-U18 (the record written and read
//! back, a higher `RecordVersion` never lowered), the tag and the rebuilt record (driver design
//! rev 2 §6.1, rev 3 §7.1).

use std::collections::BTreeMap;

use super::*;

fn ver(text: &str) -> DriverVer {
    DriverVer::parse_inf(text).expect("a DriverVer")
}

#[test]
fn t_u2_driver_ver_parses_the_inf_form() {
    let bundled = ver("03/17/2021,14.1.0.0");
    assert_eq!(bundled.date, DriverDate::new(2021, 3, 17).unwrap());
    assert_eq!(bundled.version, DriverVersion([14, 1, 0, 0]));
    assert_eq!(bundled.to_inf(), "03/17/2021,14.1.0.0");
    // One-digit month and day, spaces: the INF syntax allows both.
    assert_eq!(
        ver(" 3/7/2021 , 14.1 ").date,
        DriverDate::new(2021, 3, 7).unwrap()
    );
    assert_eq!(ver("3/7/2021,14.1").version, DriverVersion([14, 1, 0, 0]));
    for bad in [
        "",
        "14.1.0.0",
        "03/17/2021",
        "13/17/2021,14.1.0.0",
        "02/30/2021,14.1.0.0",
        "03/17/1969,14.1.0.0",
        "03/17/2021,14.x",
        "03/17/2021,1.2.3.4.5",
        "03-17-2021,14.1.0.0",
        "03/17/2021/1,14.1.0.0",
    ] {
        assert_eq!(DriverVer::parse_inf(bad), None, "{bad:?}");
    }
}

#[test]
fn t_u2_the_bundle_is_the_manifests_driver_ver() {
    // manifest.toml's `driver_ver = "03/17/2021,14.1.0.0"` (T-U1 ties BUNDLED to it).
    assert_eq!(DriverVer::bundled("x64"), Some(ver("03/17/2021,14.1.0.0")));
    assert_eq!(DriverVer::bundled("X64"), Some(ver("03/17/2021,14.1.0.0")));
    assert_eq!(DriverVer::bundled("arm64"), None);
}

#[test]
fn t_u2_the_driver_date_property_is_a_filetime_at_midnight_utc() {
    let date = DriverDate::new(2021, 3, 17).unwrap();
    let midnight = date.to_filetime();
    assert_eq!(DriverDate::from_filetime(midnight), Some(date));
    // Any time of that UTC day is that day; the next tick after it is the next day.
    assert_eq!(
        DriverDate::from_filetime(midnight + 86_400 * 10_000_000 - 1),
        Some(date)
    );
    assert_eq!(
        DriverDate::from_filetime(midnight + 86_400 * 10_000_000),
        DriverDate::new(2021, 3, 18)
    );
    assert_eq!(filetime_to_iso(midnight), "2021-03-17T00:00:00.0000000Z");
    assert_eq!(DriverDate::from_filetime(0), None);
    assert_eq!(DriverDate::parse_iso("2021-03-17"), Some(date));
    assert_eq!(date.to_string(), "2021-03-17");
    for bad in [
        "2021-3-17",
        "2021-02-29",
        "21-03-17",
        "2021/03/17",
        "2021-03-17Z",
    ] {
        assert_eq!(DriverDate::parse_iso(bad), None, "{bad:?}");
    }
    assert_eq!(
        DriverDate::parse_iso("2024-02-29"),
        DriverDate::new(2024, 2, 29)
    );
}

#[test]
fn t_u2_the_later_date_wins_then_the_higher_version() {
    let bundled = ver("03/17/2021,14.1.0.0");
    // Same date: the version decides.
    assert!(ver("03/17/2021,14.1.0.1") > bundled);
    assert!(ver("03/17/2021,14.0.9.9") < bundled);
    assert_eq!(
        ver("03/17/2021,14.1").rank(&bundled),
        std::cmp::Ordering::Equal
    );
    // The ARM64 case: a later date with a lower version outranks the bundle, as PnP ranks it.
    let arm64 = ver("06/01/2021,13.0.0.0");
    assert!(arm64 > bundled);
    assert_eq!(arm64.rank(&bundled), std::cmp::Ordering::Greater);
    // An earlier date with a higher version does not.
    assert!(ver("01/01/2021,99.0.0.0") < bundled);
    // Years and months before days.
    assert!(ver("01/01/2022,1.0.0.0") > ver("12/31/2021,99.0.0.0"));
    assert!(ver("04/01/2021,1.0.0.0") > ver("03/31/2021,99.0.0.0"));
}

fn store(record: &RecordData, existing: Option<u32>) -> BTreeMap<String, RegValue> {
    record
        .to_values(existing)
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

fn full_record() -> RecordData {
    let mut record = RecordData::new("{2b1f0c7e-1111-4a2b-8c3d-000000000001}", "x64");
    record.state = Some(RecordState::Installed);
    record.devnode_step = Some(DevnodeStep::Installed);
    record.device_instance_id = Some(r"ROOT\MEDIA\0003".into());
    record.packages = vec![PackageEntry {
        published_name: "oem42.inf".into(),
        inf_sha256: "ba175cfddd91b87bdda3f1df2a70249e1742e846b843381eb0438b70f91a110a".into(),
        added: true,
        version: "14.1.0.0".into(),
    }];
    record.previous = Some(previous_line("oem7.inf", Some(&ver("01/01/2020,13.0.0.0"))));
    record.installed_version = Some("14.1.0.0".into());
    record.installed_date = Some("2021-03-17".into());
    record.device_install_date = Some(133_900_000_000_000_001);
    record.device_driver_inf_path = Some("oem42.inf".into());
    record.device_first_install_date = Some(133_900_000_000_000_000);
    record.found_before = vec![
        found_devnode_line(
            r"ROOT\MEDIA\0000",
            Some("FXVAD"),
            Some(&ver("03/17/2021,14.1.0.0")),
        ),
        found_devnode_line(r"ROOT\MEDIA\0001", None, None),
        found_package_line("oem12.inf", &ver("03/17/2021,14.1.0.0")),
    ];
    let mut defaults = DefaultsBefore::default();
    defaults.set(Role::Console, Some("{0.0.0.00000000}.{aaaa}".into()));
    record.defaults_before = Some(defaults);
    record.defaults_restore = Some(DefaultsRestore::Pending);
    record.defaults_user = Some("S-1-5-21-1-2-3-1001".into());
    record.defaults_moved = Some(vec![Role::Console, Role::Communications]);
    record.defaults_restored = Some(vec![Role::Console]);
    record.installed_by = Some("CrossFX 1.1.0".into());
    record.installed_at = Some(filetime_to_iso(133_900_000_000_000_002));
    record
}

#[test]
fn t_u18_the_whole_record_is_written_and_read_back() {
    let record = full_record();
    let map = store(&record, None);
    let back = RecordData::from_values(|name| map.get(name).cloned()).expect("a record");
    assert_eq!(back, record);
    // The app's lenient reader reads the same values the same way.
    let read = Record::from_values(|name| map.get(name).cloned()).expect("a record");
    assert_eq!(read.keys, record.keys());
    assert_eq!(read.state, Some(RecordState::Installed));
    assert_eq!(read.packages, record.packages);
    assert_eq!(read.installed_version, Some(DriverVersion([14, 1, 0, 0])));
    assert_eq!(read.defaults_restore, Some(DefaultsRestore::Pending));
    assert_eq!(read.defaults_user.as_deref(), Some("S-1-5-21-1-2-3-1001"));
    // The FILETIMEs are written in wave 1's form, exact to the tick.
    assert_eq!(
        map.get(value::DEVICE_FIRST_INSTALL_DATE),
        Some(&RegValue::Sz(filetime_to_iso(133_900_000_000_000_000)))
    );
    assert_eq!(
        map.get(value::DEFAULTS_BEFORE),
        Some(&RegValue::MultiSz(vec![
            "console={0.0.0.00000000}.{aaaa}".into(),
            "multimedia=".into(),
            "communications=".into()
        ]))
    );
    assert_eq!(
        map.get(value::DEFAULTS_MOVED),
        Some(&RegValue::MultiSz(vec![
            "console".into(),
            "communications".into()
        ]))
    );
    assert_eq!(
        map.get(value::DEFAULTS_RESTORED),
        Some(&RegValue::MultiSz(vec!["console".into()]))
    );
    // Every value written is one the helper knows and deletes with the record.
    for name in map.keys() {
        assert!(RECORD_VALUE_NAMES.contains(&name.as_str()), "{name}");
    }
}

#[test]
fn t_u18_a_higher_record_version_is_read_and_never_lowered() {
    let mut map = store(&full_record(), None);
    assert_eq!(map.get(value::RECORD_VERSION), Some(&RegValue::Dword(1)));
    map.insert(value::RECORD_VERSION.into(), RegValue::Dword(7));
    map.insert("SomethingNewer".into(), RegValue::Sz("kept".into()));
    let read = RecordData::from_values(|name| map.get(name).cloned()).expect("read");
    assert_eq!(read.version, 7);
    // Written back, by this version or over the key as it stands, the version stays 7.
    assert_eq!(
        read.to_values(None)[0],
        (value::RECORD_VERSION, RegValue::Dword(7))
    );
    let fresh = RecordData::new("{x}", "x64");
    assert_eq!(
        fresh.to_values(Some(7))[0],
        (value::RECORD_VERSION, RegValue::Dword(7))
    );
    assert_eq!(
        fresh.to_values(Some(0))[0],
        (value::RECORD_VERSION, RegValue::Dword(RECORD_VERSION))
    );
}

#[test]
fn t_u18_a_partial_or_malformed_record_is_read_leniently() {
    let mut map = BTreeMap::new();
    assert_eq!(RecordData::from_values(|n: &str| map.get(n).cloned()), None);
    map.insert(value::RECORD_VERSION.to_owned(), RegValue::Dword(1));
    assert_eq!(RecordData::from_values(|n: &str| map.get(n).cloned()), None);
    map.insert(value::RECORD_ID.to_owned(), RegValue::Sz("{id}".into()));
    map.insert(value::STATE.to_owned(), RegValue::Sz("Installing".into()));
    map.insert(value::DEVNODE_STEP.to_owned(), RegValue::Dword(3));
    map.insert(
        value::DEVICE_FIRST_INSTALL_DATE.to_owned(),
        RegValue::Sz("yesterday".into()),
    );
    map.insert(
        value::PACKAGES.to_owned(),
        RegValue::MultiSz(vec!["oem1.inf;ab;added=1;14.1.0.0".into(), "junk".into()]),
    );
    let read = RecordData::from_values(|n| map.get(n).cloned()).expect("a record");
    assert_eq!(read.state, Some(RecordState::Installing));
    assert_eq!(read.devnode_step, None);
    assert_eq!(read.device_first_install_date, None);
    assert_eq!(read.packages.len(), 1);
    assert_eq!(read.defaults_before, None);
    map.insert(value::RECORD_VERSION.to_owned(), RegValue::Dword(0));
    assert_eq!(RecordData::from_values(|n| map.get(n).cloned()), None);
}

#[test]
fn the_devnode_steps_round_trip_in_order() {
    for step in [
        DevnodeStep::Created,
        DevnodeStep::Registered,
        DevnodeStep::Tagged,
        DevnodeStep::Installed,
    ] {
        assert_eq!(DevnodeStep::parse(step.key()), Some(step));
    }
    assert!(DevnodeStep::Created < DevnodeStep::Registered);
    assert!(DevnodeStep::Tagged < DevnodeStep::Installed);
    assert_eq!(DevnodeStep::parse("created"), None);
}

fn tag_map(tag: &TagData) -> BTreeMap<u32, TagValue> {
    tag.to_properties().into_iter().collect()
}

#[test]
fn the_tag_is_written_and_read_back_and_pid_9_is_the_records_filetime() {
    let record = full_record();
    let mut tag = TagData::created(
        &record.record_id,
        "CrossFX 1.1.0",
        133_900_000_000_000_002,
        "ba175cfddd91b87bdda3f1df2a70249e1742e846b843381eb0438b70f91a110a",
        "x64",
    );
    let created = tag_map(&tag);
    assert_eq!(
        created.keys().copied().collect::<Vec<_>>(),
        vec![2, 3, 4, 5, 6, 7, 8]
    );
    assert_eq!(created.get(&8), Some(&TagValue::U32(1)));
    // E6: pid 9 is the FILETIME the record's DeviceFirstInstallDate holds as text.
    tag.first_install_date = record.device_first_install_date;
    tag.packages.clone_from(&record.packages);
    let map = tag_map(&tag);
    assert_eq!(
        map.get(&tag_pid::FIRST_INSTALL_DATE),
        Some(&TagValue::FileTime(133_900_000_000_000_000))
    );
    let back = TagData::from_properties(|pid| map.get(&pid).cloned()).expect("a tag");
    assert_eq!(back, tag);
    // Ownership without a record: the tag's pid 9 against the devnode's live FirstInstallDate.
    let devnode = Devnode {
        instance_id: r"ROOT\MEDIA\0003".into(),
        hardware_ids: vec![HARDWARE_ID.into()],
        first_install_date: Some(133_900_000_000_000_000),
        tag: TagRead::Read(back.ownership_tag()),
    };
    assert_eq!(ownership(None, &devnode), Ownership::CrossFx);
    assert_eq!(
        ownership(Some(&record.keys()), &devnode),
        Ownership::CrossFx
    );
    // forget's pid 10.
    tag.kept_at_uninstall = Some(kept_at_uninstall(133_900_000_000_000_009));
    let map = tag_map(&tag);
    assert_eq!(
        map.get(&tag_pid::KEPT_AT_UNINSTALL),
        Some(&TagValue::Text(format!(
            "kept at uninstall {}",
            filetime_to_iso(133_900_000_000_000_009)
        )))
    );
}

#[test]
fn no_tag_properties_are_no_tag_and_wrong_types_are_left_out() {
    assert_eq!(TagData::from_properties(|_| None), None);
    let tag = TagData::from_properties(|pid| match pid {
        2 => Some(TagValue::U32(5)),
        8 => Some(TagValue::Text("1".into())),
        9 => Some(TagValue::FileTime(42)),
        _ => None,
    })
    .expect("pid 9 is there");
    assert_eq!(tag.record_id, None);
    assert!(!tag.created_by_crossfx);
    assert_eq!(tag.first_install_date, Some(42));
}

#[test]
fn a_record_rebuilt_from_the_tag_owns_the_devnode_it_came_from() {
    let tag = TagData {
        first_install_date: Some(500),
        ..TagData::created("{abc}", "CrossFX 1.1.0", 400, "ff", "x64")
    };
    let rebuilt = tag
        .rebuild_record(r"ROOT\MEDIA\0009", Some(600), Some("oem3.inf"))
        .expect("a record");
    assert_eq!(rebuilt.state, Some(RecordState::Installed));
    assert_eq!(
        rebuilt.device_instance_id.as_deref(),
        Some(r"ROOT\MEDIA\0009")
    );
    assert_eq!(rebuilt.device_first_install_date, Some(500));
    assert_eq!(rebuilt.installed_by.as_deref(), Some("CrossFX 1.1.0"));
    assert_eq!(rebuilt.source_commit.as_deref(), Some(SOURCE_COMMIT));
    let devnode = Devnode {
        instance_id: r"ROOT\MEDIA\0009".into(),
        hardware_ids: vec![HARDWARE_ID.into()],
        first_install_date: Some(500),
        tag: TagRead::Read(tag.ownership_tag()),
    };
    assert_eq!(
        ownership(Some(&rebuilt.keys()), &devnode),
        Ownership::CrossFx
    );
    let no_id = TagData {
        record_id: None,
        ..tag
    };
    assert_eq!(no_id.rebuild_record("x", None, None), None);
}

#[test]
fn the_found_before_lines_keep_unknown_parts_empty() {
    assert_eq!(
        found_devnode_line(
            r"ROOT\MEDIA\0000",
            Some("FXVAD"),
            Some(&ver("03/17/2021,14.1.0.0"))
        ),
        r"ROOT\MEDIA\0000;FXVAD;14.1.0.0;2021-03-17"
    );
    assert_eq!(found_devnode_line("X", None, None), "X;;;");
    assert_eq!(
        found_package_line("oem12.inf", &ver("03/17/2021,14.1.0.0")),
        "oem12.inf;14.1.0.0;2021-03-17"
    );
    assert_eq!(kind_key(DriverKind::Dfx), "dfx");
}

#[test]
fn the_defaults_moved_and_restored_lists_are_read_leniently() {
    let mut map = store(&RecordData::new("{id}", "x64"), None);
    assert!(
        !map.contains_key(value::DEFAULTS_MOVED),
        "absent unless set"
    );
    map.insert(
        value::DEFAULTS_MOVED.to_owned(),
        RegValue::MultiSz(vec![
            "Communications".into(),
            "junk".into(),
            "console".into(),
            "console".into(),
        ]),
    );
    map.insert(
        value::DEFAULTS_RESTORED.to_owned(),
        RegValue::Sz("console".into()),
    );
    let read = RecordData::from_values(|n| map.get(n).cloned()).expect("a record");
    assert_eq!(
        read.defaults_moved,
        Some(vec![Role::Console, Role::Communications])
    );
    assert_eq!(read.defaults_restored, None, "the wrong type is left out");
    // An empty list is a run that found no role moved.
    map.insert(value::DEFAULTS_MOVED.to_owned(), RegValue::MultiSz(vec![]));
    let read = RecordData::from_values(|n| map.get(n).cloned()).expect("a record");
    assert_eq!(read.defaults_moved, Some(vec![]));
    // The app's reader does not know them and reads the record as before.
    assert!(Record::from_values(|n| map.get(n).cloned()).is_some());
    assert_eq!(Role::parse(" MULTIMEDIA "), Some(Role::Multimedia));
    assert_eq!(Role::parse("speakers"), None);
}

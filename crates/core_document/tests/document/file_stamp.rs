//! What wrote a `.prtcad`: every save stamps the container with the
//! application's version and the format number, the stamp reads back on
//! its own and with the document, and a container without one (or with
//! entries this build does not know) still loads.

use std::io::Read;

use crate::support::pack;
use core_document::{
    CONTAINER_FORMAT, Compression, Document, FileAge, FileStamp, file_age, set_writer_versions,
};

/// The version this program's saves are stamped with.
const VERSION: &str = "0.8.1";
const KERNEL: &str = "0.27.0";

fn saved(compression: Compression) -> Vec<u8> {
    set_writer_versions(VERSION, KERNEL);
    let mut doc = Document::new("Stamped");
    doc.create_body(Some("Body".into()));
    doc.set_thumbnail(Some(b"\x89PNG not really".to_vec()));
    doc.save_to_bytes(compression).expect("save")
}

/// Every entry of an uncompressed container, by path, in order.
fn entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut archive = tar::Archive::new(bytes);
    archive
        .entries()
        .expect("entries")
        .map(|entry| {
            let mut entry = entry.expect("entry");
            let path = entry.path().expect("path").to_string_lossy().into_owned();
            let mut data = Vec::new();
            entry.read_to_end(&mut data).expect("read");
            (path, data)
        })
        .collect()
}

#[test]
fn a_save_is_stamped_and_the_stamp_reads_back() {
    let expected = FileStamp {
        format: CONTAINER_FORMAT,
        app_version: VERSION.to_string(),
        created_with: Some(VERSION.to_owned()),
        kernel_version: Some(KERNEL.to_owned()),
    };
    for (compression, ext) in [
        (Compression::None, "prtcad"),
        (Compression::Gzip, "prtcad.gz"),
        (Compression::Zstd, "prtcad.zst"),
    ] {
        let bytes = saved(compression);
        assert_eq!(
            Document::stamp_of_bytes(&bytes).expect("a container"),
            Some(expected.clone()),
            "{ext}"
        );
        let tmp = std::env::temp_dir().join(format!("printcad_stamp_{}.{ext}", std::process::id()));
        std::fs::write(&tmp, &bytes).expect("write");
        assert_eq!(
            Document::read_stamp(&tmp).expect("a container"),
            Some(expected.clone()),
            "{ext}"
        );
        // The preview still leads, for a reader of the first entry alone.
        assert!(Document::read_thumbnail(&tmp).is_some(), "{ext}");
        let _ = std::fs::remove_file(&tmp);

        let loaded = Document::load_from_bytes(bytes).expect("load");
        assert_eq!(loaded.written_by(), Some(&expected), "{ext}");
        assert_eq!(file_age(loaded.written_by(), VERSION), FileAge::Same);
    }
}

#[test]
fn a_container_from_before_stamps_loads_and_reads_as_older() {
    let stamped = entries(&saved(Compression::None));
    assert!(stamped.iter().any(|(path, _)| path == "meta.json"));
    let old: Vec<_> = stamped
        .into_iter()
        .filter(|(path, _)| path != "meta.json")
        .collect();
    let bytes = pack(&old);

    assert_eq!(Document::stamp_of_bytes(&bytes).expect("a container"), None);
    let mut loaded = Document::load_from_bytes(bytes).expect("an old file loads");
    assert_eq!(loaded.bodies().len(), 1);
    assert_eq!(loaded.written_by(), None);
    assert_eq!(file_age(loaded.written_by(), VERSION), FileAge::Older);
    let saved = loaded.save_to_bytes(Compression::None).unwrap();
    let stamp = Document::stamp_of_bytes(&saved).unwrap().unwrap();
    assert_eq!(stamp.created_with, None);
    assert_eq!(stamp.app_version, VERSION);
}

#[test]
fn saving_an_upgrade_preserves_only_a_known_creator() {
    for creator in [None, Some("0.3.0")] {
        let mut old = entries(&saved(Compression::None));
        let mut stamp = serde_json::json!({"format": 1, "app_version": "0.6.0"});
        if let Some(version) = creator {
            stamp["created_with"] = version.into();
            stamp["kernel_version"] = "0.11.3".into();
        }
        old.iter_mut().find(|(p, _)| p == "meta.json").unwrap().1 = stamp.to_string().into_bytes();
        let mut doc = Document::load_from_bytes(pack(&old)).unwrap();
        assert_eq!(file_age(doc.written_by(), VERSION), FileAge::Older);
        assert_eq!(doc.current_stamp().created_with.as_deref(), creator);
        assert_eq!(doc.current_stamp().kernel_version.as_deref(), Some(KERNEL));
        assert_eq!(doc.current_stamp().app_version, VERSION);
        assert!(doc.take_pending_ops().is_empty());
        for _ in 0..2 {
            let bytes = doc.clone().save_to_bytes(Compression::Zstd).unwrap();
            doc = Document::load_from_bytes(bytes).unwrap();
            let stamp = doc.written_by().unwrap();
            assert_eq!(stamp.created_with.as_deref(), creator);
            assert_eq!(stamp.app_version, VERSION);
            assert_eq!(stamp.kernel_version.as_deref(), Some(KERNEL));
        }
    }
}

#[test]
fn the_shape_writer_survives_replay_and_is_not_inferred_from_the_file_name() {
    set_writer_versions(VERSION, KERNEL);
    let mut doc = Document::new("Origins");
    let baseline = doc.clone();
    let generated = doc.create_body(None);
    let external = doc.create_body(None);
    let name = "Part trimmed.brep";
    assert!(doc.set_generated_brep(generated, name, vec![1, 2]));
    assert!(doc.shape_body_from_file(external, name, vec![3, 4]));
    let ops = doc.take_pending_ops();
    crate::support::assert_replays(&doc, baseline, &ops);
    let back = crate::support::reloaded(&mut doc);
    for (body, writer, bytes) in [(generated, Some(KERNEL), [1, 2]), (external, None, [3, 4])] {
        let id = back.body(body).unwrap().shape_asset.unwrap();
        let (asset, data) = back.asset_with_bytes(id).unwrap();
        assert_eq!(asset.brep_writer(), writer);
        assert_eq!(data.as_slice(), bytes);
    }
}

/// A newer printCAD's file of this format loads what it can, an entry
/// this build does not know passed by; one of a newer format is refused,
/// since its data may mean what this build would read wrong. And every
/// older format has its step up.
#[test]
fn a_newer_container_loads_in_this_format_and_is_refused_in_a_newer_one() {
    assert_eq!(
        core_document::stamp::UPGRADES.len() as u32,
        CONTAINER_FORMAT - 1
    );
    for format in [CONTAINER_FORMAT, 99] {
        let mut newer = entries(&saved(Compression::None));
        for (path, data) in &mut newer {
            if path == "meta.json" {
                *data = format!(r#"{{"format": {format}, "app_version": "9.0.0", "more": true}}"#)
                    .into_bytes();
            }
        }
        newer.push(("future/thing.bin".to_string(), vec![1, 2, 3]));
        match Document::load_from_bytes(pack(&newer)) {
            Ok(loaded) if format == CONTAINER_FORMAT => {
                assert_eq!(loaded.bodies().len(), 1);
                assert_eq!(file_age(loaded.written_by(), VERSION), FileAge::Newer);
            }
            Err(err) if format == 99 => {
                assert!(
                    err.to_string()
                        .contains("printCAD 9.0.0 in a newer file format (99)")
                );
            }
            other => panic!("format {format}: {:?}", other.map(|d| d.bodies().len())),
        }
    }
}

#[test]
fn what_is_not_a_container_has_no_stamp_to_read() {
    assert!(Document::stamp_of_bytes(b"not an archive at all").is_err());
}

/// A document is still written with the fields older builds require, and
/// reads without them.
#[test]
fn a_document_reads_without_its_unused_fields() {
    let mut doc = Document::new("Lean");
    doc.create_body(Some("Body".into()));
    let mut json = serde_json::to_value(&doc).unwrap();
    let fields = json.as_object_mut().unwrap();
    for unused in ["workbench_storage", "history"] {
        assert!(fields.remove(unused).is_some(), "{unused} is written");
    }
    let back: Document = serde_json::from_value(json).unwrap();
    assert_eq!(back.bodies().len(), 1);
}

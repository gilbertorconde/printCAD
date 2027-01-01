//! Named document snapshots kept across sessions until explicitly removed.
//! They live beneath the recovery folder in their own private directory, not
//! among the transient autosave copies. All operations perform blocking I/O;
//! callers run them on a worker and give `keep` a private document snapshot.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use core_document::{Compression, Document};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// A versioned header and bounded JSON metadata precede the compressed archive.
const MAGIC: &[u8] = b"printcad-checkpoint\x01\n";
const MAX_METADATA: usize = 1024 * 1024;

/// A named snapshot, independent of its document's current file or session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Point {
    pub id: Uuid,
    pub name: String,
    pub document: String,
    pub file: Option<PathBuf>,
    /// Milliseconds since the Unix epoch.
    pub saved_ms: u64,
}

fn dir() -> Result<PathBuf, String> {
    settings::recovery_dir()
        .map(|dir| dir.join("checkpoints"))
        .ok_or_else(|| "No durable recovery directory is available for checkpoints".to_string())
}

fn path(dir: &Path, id: Uuid) -> PathBuf {
    dir.join(format!("{id}.checkpoint"))
}

/// All documents' checkpoints, newest first. Invalid metadata is ignored so
/// one damaged checkpoint cannot hide the others; `load` reports archive damage.
pub fn list() -> Result<Vec<Point>, String> {
    list_in(&dir()?).map_err(|e| format!("Could not list checkpoints: {e}"))
}

fn list_in(dir: &Path) -> io::Result<Vec<Point>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut points = Vec::new();
    for entry in entries {
        let entry = entry?;
        let entry_path = entry.path();
        if entry_path.extension().is_none_or(|ext| ext != "checkpoint")
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        let Some(id) = entry_path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|stem| Uuid::parse_str(stem).ok())
        else {
            continue;
        };
        let mut file = match File::open(&entry_path) {
            Ok(file) => file,
            // Another worker may have removed it after the directory read.
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        match read_point(&mut file, id) {
            Ok(point) => points.push(point),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                ) => {}
            Err(e) => return Err(e),
        }
    }
    points.sort_by(|a, b| b.saved_ms.cmp(&a.saved_ms).then_with(|| a.id.cmp(&b.id)));
    Ok(points)
}

/// Serialize a private snapshot as a compressed archive. Names are labels,
/// never paths; repeated names create independent checkpoints with new ids.
pub fn keep(document: &mut Document, file: Option<&Path>, name: &str) -> Result<Point, String> {
    keep_in(&dir()?, document, file, name)
}

fn keep_in(
    dir: &Path,
    document: &mut Document,
    file: Option<&Path>,
    name: &str,
) -> Result<Point, String> {
    let point = Point {
        id: Uuid::new_v4(),
        name: name.to_string(),
        document: document.name().to_string(),
        file: file.map(Path::to_path_buf),
        saved_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| format!("Could not date checkpoint: {e}"))?
            .as_millis()
            .try_into()
            .map_err(|_| "Checkpoint date exceeds the supported range".to_string())?,
    };
    let metadata = serde_json::to_vec(&point)
        .map_err(|e| format!("Could not encode checkpoint metadata: {e}"))?;
    if metadata.len() > MAX_METADATA {
        return Err("Checkpoint metadata exceeds the supported size".to_string());
    }
    let archive = document
        .save_to_bytes(Compression::Zstd)
        .map_err(|e| format!("Could not serialize checkpoint: {e}"))?;
    let partial = dir.join(format!("{}.partial", point.id));
    let destination = path(dir, point.id);
    let write = || -> io::Result<()> {
        create_dir(dir)?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options.open(&partial)?;
        let result = (|| -> io::Result<()> {
            output.write_all(MAGIC)?;
            output.write_all(&(metadata.len() as u32).to_le_bytes())?;
            output.write_all(&metadata)?;
            output.write_all(&archive)?;
            output.sync_all()?;
            drop(output);
            // Linking publishes the whole record atomically and refuses to
            // overwrite an existing id, even with concurrent writers.
            fs::hard_link(&partial, &destination)?;
            if let Err(e) = sync_dir(dir) {
                let _ = fs::remove_file(&destination);
                let _ = sync_dir(dir);
                return Err(e);
            }
            Ok(())
        })();
        // Only a partial file successfully reserved by this call is removed.
        let _ = fs::remove_file(&partial);
        result
    };
    write().map_err(|e| format!("Could not keep checkpoint: {e}"))?;
    Ok(point)
}

/// Read a checkpoint without changing or removing it or its original file.
pub fn load(id: Uuid) -> Result<Document, String> {
    load_in(&dir()?, id)
}

fn load_in(dir: &Path, id: Uuid) -> Result<Document, String> {
    let read = || -> io::Result<Vec<u8>> {
        let mut file = File::open(path(dir, id))?;
        read_point(&mut file, id)?;
        let mut archive = Vec::new();
        file.read_to_end(&mut archive)?;
        Ok(archive)
    };
    let archive = read().map_err(|e| format!("Could not read checkpoint {id}: {e}"))?;
    Document::load_from_bytes(archive).map_err(|e| format!("Could not load checkpoint {id}: {e}"))
}

/// Remove only this checkpoint. An already absent checkpoint is not an error.
pub fn remove(id: Uuid) -> Result<(), String> {
    remove_in(&dir()?, id).map_err(|e| format!("Could not remove checkpoint {id}: {e}"))
}

fn remove_in(dir: &Path, id: Uuid) -> io::Result<()> {
    match fs::remove_file(path(dir, id)) {
        Ok(()) => sync_dir(dir),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn read_point(file: &mut File, id: Uuid) -> io::Result<Point> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Invalid checkpoint metadata");
    let mut magic = [0; MAGIC.len()];
    file.read_exact(&mut magic)?;
    if magic != MAGIC {
        return Err(invalid());
    }
    let mut length = [0; 4];
    file.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > MAX_METADATA {
        return Err(invalid());
    }
    let mut metadata = vec![0; length];
    file.read_exact(&mut metadata)?;
    let point: Point = serde_json::from_slice(&metadata).map_err(|_| invalid())?;
    if point.id != id {
        return Err(invalid());
    }
    Ok(point)
}

fn create_dir(dir: &Path) -> io::Result<()> {
    match fs::metadata(dir) {
        Ok(metadata) if metadata.is_dir() => return Ok(()),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Checkpoint directory is a file",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let parent = dir.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "Checkpoint directory has no parent",
        )
    })?;
    create_dir(parent)?;
    #[cfg(unix)]
    let builder = {
        let mut builder = fs::DirBuilder::new();
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = fs::DirBuilder::new();
    match builder.create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => {}
        Err(e) => return Err(e),
    }
    sync_dir(parent)
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!("printcad-checkpoints-{}", Uuid::new_v4())))
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn round_trip_survives_new_readers_and_removal_leaves_original_file() {
        let temp = Temp::new();
        let dir = temp.0.join("checkpoints");
        assert!(list_in(&dir).unwrap().is_empty());
        let mut document = Document::new("Bracket");
        let original = temp.0.join("bracket.prtcad");
        fs::create_dir_all(&temp.0).unwrap();
        fs::write(&original, b"original file").unwrap();
        let point = keep_in(&dir, &mut document, Some(&original), "Before holes").unwrap();
        document.set_name("Edited bracket");
        let reopened = list_in(&dir).unwrap();
        assert_eq!(reopened.len(), 1);
        assert_eq!(reopened[0].id, point.id);
        assert_eq!(reopened[0].name, "Before holes");
        assert_eq!(reopened[0].document, "Bracket");
        assert_eq!(reopened[0].file.as_deref(), Some(original.as_path()));
        let restored = load_in(&dir, point.id).unwrap();
        assert_eq!(restored.id(), document.id());
        assert_eq!(restored.name(), "Bracket");
        remove_in(&dir, point.id).unwrap();
        remove_in(&dir, point.id).unwrap();
        assert!(load_in(&dir, point.id).is_err());
        assert!(list_in(&dir).unwrap().is_empty());
        assert_eq!(fs::read(original).unwrap(), b"original file");
    }

    #[test]
    fn duplicate_path_like_names_are_independent_across_documents() {
        let temp = Temp::new();
        let mut first = Document::new("First");
        let mut second = Document::new("Second");
        let name = "../not-a-path/检查点";
        let a = keep_in(&temp.0, &mut first, None, name).unwrap();
        let b = keep_in(&temp.0, &mut second, None, name).unwrap();
        assert_ne!(a.id, b.id);
        let points = list_in(&temp.0).unwrap();
        assert_eq!(points.len(), 2);
        assert!(points.iter().all(|p| p.name == name && p.file.is_none()));
        assert!(points.windows(2).all(|p| p[0].saved_ms >= p[1].saved_ms));
        assert_eq!(load_in(&temp.0, a.id).unwrap().name(), "First");
        assert_eq!(load_in(&temp.0, b.id).unwrap().name(), "Second");
        remove_in(&temp.0, a.id).unwrap();
        assert_eq!(list_in(&temp.0).unwrap()[0].id, b.id);
    }

    #[test]
    fn storage_failure_does_not_overwrite_existing_files() {
        let temp = Temp::new();
        fs::create_dir_all(&temp.0).unwrap();
        let dir = temp.0.join("checkpoints");
        fs::write(&dir, b"unrelated file").unwrap();
        assert!(keep_in(&dir, &mut Document::new("Bracket"), None, "Named").is_err());
        assert!(list_in(&dir).is_err());
        assert_eq!(fs::read(&dir).unwrap(), b"unrelated file");
    }

    #[test]
    fn corrupt_records_fail_to_load_without_hiding_valid_points() {
        let temp = Temp::new();
        let point = keep_in(&temp.0, &mut Document::new("Intact"), None, "Good").unwrap();
        let broken = Uuid::new_v4();
        fs::write(path(&temp.0, broken), b"broken metadata").unwrap();
        fs::write(temp.0.join("unpublished.partial"), b"partial write").unwrap();
        assert!(load_in(&temp.0, broken).is_err());
        let points = list_in(&temp.0).unwrap();
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].id, point.id);
        let archive = path(&temp.0, point.id);
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(archive)
            .unwrap();
        read_point(&mut file, point.id).unwrap();
        file.write_all(b"invalid compressed archive").unwrap();
        drop(file);
        assert!(load_in(&temp.0, point.id).is_err());
        assert_eq!(list_in(&temp.0).unwrap()[0].id, point.id);
        remove_in(&temp.0, broken).unwrap();
        remove_in(&temp.0, point.id).unwrap();
        assert!(list_in(&temp.0).unwrap().is_empty());
    }
}

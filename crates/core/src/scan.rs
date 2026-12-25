use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::fs::{self, File, Metadata};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use walkdir::WalkDir;

// Keep the previous walkdir 2 descriptor budget. Neither depth nor the number
// of folders may increase the number of open directory handles without bound.
const MAX_OPEN_DIRECTORIES: usize = 10;

#[derive(Debug, Clone)]
pub(crate) struct ScanRoot {
    pub path: PathBuf,
    pub canonical: PathBuf,
    root_stamp: Stamp,
    observed: Arc<Mutex<HashMap<PathBuf, Stamp>>>,
}

// Snapshot identity is a best-effort replacement signal, not an atomic
// security boundary. Windows CreationTime alone is insufficient: NTFS can
// preserve it when a name is reused. Use handle-based volume/file indices
// as well (the 64-bit index is not guaranteed unique on every filesystem).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(windows)]
    volume: u64,
    #[cfg(windows)]
    file_index: u64,
    #[cfg(windows)]
    creation_time: u64,
    file_size: Option<u64>,
    file_modified: Option<std::time::SystemTime>,
}

impl Stamp {
    #[cfg(unix)]
    fn from_path(_path: &Path, metadata: &Metadata, _follow_final_link: bool) -> Result<Self> {
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            file_size: metadata.is_file().then_some(metadata.len()),
            file_modified: if metadata.is_file() {
                metadata.modified().ok()
            } else {
                None
            },
        })
    }

    #[cfg(unix)]
    fn from_file(path: &Path, _file: &File, metadata: &Metadata) -> Result<Self> {
        Self::from_path(path, metadata, false)
    }

    #[cfg(windows)]
    fn from_path(path: &Path, metadata: &Metadata, follow_final_link: bool) -> Result<Self> {
        use std::fs::OpenOptions;
        use std::os::windows::fs::OpenOptionsExt;
        // CreateFile may open a directory with BACKUP_SEMANTICS; no privileges
        // are enabled. Zero desired access requests metadata only. Sharing
        // does not block readers/writers/renames. Do not follow a discovered
        // final reparse point; the explicitly chosen root is the exception.
        const FILE_SHARE_READ_WRITE_DELETE: u32 = 0x0000_0007;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        let custom_flags = FILE_FLAG_BACKUP_SEMANTICS
            | if follow_final_link {
                0
            } else {
                FILE_FLAG_OPEN_REPARSE_POINT
            };
        let file = OpenOptions::new()
            .access_mode(0)
            .share_mode(FILE_SHARE_READ_WRITE_DELETE)
            .custom_flags(custom_flags)
            .open(path)
            .with_context(|| {
                format!("ファイル識別情報を取得できませんでした: {}", path.display())
            })?;
        Self::from_file(path, &file, metadata)
    }

    #[cfg(windows)]
    fn from_file(path: &Path, file: &File, metadata: &Metadata) -> Result<Self> {
        use std::os::windows::fs::MetadataExt;
        let info = winapi_util::file::information(file).with_context(|| {
            format!("ファイル識別情報を取得できませんでした: {}", path.display())
        })?;
        // Do not silently fall back to creation time if the filesystem only
        // returned partial information or the path changed during opening.
        if info.file_index() == 0
            || (info.file_attributes() & 0x400) != u64::from(metadata.file_attributes() & 0x400)
            || (info.file_attributes() & 0x10 != 0) != metadata.is_dir()
            || (metadata.is_file() && info.file_size() != metadata.len())
            || info
                .creation_time()
                .is_some_and(|time| time != metadata.creation_time())
        {
            bail!(
                "ファイル識別情報が不完全か、探索中に変更されました: {}",
                path.display()
            );
        }
        Ok(Self {
            volume: info.volume_serial_number(),
            file_index: info.file_index(),
            creation_time: metadata.creation_time(),
            file_size: metadata.is_file().then_some(metadata.len()),
            file_modified: if metadata.is_file() {
                metadata.modified().ok()
            } else {
                None
            },
        })
    }
}

fn is_link(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Directory reparse points may redirect traversal (e.g. junctions).
        if metadata.is_dir() && metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}

impl ScanRoot {
    pub fn new(path: &Path, label: &str) -> Result<Self> {
        let actual = if path.as_os_str().is_empty() {
            Path::new(".")
        } else {
            path
        };
        let metadata = match fs::metadata(actual) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                bail!("{label}フォルダが存在しません: {}", path.display());
            }
            Err(err) => {
                return Err(err).with_context(|| {
                    format!("{label}フォルダを確認できませんでした: {}", path.display())
                })
            }
        };
        if !metadata.is_dir() {
            bail!("{label}フォルダではありません: {}", path.display());
        }
        let canonical = fs::canonicalize(actual).with_context(|| {
            format!("{label}フォルダを解決できませんでした: {}", path.display())
        })?;
        Ok(Self {
            path: path.to_path_buf(),
            canonical,
            root_stamp: Stamp::from_path(actual, &metadata, true)?,
            observed: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    fn actual_path(&self) -> &Path {
        if self.path.as_os_str().is_empty() {
            Path::new(".")
        } else {
            &self.path
        }
    }

    fn ensure_identity(&self, label: &str) -> Result<()> {
        let metadata = fs::metadata(self.actual_path()).with_context(|| {
            format!(
                "{label}フォルダを確認できませんでした: {}",
                self.path.display()
            )
        })?;
        if !metadata.is_dir()
            || Stamp::from_path(self.actual_path(), &metadata, true)? != self.root_stamp
        {
            bail!(
                "{label}フォルダの参照先が変わりました: {}",
                self.path.display()
            );
        }
        Ok(())
    }

    fn ensure_current(&self, label: &str) -> Result<()> {
        self.ensure_identity(label)?;
        let canonical = fs::canonicalize(self.actual_path()).with_context(|| {
            format!(
                "{label}フォルダを解決できませんでした: {}",
                self.path.display()
            )
        })?;
        if canonical != self.canonical {
            bail!(
                "{label}フォルダの参照先が変わりました: {}",
                self.path.display()
            );
        }
        Ok(())
    }

    fn verify_stamp(&self, observations: Vec<(PathBuf, Stamp)>, label: &str) -> Result<()> {
        let mut stamps = self
            .observed
            .lock()
            .map_err(|_| anyhow::anyhow!("探索中のファイル情報を取得できませんでした"))?;
        for (path, stamp) in observations {
            match stamps.entry(path) {
                std::collections::hash_map::Entry::Occupied(entry) if entry.get() != &stamp => {
                    bail!("{label}が探索中に変更されました: {}", entry.key().display());
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(stamp);
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn entry_metadata(&self, path: &Path, directory: bool, label: &str) -> Result<Metadata> {
        let metadata = fs::symlink_metadata(path)
            .with_context(|| format!("{label}の種類を確認できませんでした: {}", path.display()))?;
        if is_link(&metadata)
            || if directory {
                !metadata.is_dir()
            } else {
                !metadata.is_file()
            }
        {
            bail!(
                "{label}の種類が変わったか、リンクになっています: {}",
                path.display()
            );
        }
        Ok(metadata)
    }

    pub fn record_file(&self, path: &Path, label: &str) -> Result<()> {
        self.relative(path)?;
        let metadata = self.entry_metadata(path, false, label)?;
        self.verify_stamp(
            vec![(
                path.to_path_buf(),
                Stamp::from_path(path, &metadata, false)?,
            )],
            label,
        )
    }

    fn record_directory(&self, path: &Path, label: &str) -> Result<()> {
        let relative = self.relative(path)?;
        let metadata = self.entry_metadata(path, true, label)?;
        let canonical = fs::canonicalize(path)
            .with_context(|| format!("{label}を解決できませんでした: {}", path.display()))?;
        if canonical != self.canonical.join(relative) {
            // A difference can be a filesystem's case/normalisation rules;
            // explicitly examine all parents before accepting it.
            self.check_entry(path, true, label)?;
        }
        self.verify_stamp(
            vec![(
                path.to_path_buf(),
                Stamp::from_path(path, &metadata, false)?,
            )],
            label,
        )
    }

    fn verify_directories(&self, label: &str) -> Result<()> {
        let directories = {
            let observed = self
                .observed
                .lock()
                .map_err(|_| anyhow::anyhow!("探索中のフォルダ情報を取得できませんでした"))?;
            observed
                .iter()
                .filter(|(_, stamp)| stamp.file_size.is_none())
                .map(|(path, stamp)| (path.clone(), stamp.clone()))
                .collect::<Vec<_>>()
        };
        for (path, stamp) in directories {
            let metadata = self.entry_metadata(&path, true, label)?;
            if Stamp::from_path(&path, &metadata, false)? != stamp {
                bail!(
                    "{label}フォルダが探索中に変更されました: {}",
                    path.display()
                );
            }
        }
        self.ensure_current(label)
    }

    // Revalidate a matching directory even when the index contains no
    // matching files. A missing branch is a valid absence; a previously
    // observed branch disappearing or being replaced is not.
    pub fn verify_search_dir(&self, relative: &Path, label: &str) -> Result<()> {
        self.ensure_current(label)?;
        let mut current = self.actual_path().to_path_buf();
        for part in relative.components() {
            if !matches!(part, Component::Normal(_)) {
                bail!("{label}の相対親フォルダが不正です: {}", relative.display());
            }
            current.push(part);
            let previous = self
                .observed
                .lock()
                .map_err(|_| anyhow::anyhow!("探索中のフォルダ情報を取得できませんでした"))?
                .get(&current)
                .cloned();
            match (previous, fs::symlink_metadata(&current)) {
                (Some(previous), Ok(metadata)) => {
                    if !metadata.is_dir()
                        || is_link(&metadata)
                        || Stamp::from_path(&current, &metadata, false)? != previous
                    {
                        bail!(
                            "{label}フォルダが探索中に変更されました: {}",
                            current.display()
                        );
                    }
                }
                (Some(_), Err(err)) => {
                    return Err(err).with_context(|| {
                        format!(
                            "{label}フォルダを再確認できませんでした: {}",
                            current.display()
                        )
                    })
                }
                (None, Err(err)) if err.kind() == ErrorKind::NotFound => return Ok(()),
                (None, Err(err)) => {
                    return Err(err).with_context(|| {
                        format!(
                            "{label}フォルダを確認できませんでした: {}",
                            current.display()
                        )
                    })
                }
                (None, Ok(metadata)) if is_link(&metadata) || !metadata.is_dir() => return Ok(()),
                (None, Ok(_)) => {
                    // The OS may resolve a differently cased or normalised
                    // directory name, but matching uses exact relative path
                    // components. Distinguish an existing alias from a truly
                    // new matching directory by listing the parent.
                    let parent = current
                        .parent()
                        .context("RAWの親フォルダを特定できませんでした")?;
                    let parent = if parent.as_os_str().is_empty() {
                        Path::new(".")
                    } else {
                        parent
                    };
                    let entries = fs::read_dir(parent).with_context(|| {
                        format!(
                            "{label}の親フォルダを確認できませんでした: {}",
                            parent.display()
                        )
                    })?;
                    for entry in entries {
                        let entry = entry.with_context(|| {
                            format!(
                                "{label}の親フォルダの探索に失敗しました: {}",
                                parent.display()
                            )
                        })?;
                        if entry.file_name() == part.as_os_str() {
                            bail!(
                                "{label}フォルダが探索後に出現しました: {}",
                                current.display()
                            );
                        }
                    }
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    pub fn relative<'a>(&self, path: &'a Path) -> Result<&'a Path> {
        let prefix = if self.path.as_os_str().is_empty() && path.starts_with(".") {
            Path::new(".")
        } else {
            &self.path
        };
        let relative = path.strip_prefix(prefix).with_context(|| {
            format!(
                "探索フォルダの相対位置を特定できませんでした: {}",
                path.display()
            )
        })?;
        if relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_) | Component::CurDir))
        {
            bail!("探索フォルダの相対位置が不正です: {}", path.display());
        }
        Ok(relative)
    }

    // Recheck all non-root ancestors, not just the final path: a bounded
    // directory walk can reopen buffered paths, and an intermediate directory
    // could have been replaced by a link even to another directory in this root.
    // Snapshots detect ordinary replacements; the path-based EXIF/rename APIs
    // are still not an atomic defence against concurrently changing trees.
    pub fn check_entry(&self, path: &Path, directory: bool, label: &str) -> Result<()> {
        self.check_entry_stamp(path, directory, label).map(|_| ())
    }

    fn check_entry_stamp(&self, path: &Path, directory: bool, label: &str) -> Result<Stamp> {
        self.ensure_identity(label)?;
        let relative = self.relative(path)?;
        let mut observed = Vec::new();
        let mut ancestor = self.actual_path().to_path_buf();
        if let Some(parent) = relative.parent() {
            for part in parent.components() {
                ancestor.push(part);
                let metadata = fs::symlink_metadata(&ancestor).with_context(|| {
                    format!(
                        "{label}の親フォルダを確認できませんでした: {}",
                        ancestor.display()
                    )
                })?;
                if is_link(&metadata) || !metadata.is_dir() {
                    bail!(
                        "{label}の親フォルダの種類が変わったか、リンクになっています: {}",
                        ancestor.display()
                    );
                }
                observed.push((
                    ancestor.clone(),
                    Stamp::from_path(&ancestor, &metadata, false)?,
                ));
            }
        }
        let metadata = self.entry_metadata(path, directory, label)?;
        let canonical = fs::canonicalize(path)
            .with_context(|| format!("{label}を解決できませんでした: {}", path.display()))?;
        if !canonical.starts_with(&self.canonical) {
            bail!(
                "{label}が探索フォルダの外を参照しています: {}",
                path.display()
            );
        }
        let stamp = Stamp::from_path(path, &metadata, false)?;
        observed.push((path.to_path_buf(), stamp.clone()));
        self.verify_stamp(observed, label)?;
        Ok(stamp)
    }

    pub fn open_file(&self, path: &Path, label: &str) -> Result<File> {
        let before = self.check_entry_stamp(path, false, label)?;
        let file = File::open(path)
            .with_context(|| format!("{label}を開けませんでした: {}", path.display()))?;
        let metadata = file
            .metadata()
            .with_context(|| format!("{label}を確認できませんでした: {}", path.display()))?;
        if !metadata.is_file() || before != Stamp::from_file(path, &file, &metadata)? {
            bail!("{label}が探索中に変更されました: {}", path.display());
        }
        Ok(file)
    }
}

pub(crate) enum ScanEntry<'a> {
    File(&'a Path),
    Hidden,
}

pub(crate) fn walk_files(
    root: &ScanRoot,
    recursive: bool,
    include_hidden: bool,
    label: &str,
    mut descend: impl FnMut(&Path) -> Result<bool>,
    mut visit: impl FnMut(ScanEntry<'_>) -> Result<()>,
) -> Result<()> {
    root.ensure_current(label)?;
    let path = if root.path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        &root.path
    };
    let mut walker = WalkDir::new(path)
        .follow_links(false)
        .follow_root_links(true)
        .max_open(MAX_OPEN_DIRECTORIES)
        .max_depth(if recursive { usize::MAX } else { 1 })
        .sort_by_file_name()
        .into_iter();
    while let Some(entry) = walker.next() {
        let entry = entry.with_context(|| {
            format!(
                "{label}フォルダの探索に失敗しました: {}",
                root.path.display()
            )
        })?;
        if entry.depth() == 0 {
            // walkdir 2 may report the explicitly selected root link itself,
            // even when follow_root_links is enabled. Its target was checked
            // by ensure_current, so do not classify it as an internal link.
            continue;
        }
        let path = entry.path();
        let kind = entry.file_type();
        if !include_hidden
            && path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with('.'))
        {
            visit(ScanEntry::Hidden)?;
            if kind.is_dir() {
                walker.skip_current_dir();
            }
            continue;
        }
        // The explicitly selected root may itself be a link, but never follow
        // discovered links (including dangling links and directory loops).
        if entry.path_is_symlink() || kind.is_symlink() {
            if kind.is_dir() {
                walker.skip_current_dir();
            }
            continue;
        }
        if kind.is_dir() {
            if !recursive || !descend(path)? {
                walker.skip_current_dir();
                continue;
            }
            root.record_directory(path, label)?;
        } else if kind.is_file() {
            visit(ScanEntry::File(path))?;
        }
    }
    root.verify_directories(label)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn same_root_ancestor_symlink_replacement_is_an_error() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        fs::write(a.join("file.JPG"), "a").unwrap();
        fs::write(b.join("file.JPG"), "b").unwrap();
        let root = ScanRoot::new(tmp.path(), "JPG").unwrap();
        root.check_entry(&a.join("file.JPG"), false, "JPG").unwrap();
        fs::rename(&a, tmp.path().join("old")).unwrap();
        symlink(&b, &a).unwrap();
        let error = root.open_file(&a.join("file.JPG"), "JPG").unwrap_err();
        assert!(format!("{error:#}").contains("リンク"));
    }

    #[test]
    fn ancestor_replaced_by_another_directory_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        fs::create_dir(&a).unwrap();
        fs::write(a.join("file.JPG"), "a").unwrap();
        let root = ScanRoot::new(tmp.path(), "JPG").unwrap();
        root.check_entry(&a.join("file.JPG"), false, "JPG").unwrap();
        fs::rename(&a, tmp.path().join("old")).unwrap();
        fs::create_dir(&a).unwrap();
        fs::write(a.join("file.JPG"), "different length").unwrap();
        let error = root.open_file(&a.join("file.JPG"), "JPG").unwrap_err();
        assert!(format!("{error:#}").contains("変更"));
    }
}

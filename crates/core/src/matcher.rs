use crate::scan::{walk_files, ScanEntry, ScanRoot};
use anyhow::{Context, Result};
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

const RAW_EXT_PRIORITY: &[&str] = &["dng", "raf"];
const XMP_EXT_PRIORITY: &[&str] = &["xmp"];

#[derive(Debug, Clone)]
pub struct RawMatchIndex {
    recursive: bool,
    jpg_root: PathBuf,
    raw_root: ScanRoot,
    files_by_rel_dir: HashMap<PathBuf, HashMap<OsString, Vec<PathBuf>>>,
}

fn relative_parent(jpg_root: &Path, jpg_path: &Path, recursive: bool) -> Result<PathBuf> {
    if !recursive {
        return Ok(PathBuf::new());
    }
    let relative = jpg_path.strip_prefix(jpg_root).with_context(|| {
        format!(
            "JPGの相対位置を特定できませんでした: {}",
            jpg_path.display()
        )
    })?;
    let parent = relative.parent().with_context(|| {
        format!(
            "JPGの相対親フォルダを特定できませんでした: {}",
            jpg_path.display()
        )
    })?;
    Ok(parent.to_path_buf())
}

pub fn build_raw_match_index(
    jpg_root: &Path,
    raw_root: &Path,
    recursive: bool,
    jpg_files: &[PathBuf],
) -> Result<RawMatchIndex> {
    let raw_root = ScanRoot::new(raw_root, "RAW")?;
    // Matching uses only the same relative parent folder. Visit only these
    // folders and their ancestors, not unrelated RAW trees.
    let mut needed = HashMap::<PathBuf, HashSet<OsString>>::new();
    for jpg in jpg_files {
        let parent = relative_parent(jpg_root, jpg, recursive)?;
        if let Some(stem) = jpg.file_stem() {
            needed
                .entry(parent)
                .or_default()
                .insert(stem.to_ascii_lowercase());
        }
    }
    let ancestors: HashSet<_> = needed
        .keys()
        .flat_map(|dir| dir.ancestors().map(PathBuf::from))
        .collect();
    let mut files_by_rel_dir = HashMap::<PathBuf, HashMap<OsString, Vec<PathBuf>>>::new();

    walk_files(
        &raw_root,
        recursive,
        true,
        "RAW",
        |path| Ok(ancestors.contains(raw_root.relative(path)?)),
        |entry| {
            let ScanEntry::File(path) = entry else {
                return Ok(());
            };
            let relative = raw_root.relative(path)?;
            let parent = relative
                .parent()
                .context("RAWの相対親フォルダを特定できませんでした")?;
            let Some(stems) = needed.get(parent) else {
                return Ok(());
            };
            let ext = path.extension().unwrap_or_default();
            if is_index_target_extension(ext) {
                if let Some(stem) = path.file_stem() {
                    let key = stem.to_ascii_lowercase();
                    if stems.contains(&key) {
                        raw_root.record_file(path, "RAW/XMPファイル")?;
                        files_by_rel_dir
                            .entry(parent.to_path_buf())
                            .or_default()
                            .entry(key)
                            .or_default()
                            .push(path.to_path_buf());
                    }
                }
            }
            Ok(())
        },
    )?;
    for stem_map in files_by_rel_dir.values_mut() {
        for candidates in stem_map.values_mut() {
            candidates.sort();
        }
    }

    Ok(RawMatchIndex {
        recursive,
        jpg_root: jpg_root.to_path_buf(),
        raw_root,
        files_by_rel_dir,
    })
}

impl RawMatchIndex {
    pub fn find_pair(&self, jpg_path: &Path) -> Result<(Option<PathBuf>, Option<PathBuf>)> {
        let rel_dir = relative_parent(&self.jpg_root, jpg_path, self.recursive)?;
        self.raw_root.verify_search_dir(&rel_dir, "RAW")?;
        Ok((
            self.find_checked(jpg_path, &rel_dir, XMP_EXT_PRIORITY)?,
            self.find_checked(jpg_path, &rel_dir, RAW_EXT_PRIORITY)?,
        ))
    }

    #[cfg(test)]
    fn find_raw(&self, jpg_path: &Path) -> Result<Option<PathBuf>> {
        let rel_dir = relative_parent(&self.jpg_root, jpg_path, self.recursive)?;
        self.raw_root.verify_search_dir(&rel_dir, "RAW")?;
        self.find_checked(jpg_path, &rel_dir, RAW_EXT_PRIORITY)
    }

    #[cfg(test)]
    fn find_xmp(&self, jpg_path: &Path) -> Result<Option<PathBuf>> {
        let rel_dir = relative_parent(&self.jpg_root, jpg_path, self.recursive)?;
        self.raw_root.verify_search_dir(&rel_dir, "RAW")?;
        self.find_checked(jpg_path, &rel_dir, XMP_EXT_PRIORITY)
    }

    pub fn check_file(&self, path: &Path) -> Result<()> {
        self.raw_root.check_entry(path, false, "RAW/XMPファイル")?;
        Ok(())
    }

    pub fn check_file_readable(&self, path: &Path) -> Result<()> {
        self.raw_root.open_file(path, "RAW/XMPファイル")?;
        Ok(())
    }

    fn find_checked(
        &self,
        jpg_path: &Path,
        rel_dir: &Path,
        extensions: &[&str],
    ) -> Result<Option<PathBuf>> {
        let Some(stem) = jpg_path.file_stem() else {
            return Ok(None);
        };
        let stem_key = stem.to_ascii_lowercase();
        let Some(candidates) = self
            .files_by_rel_dir
            .get(rel_dir)
            .and_then(|dir| dir.get(&stem_key))
        else {
            return Ok(None);
        };
        for ext in extensions {
            if let Some(path) = pick_candidate_with_case_variants(candidates, stem, ext) {
                self.check_file(&path)?;
                return Ok(Some(path));
            }
        }
        Ok(None)
    }
}

fn candidate_name(stem: &OsStr, ext: &str) -> OsString {
    let mut name = stem.to_os_string();
    name.push(".");
    name.push(ext);
    name
}

fn pick_candidate_with_case_variants(
    candidates: &[PathBuf],
    stem: &OsStr,
    ext: &str,
) -> Option<PathBuf> {
    let lower = candidate_name(stem, ext);
    let upper = candidate_name(stem, &ext.to_ascii_uppercase());
    for name in [&lower, &upper] {
        if let Some(path) = candidates
            .iter()
            .find(|path| path.file_name() == Some(name.as_os_str()))
        {
            return Some(path.clone());
        }
    }
    candidates
        .iter()
        .find(|path| {
            path.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(&lower))
        })
        .cloned()
}

fn is_index_target_extension(ext: &OsStr) -> bool {
    ext.eq_ignore_ascii_case("dng")
        || ext.eq_ignore_ascii_case("raf")
        || ext.eq_ignore_ascii_case("xmp")
}

#[cfg(test)]
mod tests {
    use super::build_raw_match_index;
    use std::fs::{self, File};
    use std::path::Path;
    use tempfile::tempdir;

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent dirs must be creatable");
        }
        File::create(path).expect("file must be creatable");
    }

    #[test]
    fn finds_xmp_even_when_raw_missing() {
        let temp = tempdir().expect("tempdir");
        let jpg_root = temp.path().join("jpg");
        let raw_root = temp.path().join("raw");
        fs::create_dir_all(&jpg_root).expect("jpg root");
        fs::create_dir_all(&raw_root).expect("raw root");

        let jpg = jpg_root.join("DSC00001.JPG");
        let xmp = raw_root.join("DSC00001.xmp");
        touch(&xmp);

        let index =
            build_raw_match_index(&jpg_root, &raw_root, false, std::slice::from_ref(&jpg)).unwrap();
        assert_eq!(
            index.find_xmp(&jpg).unwrap().as_deref(),
            Some(xmp.as_path())
        );
        assert!(index.find_raw(&jpg).unwrap().is_none());
    }

    #[test]
    fn prefers_dng_over_raf_when_both_exist() {
        let temp = tempdir().expect("tempdir");
        let jpg_root = temp.path().join("jpg");
        let raw_root = temp.path().join("raw");
        fs::create_dir_all(&jpg_root).expect("jpg root");
        fs::create_dir_all(&raw_root).expect("raw root");

        let jpg = jpg_root.join("DSC00002.JPG");
        let dng = raw_root.join("DSC00002.dng");
        let raf = raw_root.join("DSC00002.raf");
        touch(&dng);
        touch(&raf);

        let index =
            build_raw_match_index(&jpg_root, &raw_root, false, std::slice::from_ref(&jpg)).unwrap();
        assert_eq!(
            index.find_raw(&jpg).unwrap().as_deref(),
            Some(dng.as_path())
        );
    }

    #[test]
    fn resolves_recursive_relative_directory() {
        let temp = tempdir().expect("tempdir");
        let jpg_root = temp.path().join("jpg");
        let raw_root = temp.path().join("raw");
        let jpg = jpg_root.join("day1/DSC00003.JPG");
        let xmp = raw_root.join("day1/DSC00003.XMP");
        let raf = raw_root.join("day1/DSC00003.RAF");

        touch(&xmp);
        touch(&raf);

        let index =
            build_raw_match_index(&jpg_root, &raw_root, true, std::slice::from_ref(&jpg)).unwrap();
        assert_eq!(
            index.find_xmp(&jpg).unwrap().as_deref(),
            Some(xmp.as_path())
        );
        assert_eq!(
            index.find_raw(&jpg).unwrap().as_deref(),
            Some(raf.as_path())
        );
    }
    #[test]
    fn indexed_match_disappears_before_lookup_is_error_not_absence() {
        let temp = tempdir().unwrap();
        let jpg_root = temp.path().join("jpg");
        let raw_root = temp.path().join("raw");
        let jpg = jpg_root.join("A.JPG");
        let xmp = raw_root.join("A.xmp");
        touch(&jpg);
        touch(&xmp);
        let index =
            build_raw_match_index(&jpg_root, &raw_root, false, std::slice::from_ref(&jpg)).unwrap();
        fs::remove_file(&xmp).unwrap();
        let message = format!("{:#}", index.find_xmp(&jpg).unwrap_err());
        assert!(message.contains("A.xmp"), "{message}");
        assert!(index.find_raw(&jpg).unwrap().is_none());
    }
    #[cfg(unix)]
    #[test]
    fn non_utf8_stem_lookup_does_not_use_lossy_strings() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let stem = OsStr::from_bytes(b"A\xff");
        let exact = std::path::PathBuf::from(OsStr::from_bytes(b"A\xff.XMP"));
        let lossy = std::path::PathBuf::from("A�.XMP");
        assert_eq!(
            super::pick_candidate_with_case_variants(&[lossy, exact.clone()], stem, "xmp"),
            Some(exact)
        );
    }
    #[test]
    fn no_match_root_replacement_is_an_error() {
        let temp = tempdir().unwrap();
        let jpg_root = temp.path().join("jpg");
        let raw_root = temp.path().join("raw");
        let jpg = jpg_root.join("A.JPG");
        touch(&jpg);
        fs::create_dir(&raw_root).unwrap();
        let index =
            build_raw_match_index(&jpg_root, &raw_root, false, std::slice::from_ref(&jpg)).unwrap();
        assert_eq!(index.find_pair(&jpg).unwrap(), (None, None));
        fs::rename(&raw_root, temp.path().join("old")).unwrap();
        fs::create_dir(&raw_root).unwrap();
        assert!(index.find_pair(&jpg).is_err());
    }

    #[test]
    fn no_match_observed_branch_removal_is_an_error_but_missing_branch_is_normal() {
        let temp = tempdir().unwrap();
        let jpg_root = temp.path().join("jpg");
        let raw_root = temp.path().join("raw");
        let present = jpg_root.join("present/A.JPG");
        let missing = jpg_root.join("missing/A.JPG");
        touch(&present);
        touch(&missing);
        fs::create_dir_all(raw_root.join("present")).unwrap();
        let index = build_raw_match_index(
            &jpg_root,
            &raw_root,
            true,
            &[present.clone(), missing.clone()],
        )
        .unwrap();
        assert_eq!(index.find_pair(&present).unwrap(), (None, None));
        assert_eq!(index.find_pair(&missing).unwrap(), (None, None));
        fs::remove_dir(raw_root.join("present")).unwrap();
        assert!(index.find_pair(&present).is_err());
        assert_eq!(index.find_pair(&missing).unwrap(), (None, None));
        fs::create_dir(raw_root.join("missing")).unwrap();
        assert!(index.find_pair(&missing).is_err());
    }
}

use fphoto_renamer_core::{
    generate_plan, generate_plan_for_jpg_files, MetadataSource, PlanOptions,
};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use tempfile::tempdir;

const XMP: &str = r#"<x:xmpmeta><rdf:RDF><rdf:Description exif:DateTimeOriginal="2026-02-08T10:20:30" tiff:Make="FUJIFILM" tiff:Model="X-T5" aux:LensMake="FUJIFILM" aux:Lens="XF56mm" crs:LookName="PROVIA"/></rdf:RDF></x:xmpmeta>"#;
const TEMPLATE: &str = "{year}{month}{day}_{hour}{minute}{second}_{camera_maker}_{orig_name}";

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn pair(jpg_root: &Path, raw_root: &Path, rel: &Path, name: &str) {
    write(
        &jpg_root.join(rel).join(format!("{name}.JPG")),
        "synthetic-jpg",
    );
    write(
        &raw_root.join(rel).join(format!("{name}.RaF")),
        "synthetic-raw",
    );
    write(&raw_root.join(rel).join(format!("{name}.XmP")), XMP);
}

fn options(jpg: &Path, raw: &Path, recursive: bool) -> PlanOptions {
    PlanOptions {
        jpg_input: jpg.into(),
        raw_input: Some(raw.into()),
        recursive,
        template: TEMPLATE.into(),
        ..Default::default()
    }
}

#[test]
fn deep_fixture_matches_all_metadata() {
    let tmp = tempdir().unwrap();
    let jpg = tmp.path().join("JPG");
    let raw = tmp.path().join("RAW");
    for depth in [0, 10, 40, 80, 120, 160] {
        let relative: PathBuf = std::iter::repeat_n("d", depth).collect();
        pair(&jpg, &raw, &relative, "被写体 A");
    }
    let plan = generate_plan(&options(&jpg, &raw, true)).unwrap();
    assert_eq!(plan.stats.jpg_files, 6);
    assert_eq!(plan.candidates.len(), 6);
    for candidate in plan.candidates {
        assert_eq!(candidate.metadata_source, MetadataSource::Xmp);
        assert_eq!(candidate.metadata.camera_make.as_deref(), Some("FUJIFILM"));
        assert_eq!(candidate.rendered_base, "20260208_102030_FUJIFILM_被写体-A");
        assert!(candidate.original_path.is_file());
        assert!(!candidate.target_path.exists());
    }
}

#[cfg(unix)]
#[test]
fn deep_fixture_with_low_descriptor_limit() {
    // Change only the child process soft limit. Do not change the test runner
    // or system settings, and do not assume the parent has a large limit.
    for limit in ["64", "128"] {
        let status = std::process::Command::new("sh")
            .args(["-c", r#"ulimit -n "$1" && shift && exec "$@""#, "sh", limit])
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "deep_fixture_matches_all_metadata",
                "--nocapture",
            ])
            .status()
            .unwrap();
        assert!(status.success(), "deep traversal with fd limit {limit}");
    }
}

#[test]
fn missing_raw_root_and_missing_match_are_distinct() {
    let tmp = tempdir().unwrap();
    let jpg = tmp.path().join("JPG");
    let raw = tmp.path().join("RAW");
    write(&jpg.join("A.JPG"), "synthetic-jpg");
    let error = generate_plan(&options(&jpg, &raw, false)).unwrap_err();
    assert!(format!("{error:#}").contains("RAWフォルダが存在しません"));
    write(&raw, "not a directory");
    let error = generate_plan(&options(&jpg, &raw, false)).unwrap_err();
    assert!(format!("{error:#}").contains("RAWフォルダではありません"));
    fs::remove_file(&raw).unwrap();
    fs::create_dir(&raw).unwrap();
    let plan = generate_plan(&options(&jpg, &raw, false)).unwrap();
    assert_eq!(plan.candidates.len(), 1);
    assert_eq!(plan.candidates[0].source_label, "jpg");
}

#[test]
fn hidden_and_non_target_files_are_not_errors() {
    let tmp = tempdir().unwrap();
    let jpg = tmp.path().join("JPG");
    let raw = tmp.path().join("RAW");
    pair(&jpg, &raw, Path::new(""), "A");
    pair(&jpg, &raw, Path::new(".hidden"), "B");
    write(&jpg.join("note.txt"), "ignored");
    let mut opts = options(&jpg, &raw, true);
    let plan = generate_plan(&opts).unwrap();
    assert_eq!(plan.stats.skipped_hidden, 1);
    assert_eq!(plan.stats.skipped_non_jpg, 1);
    assert_eq!(plan.candidates.len(), 1);
    opts.include_hidden = true;
    assert_eq!(generate_plan(&opts).unwrap().candidates.len(), 2);
    opts.recursive = false;
    assert_eq!(generate_plan(&opts).unwrap().candidates.len(), 1);
}

#[cfg(unix)]
struct DenyAccess(PathBuf, fs::Permissions);

#[cfg(unix)]
impl DenyAccess {
    fn new(path: &Path) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let original = fs::metadata(path).unwrap().permissions();
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
        Self(path.to_path_buf(), original)
    }
}

#[cfg(unix)]
impl Drop for DenyAccess {
    fn drop(&mut self) {
        fs::set_permissions(&self.0, self.1.clone())
            .expect("restore temporary fixture permissions");
    }
}

#[cfg(windows)]
struct DenyAccess(PathBuf, String);

#[cfg(windows)]
impl DenyAccess {
    fn new(path: &Path) -> Self {
        let who = std::process::Command::new("whoami")
            .args(["/user", "/fo", "csv", "/nh"])
            .output()
            .unwrap();
        assert!(who.status.success());
        let output = String::from_utf8_lossy(&who.stdout);
        let sid = output.trim().rsplit(',').next().unwrap().trim_matches('"');
        assert!(sid.starts_with("S-1-"));
        let sid = format!("*{sid}");
        let result = std::process::Command::new("icacls")
            .arg(path)
            .arg("/deny")
            .arg(format!("{sid}:(RX)"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "deny temporary fixture ACL: {:?}",
            result
        );
        Self(path.to_path_buf(), sid)
    }
}

#[cfg(windows)]
impl Drop for DenyAccess {
    fn drop(&mut self) {
        let result = std::process::Command::new("icacls")
            .arg(&self.0)
            .arg("/remove:d")
            .arg(&self.1)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "restore temporary fixture ACL: {:?}",
            result
        );
    }
}

#[cfg(any(unix, windows))]
fn assert_directory_listing_denied(path: &Path) {
    // read_dir may open successfully even if fetching entries later fails.
    // Exercise the full listing, and require a real OS permission error.
    let result =
        fs::read_dir(path).and_then(|mut entries| entries.try_for_each(|entry| entry.map(|_| ())));
    let error = result.expect_err("fixture must really deny directory enumeration");
    assert_eq!(
        error.kind(),
        ErrorKind::PermissionDenied,
        "{}: {error}",
        path.display()
    );
}

#[cfg(any(unix, windows))]
#[test]
fn denied_raw_or_jpg_directory_aborts_and_retry_recovers() {
    let tmp = tempdir().unwrap();
    let jpg = tmp.path().join("JPG");
    let raw = tmp.path().join("RAW");
    pair(&jpg, &raw, Path::new(""), "A");
    pair(&jpg, &raw, Path::new("denied"), "B");
    let opts = options(&jpg, &raw, true);
    for (path, role) in [(jpg.join("denied"), "JPG"), (raw.join("denied"), "RAW")] {
        {
            let _deny = DenyAccess::new(&path);
            assert_directory_listing_denied(&path);
            let error = generate_plan(&opts).unwrap_err();
            let message = format!("{error:#}");
            assert!(message.contains(role), "{message}");
            assert!(message.contains("denied"), "{message}");
            assert!(
                message.contains("Permission denied")
                    || message.contains("Access is denied")
                    || message.contains("os error 5")
                    || message.contains("os error 13"),
                "{message}"
            );
            assert_eq!(
                fs::read_to_string(jpg.join("A.JPG")).unwrap(),
                "synthetic-jpg"
            );
        }
        let plan = generate_plan(&opts).unwrap();
        assert_eq!(plan.candidates.len(), 2);
        assert!(plan
            .candidates
            .iter()
            .all(|c| c.metadata_source == MetadataSource::Xmp));
    }
}

#[cfg(any(unix, windows))]
#[test]
fn denied_raw_root_and_matched_xmp_are_errors_in_non_recursive_and_multi_file_modes() {
    let tmp = tempdir().unwrap();
    let jpg = tmp.path().join("JPG");
    let jpg2 = tmp.path().join("JPG2");
    let raw = tmp.path().join("RAW");
    pair(&jpg, &raw, Path::new(""), "A");
    pair(&jpg2, &raw, Path::new(""), "B");
    let opts = options(&jpg, &raw, false);
    let jpg_files = [jpg.join("A.JPG"), jpg2.join("B.JPG")];
    {
        let _deny = DenyAccess::new(&raw);
        assert_directory_listing_denied(&raw);
        assert!(format!("{:#}", generate_plan(&opts).unwrap_err()).contains("RAW"));
        assert!(generate_plan_for_jpg_files(&opts, &jpg_files).is_err());
    }
    {
        let xmp = raw.join("A.XmP");
        let _deny = DenyAccess::new(&xmp);
        assert_eq!(
            fs::File::open(&xmp).unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
        let msg = format!(
            "{:#}",
            generate_plan_for_jpg_files(&opts, &jpg_files).unwrap_err()
        );
        assert!(msg.contains("A.XmP"), "{msg}");
    }
    assert_eq!(
        generate_plan_for_jpg_files(&opts, &jpg_files)
            .unwrap()
            .candidates
            .len(),
        2
    );
}

#[cfg(any(unix, windows))]
#[test]
fn skipped_hidden_jpg_directory_does_not_require_access() {
    let tmp = tempdir().unwrap();
    let jpg = tmp.path().join("JPG");
    let raw = tmp.path().join("RAW");
    pair(&jpg, &raw, Path::new(""), "A");
    write(&jpg.join(".hidden").join("B.JPG"), "synthetic");
    let path = jpg.join(".hidden");
    let _deny = DenyAccess::new(&path);
    assert_directory_listing_denied(&path);
    let mut opts = options(&jpg, &raw, true);
    assert_eq!(generate_plan(&opts).unwrap().candidates.len(), 1);
    opts.include_hidden = true;
    assert!(generate_plan(&opts).is_err());
}

#[cfg(unix)]
#[test]
fn symlinks_loops_and_dangling_link_names_do_not_escape() {
    use std::os::unix::fs::symlink;
    let tmp = tempdir().unwrap();
    let jpg = tmp.path().join("JPG");
    let raw = tmp.path().join("RAW");
    pair(&jpg, &raw, Path::new(""), "A");
    write(
        &tmp.path().join("outside").join("outside.JPG"),
        "not a target",
    );
    symlink(tmp.path().join("outside"), jpg.join("outside")).unwrap();
    symlink(&jpg, jpg.join("loop")).unwrap();
    symlink(jpg.join("A.JPG"), jpg.join("internal.JPG")).unwrap();
    symlink(
        tmp.path().join("outside/outside.JPG"),
        jpg.join("external.JPG"),
    )
    .unwrap();
    symlink(tmp.path().join("no-file"), jpg.join("broken.JPG")).unwrap();
    symlink(
        tmp.path().join("no-file"),
        jpg.join("20260208_102030_FUJIFILM_A.JPG"),
    )
    .unwrap();
    symlink(&raw, raw.join("loop")).unwrap();
    for recursive in [false, true] {
        let plan = generate_plan(&options(&jpg, &raw, recursive)).unwrap();
        assert_eq!(plan.candidates.len(), 1);
        assert!(plan.candidates[0]
            .target_path
            .ends_with("20260208_102030_FUJIFILM_A_001.JPG"));
    }
    let mut opts = options(&jpg, &raw, false);
    opts.jpg_input = jpg.join("internal.JPG");
    assert!(generate_plan(&opts).is_err());
    let alias = tmp.path().join("explicit-root");
    symlink(&jpg, &alias).unwrap();
    opts.jpg_input = alias;
    assert_eq!(generate_plan(&opts).unwrap().candidates.len(), 1);
}

#[cfg(any(unix, windows))]
#[test]
fn unrelated_raw_branch_and_nonrecursive_jpg_child_are_not_explored() {
    let tmp = tempdir().unwrap();
    let jpg = tmp.path().join("JPG");
    let raw = tmp.path().join("RAW");
    pair(&jpg, &raw, Path::new(""), "A");
    pair(&jpg, &raw, Path::new("included"), "B");
    write(&raw.join("unrelated").join("B.xmp"), XMP);
    let unrelated = raw.join("unrelated");
    let _deny_raw = DenyAccess::new(&unrelated);
    assert_directory_listing_denied(&unrelated);
    let mut opts = options(&jpg, &raw, true);
    let plan = generate_plan(&opts).unwrap();
    assert_eq!(plan.candidates.len(), 2);
    let jpg_child = jpg.join("included");
    let _deny_jpg = DenyAccess::new(&jpg_child);
    assert_directory_listing_denied(&jpg_child);
    opts.recursive = false;
    assert_eq!(generate_plan(&opts).unwrap().candidates.len(), 1);
    opts.recursive = true;
    assert!(generate_plan(&opts).is_err());
}

#[test]
fn missing_relative_raw_directory_is_not_an_error() {
    let tmp = tempdir().unwrap();
    let jpg = tmp.path().join("JPG");
    let raw = tmp.path().join("RAW");
    pair(&jpg, &raw, Path::new("included"), "A");
    write(&jpg.join("not-present-in-raw").join("A.JPG"), "synthetic");
    let plan = generate_plan(&options(&jpg, &raw, true)).unwrap();
    assert_eq!(plan.candidates.len(), 2);
    assert_eq!(
        plan.candidates
            .iter()
            .filter(|c| c.source_label == "xmp")
            .count(),
        1
    );
    assert_eq!(
        plan.candidates
            .iter()
            .filter(|c| c.source_label == "jpg")
            .count(),
        1
    );
}

#[cfg(unix)]
#[test]
fn discovered_raw_links_are_not_metadata_sources() {
    use std::os::unix::fs::symlink;
    let tmp = tempdir().unwrap();
    let jpg = tmp.path().join("JPG");
    let raw = tmp.path().join("RAW");
    write(&jpg.join("A.JPG"), "synthetic");
    write(&raw.join("other.xmp"), XMP);
    write(&tmp.path().join("outside.xmp"), XMP);
    symlink(raw.join("other.xmp"), raw.join("A.xmp")).unwrap();
    symlink(tmp.path().join("outside.xmp"), raw.join("A.RAF")).unwrap();
    for recursive in [false, true] {
        let plan = generate_plan(&options(&jpg, &raw, recursive)).unwrap();
        assert_eq!(plan.candidates[0].source_label, "jpg");
    }
}

#[cfg(windows)]
#[test]
fn directory_junctions_are_not_followed() {
    use std::process::Command;
    let tmp = tempdir().unwrap();
    let jpg = tmp.path().join("JPG");
    let raw = tmp.path().join("RAW");
    pair(&jpg, &raw, Path::new(""), "A");
    let outside = tmp.path().join("outside");
    write(&outside.join("OUT.JPG"), "must not be discovered");
    let link = jpg.join("outside-link");
    let result = Command::new("cmd.exe")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(&outside)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "create fixture junction: {:?}",
        result
    );
    let loop_path = jpg.join("loop");
    let result = Command::new("cmd.exe")
        .args(["/C", "mklink", "/J"])
        .arg(&loop_path)
        .arg(&jpg)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "create fixture loop junction: {:?}",
        result
    );
    // Verify both construction and behaviour, removing only the junctions.
    let plan = generate_plan(&options(&jpg, &raw, true));
    fs::remove_dir(&loop_path).unwrap();
    fs::remove_dir(&link).unwrap();
    assert_eq!(plan.unwrap().candidates.len(), 1);
    assert!(outside.join("OUT.JPG").is_file());

    // A junction explicitly selected as the input root is intentional.
    let alias = tmp.path().join("selected-junction");
    let result = Command::new("cmd.exe")
        .args(["/C", "mklink", "/J"])
        .arg(&alias)
        .arg(&jpg)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "create selected root junction: {:?}",
        result
    );
    let selected = generate_plan(&options(&alias, &raw, true));
    fs::remove_dir(&alias).unwrap();
    let selected = selected.unwrap();
    assert_eq!(selected.candidates.len(), 1);
    assert_eq!(selected.candidates[0].source_label, "xmp");
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn non_utf8_stem_is_not_confused_with_replacement_character() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    let tmp = tempdir().unwrap();
    let jpg = tmp.path().join("JPG");
    let raw = tmp.path().join("RAW");
    fs::create_dir(&jpg).unwrap();
    fs::create_dir(&raw).unwrap();
    let invalid = OsString::from_vec(b"A\xff.JPG".to_vec());
    write(&jpg.join(&invalid), "synthetic");
    write(&raw.join("A�.xmp"), XMP);
    let expected_raw = OsString::from_vec(b"A\xff.xmp".to_vec());
    write(&raw.join(&expected_raw), &XMP.replace("FUJIFILM", "SONY"));
    let plan = generate_plan(&options(&jpg, &raw, false)).unwrap();
    assert_eq!(
        plan.candidates[0].metadata.camera_make.as_deref(),
        Some("SONY")
    );
}

#[cfg(unix)]
#[test]
fn high_parallelism_with_low_fd_worker() {
    if std::env::var_os("FPHOTO_FD_STRESS").is_none() {
        return;
    }
    let tmp = tempdir().unwrap();
    let jpg = tmp.path().join("JPG");
    let raw = tmp.path().join("RAW");
    for i in 0..128 {
        pair(&jpg, &raw, Path::new(""), &format!("IMG{i:04}"));
    }
    match generate_plan(&options(&jpg, &raw, false)) {
        Ok(plan) => {
            assert_eq!(plan.candidates.len(), 128);
            println!("HIGH_PARALLEL_FD=128/128");
            assert!(plan
                .candidates
                .iter()
                .all(|c| c.metadata_source == MetadataSource::Xmp));
        }
        Err(err) => {
            let msg = format!("{err:#}");
            println!("HIGH_PARALLEL_FD=FAIL_CLOSED: {msg}");
            assert!(
                msg.contains("Too many open files") || msg.contains("os error 24"),
                "{msg}"
            );
        }
    }
    assert_eq!(fs::read_dir(&jpg).unwrap().count(), 128);
}

#[cfg(unix)]
#[test]
fn high_parallelism_with_low_fd_does_not_silently_omit_metadata() {
    let status = std::process::Command::new("sh")
        .args(["-c", r#"ulimit -n 64 && exec "$@""#, "sh"])
        .arg(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "high_parallelism_with_low_fd_worker",
            "--nocapture",
        ])
        .env("RAYON_NUM_THREADS", "96")
        .env("FPHOTO_FD_STRESS", "1")
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn relative_directory_matching_remains_case_sensitive() {
    let tmp = tempdir().unwrap();
    let jpg = tmp.path().join("JPG");
    let raw = tmp.path().join("RAW");
    pair(&jpg, &raw, Path::new("exact"), "A");
    write(&jpg.join("DAY").join("B.JPG"), "synthetic");
    write(&raw.join("day").join("B.xmp"), XMP);
    println!(
        "underlying volume resolves DAY alias: {}",
        raw.join("DAY").is_dir()
    );
    let plan = generate_plan(&options(&jpg, &raw, true)).unwrap();
    assert_eq!(plan.candidates.len(), 2);
    assert_eq!(
        plan.candidates
            .iter()
            .find(|c| c.original_path.ends_with("DAY/B.JPG"))
            .unwrap()
            .source_label,
        "jpg"
    );
    assert_eq!(
        plan.candidates
            .iter()
            .find(|c| c.original_path.ends_with("exact/A.JPG"))
            .unwrap()
            .source_label,
        "xmp"
    );
}

#[test]
fn relative_recursive_worker() {
    if std::env::var_os("FPHOTO_RELATIVE_TEST").is_none() {
        return;
    }
    let opts = PlanOptions {
        jpg_input: PathBuf::from("jpg"),
        raw_from_jpg_parent_when_missing: true,
        recursive: true,
        template: TEMPLATE.into(),
        ..Default::default()
    };
    let plan = generate_plan(&opts).unwrap();
    assert_eq!(plan.candidates.len(), 1);
    assert_eq!(plan.candidates[0].source_label, "xmp");
    assert_eq!(
        plan.candidates[0].rendered_base,
        "20260208_102030_FUJIFILM_A"
    );
}

#[test]
fn relative_recursive_raw_parent_uses_current_directory() {
    let tmp = tempdir().unwrap();
    pair(&tmp.path().join("jpg"), tmp.path(), Path::new("day"), "A");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .current_dir(tmp.path())
        .env("FPHOTO_RELATIVE_TEST", "1")
        .args(["--exact", "relative_recursive_worker", "--nocapture"])
        .status()
        .unwrap();
    assert!(status.success());
}

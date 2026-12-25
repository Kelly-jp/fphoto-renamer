use crate::exiftool;
use crate::metadata::PartialMetadata;
use anyhow::{Context, Result};
use exif::{Field, Reader as KamadakReader, Value as ExifValue};
use serde_json::Value as JsonValue;
use std::fs::File;
use std::io::{BufReader, ErrorKind};
use std::path::Path;

const FUJIFILM_MAKER_NOTE_PREFIX: &[u8] = b"FUJIFILM";
const FUJIFILM_TAG_FILM_MODE: u16 = 0x1401;
const EXIFTOOL_ARGS: &[&str] = &[
    "-DateTimeOriginal",
    "-DateTimeDigitized",
    "-DateTime",
    "-Make",
    "-Model",
    "-Saturation",
    "-ColorMode",
    "-XMP-crs:LookName",
    "-CameraProfilesProfileName",
    "-LensMake",
    "-LensManufacturer",
    "-LensModel",
    "-Lens",
    "-LensType",
    "-LensInfo",
    "-LensSpecification",
    "-FilmMode",
    "-FilmSimulation",
    "-FilmSimulationName",
    "-PictureMode",
];

// None means no usable EXIF, not that access to the file failed.
pub fn read_exif_metadata(path: &Path) -> Result<Option<PartialMetadata>> {
    match read_exif_metadata_with_exiftool(path) {
        Ok(mut exiftool_meta) => {
            if metadata_has_missing_fields(&exiftool_meta) {
                if let Some(kamadak_meta) = read_exif_metadata_with_kamadak(path)? {
                    exiftool_meta.merge_missing_from(&kamadak_meta);
                }
            }
            Ok(Some(exiftool_meta))
        }
        // ExifTool is optional. Preserve fallback for unsupported metadata or
        // an absent tool, but propagate a file access/read error from Kamadak.
        Err(_) => read_exif_metadata_with_kamadak(path),
    }
}

fn metadata_has_missing_fields(meta: &PartialMetadata) -> bool {
    meta.date.is_none()
        || meta.camera_make.is_none()
        || meta.camera_model.is_none()
        || meta.lens_make.is_none()
        || meta.lens_model.is_none()
        || meta.film_sim.is_none()
}

fn read_exif_metadata_with_exiftool(path: &Path) -> Result<PartialMetadata> {
    let is_dng = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dng"));
    let mut args = EXIFTOOL_ARGS.to_vec();
    // DNG files can also contain an XMP-crd profile for the camera defaults.
    args.push(if is_dng {
        "-XMP-crs:CameraProfile"
    } else {
        "-CameraProfile"
    });
    let json = exiftool::read_json(path, &args).context("ExifTool 取得失敗")?;

    let date = pick_json_string(
        &json,
        &["DateTimeOriginal", "DateTimeDigitized", "DateTime"],
    )
    .and_then(|raw| parse_date(&raw));
    let camera_make = pick_json_string(&json, &["Make"]);
    let camera_model = pick_json_string(&json, &["Model"]);
    let lens_make = pick_json_string(&json, &["LensMake", "LensManufacturer"]);
    let lens_model = pick_json_string(
        &json,
        &[
            "LensModel",
            "Lens",
            "LensType",
            "LensInfo",
            "LensSpecification",
        ],
    );
    let film_sim = pick_film_simulation_from_json(&json, is_dng);

    Ok(PartialMetadata {
        date,
        camera_make: normalize(camera_make),
        camera_model: normalize(camera_model),
        lens_make: normalize(lens_make),
        lens_model: normalize(lens_model),
        film_sim: normalize(film_sim),
    })
}

fn pick_json_string(json: &JsonValue, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(value) = json.get(*key) {
            if let Some(text) = json_value_to_string(value) {
                return Some(text);
            }
        }
    }
    None
}

fn json_value_to_string(value: &JsonValue) -> Option<String> {
    match value {
        JsonValue::String(v) => {
            let text = v.trim();
            if text.is_empty() {
                None
            } else {
                Some(text.to_string())
            }
        }
        JsonValue::Number(v) => Some(v.to_string()),
        JsonValue::Bool(v) => Some(v.to_string()),
        JsonValue::Array(values) => values.iter().find_map(json_value_to_string),
        _ => None,
    }
}

fn pick_film_simulation_from_json(
    json: &JsonValue,
    prefer_development_profile: bool,
) -> Option<String> {
    // Lightroom can store the selected look separately from its base camera profile.
    if let Some(look) = pick_json_string(json, &["LookName"])
        .and_then(|raw| normalize_film_simulation_from_camera_profile(&raw))
    {
        return Some(look);
    }

    let camera_profile = pick_json_string(json, &["CameraProfile"])
        .and_then(|raw| normalize_film_simulation_from_camera_profile(&raw));
    if prefer_development_profile && camera_profile.is_some() {
        return camera_profile;
    }

    if let Some(raw) = pick_json_string(json, &["Saturation"]) {
        if let Some(mapped) = normalize_film_simulation_from_saturation(&raw) {
            return Some(mapped);
        }
    }

    if let Some(raw) = pick_json_string(json, &["ColorMode"]) {
        if let Some(mapped) = normalize_film_simulation_name(&raw, false) {
            return Some(mapped);
        }
    }

    for key in ["FilmSimulationName", "FilmSimulation", "FilmMode"] {
        if let Some(raw) = pick_json_string(json, &[key]) {
            // Older ExifTool versions do not name the X-T6's FORTE CHROME mode.
            if key == "FilmMode" && (raw.eq_ignore_ascii_case("Unknown (0xc00)") || raw == "3072") {
                return map_fujifilm_film_mode(0xC00).map(str::to_owned);
            }
            if let Some(mapped) = normalize_film_simulation_name(&raw, true) {
                return Some(mapped);
            }
        }
    }

    if let Some(profile) = camera_profile.or_else(|| {
        pick_json_string(json, &["CameraProfilesProfileName"])
            .and_then(|raw| normalize_film_simulation_from_camera_profile(&raw))
    }) {
        return Some(profile);
    }

    if let Some(raw) = pick_json_string(json, &["PictureMode"]) {
        return normalize_film_simulation_name(&raw, false);
    }

    None
}

pub(crate) fn normalize_film_simulation_from_camera_profile(raw: &str) -> Option<String> {
    let text = raw.trim().trim_matches('"');
    if text.is_empty() {
        return None;
    }

    let profile = text
        .split_once(' ')
        .and_then(|(head, tail)| {
            if head.eq_ignore_ascii_case("camera") {
                Some(tail)
            } else {
                None
            }
        })
        .unwrap_or(text)
        .trim();
    if profile.is_empty() {
        return None;
    }

    normalize_film_simulation_from_saturation(profile)
        .or_else(|| normalize_film_simulation_name(profile, false))
}

fn normalize_film_simulation_from_saturation(raw: &str) -> Option<String> {
    let upper = raw.trim().to_ascii_uppercase();
    if upper.is_empty() {
        return None;
    }

    if upper.contains("ACROS") {
        if upper.contains("RED FILTER") || upper.contains("+R") {
            return Some("ACROS+ R FILTER".to_string());
        }
        if upper.contains("YELLOW FILTER") || upper.contains("+YE") || upper.contains("+Y") {
            return Some("ACROS+ Ye FILTER".to_string());
        }
        if upper.contains("GREEN FILTER") || upper.contains("+G") {
            return Some("ACROS+ G FILTER".to_string());
        }
        return Some("ACROS".to_string());
    }

    if upper.contains("B&W SEPIA") || upper.contains("SEPIA") {
        return Some("SEPIA".to_string());
    }

    if upper.contains("B&W")
        || upper.contains("MONOCHROME")
        || upper.contains("(B&W)")
        || upper.contains("BLACK & WHITE")
        || upper.contains("BLACK-WHITE")
    {
        if upper.contains("RED FILTER") {
            return Some("MONOCHROME+ R FILTER".to_string());
        }
        if upper.contains("YELLOW FILTER") {
            return Some("MONOCHROME+ Ye FILTER".to_string());
        }
        if upper.contains("GREEN FILTER") {
            return Some("MONOCHROME+ G FILTER".to_string());
        }
        if upper.contains("+R") {
            return Some("MONOCHROME+ R FILTER".to_string());
        }
        if upper.contains("+Y") {
            return Some("MONOCHROME+ Ye FILTER".to_string());
        }
        if upper.contains("+G") {
            return Some("MONOCHROME+ G FILTER".to_string());
        }
        return Some("MONOCHROME".to_string());
    }

    None
}

fn normalize_film_simulation_name(raw: &str, allow_unmapped: bool) -> Option<String> {
    let text = raw.trim().trim_matches('"');
    if text.is_empty() {
        return None;
    }

    let upper = text.to_ascii_uppercase();
    let mapped = if matches!(upper.as_str(), "FORTE CHROME" | "FORTE-CHROME") {
        Some("FORTE CHROME")
    } else if upper.contains("REALA ACE") || upper.contains("REALA-ACE") {
        Some("REALA ACE")
    } else if upper.contains("NOSTALGIC NEG") || upper.contains("NOSTALGIC-NEG") {
        Some("NOSTALGIC Neg")
    } else if upper.contains("BLEACH BYPASS") || upper.contains("BLEACH-BYPASS") {
        Some("ETERNA BLEACH BYPASS")
    } else if upper.contains("CLASSIC CHROME") || upper.contains("CLASSIC-CHROME") {
        Some("CLASSIC CHROME")
    } else if upper.contains("CLASSIC NEGATIVE")
        || upper.contains("CLASSIC NEG")
        || upper.contains("CLASSIC-NEG")
    {
        Some("CLASSIC Neg")
    } else if upper.contains("PRO NEG") && upper.contains("STD") {
        Some("PRO Neg Std")
    } else if upper.contains("PRO NEG") && upper.contains("HI") {
        Some("PRO Neg Hi")
    } else if upper.contains("PROVIA") || upper.contains("F0/STANDARD") {
        Some("PROVIA")
    } else if upper.contains("VELVIA") {
        Some("Velvia")
    } else if upper.contains("ASTIA") {
        Some("ASTIA")
    } else if upper.contains("ETERNA") {
        Some("ETERNA")
    } else if upper.contains("ACROS") {
        Some("ACROS")
    } else if upper.contains("MONOCHROME")
        || upper.contains("BLACK & WHITE")
        || upper.contains("BLACK-WHITE")
        || upper.contains("B&W")
    {
        Some("MONOCHROME")
    } else if upper.contains("SEPIA") {
        Some("SEPIA")
    } else {
        None
    };

    if let Some(name) = mapped {
        return Some(name.to_string());
    }

    if allow_unmapped {
        return Some(text.to_string());
    }

    None
}

fn read_exif_metadata_with_kamadak(path: &Path) -> Result<Option<PartialMetadata>> {
    let file = File::open(path)
        .with_context(|| format!("EXIF読み込み対象を開けませんでした: {}", path.display()))?;
    let mut buf = BufReader::new(file);
    let mut reader = KamadakReader::new();
    reader.continue_on_error(true);
    let exif = match reader
        .read_from_container(&mut buf)
        .or_else(|err| err.distill_partial_result(|_| {}))
    {
        Ok(exif) => exif,
        Err(exif::Error::Io(err))
            if !matches!(
                err.kind(),
                ErrorKind::UnexpectedEof | ErrorKind::InvalidData
            ) =>
        {
            return Err(err)
                .with_context(|| format!("EXIF読み込みに失敗しました: {}", path.display()));
        }
        Err(_) => return Ok(None),
    };

    let date = find_field_value(
        &exif,
        &["DateTimeOriginal", "DateTimeDigitized", "DateTime"],
    )
    .and_then(|raw| parse_date(&raw));

    let camera_make = find_field_value(&exif, &["Make", "CameraMake"]);
    let camera_model = find_field_value(&exif, &["Model", "CameraModel", "UniqueCameraModel"]);
    let lens_make = find_field_value(&exif, &["LensMake", "LensManufacturer"]);
    let lens_model = find_field_value(
        &exif,
        &[
            "LensModel",
            "Lens",
            "LensType",
            "LensInfo",
            "LensSpecification",
        ],
    );
    let film_sim = find_field_value(
        &exif,
        &[
            "FilmMode",
            "FilmSimulation",
            "FilmSimulationName",
            "PictureMode",
        ],
    )
    .or_else(|| find_fujifilm_film_simulation(&exif));

    Ok(Some(PartialMetadata {
        date,
        camera_make: normalize(camera_make),
        camera_model: normalize(camera_model),
        lens_make: normalize(lens_make),
        lens_model: normalize(lens_model),
        film_sim: normalize(film_sim),
    }))
}

fn normalize(value: Option<String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn find_field_value(exif: &exif::Exif, names: &[&str]) -> Option<String> {
    for name in names {
        if let Some(value) = exif.fields().find_map(|field| {
            let tag_name = field.tag.to_string();
            if name.eq_ignore_ascii_case(&tag_name) {
                field_value_to_string(field, exif)
            } else {
                None
            }
        }) {
            return Some(value);
        }
    }
    None
}

fn field_value_to_string(field: &Field, exif: &exif::Exif) -> Option<String> {
    match &field.value {
        ExifValue::Ascii(values) => values
            .iter()
            .find_map(|raw| {
                let text = String::from_utf8_lossy(raw)
                    .trim_matches('\0')
                    .trim()
                    .to_string();
                if text.is_empty() {
                    None
                } else {
                    Some(text)
                }
            })
            .or_else(|| display_value_string(field, exif)),
        _ => display_value_string(field, exif),
    }
}

fn display_value_string(field: &Field, exif: &exif::Exif) -> Option<String> {
    let value = field.display_value().with_unit(exif).to_string();
    let value = value.trim().trim_matches('"').to_string();
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

fn find_fujifilm_film_simulation(exif: &exif::Exif) -> Option<String> {
    let maker_note = exif.fields().find_map(|field| {
        if !field.tag.to_string().eq_ignore_ascii_case("MakerNote") {
            return None;
        }
        match &field.value {
            ExifValue::Undefined(bytes, _) | ExifValue::Byte(bytes) => Some(bytes.as_slice()),
            _ => None,
        }
    })?;

    let code = parse_fujifilm_film_mode_code(maker_note)?;
    let name = map_fujifilm_film_mode(code)?;
    Some(name.to_string())
}

fn parse_fujifilm_film_mode_code(maker_note: &[u8]) -> Option<u16> {
    if maker_note.len() < 16 || !maker_note.starts_with(FUJIFILM_MAKER_NOTE_PREFIX) {
        return None;
    }

    let mut offsets = Vec::new();
    if let Some(offset) = read_le_u32(maker_note, 12) {
        offsets.push(offset as usize);
    }
    if let Some(offset) = read_le_u32(maker_note, 8) {
        offsets.push(offset as usize);
    }

    for offset in offsets {
        if let Some(code) = parse_fujifilm_ifd_short_tag(maker_note, offset, FUJIFILM_TAG_FILM_MODE)
        {
            return Some(code);
        }
    }

    None
}

fn parse_fujifilm_ifd_short_tag(data: &[u8], ifd_offset: usize, target_tag: u16) -> Option<u16> {
    let entry_count = read_le_u16(data, ifd_offset)? as usize;
    let entries_start = ifd_offset.checked_add(2)?;

    for index in 0..entry_count {
        let entry_offset = entries_start.checked_add(index.checked_mul(12)?)?;
        if entry_offset.checked_add(12)? > data.len() {
            break;
        }

        let tag = read_le_u16(data, entry_offset)?;
        if tag != target_tag {
            continue;
        }

        let field_type = read_le_u16(data, entry_offset + 2)?;
        let count = read_le_u32(data, entry_offset + 4)? as usize;
        if count == 0 {
            return None;
        }

        if field_type == 3 {
            if count <= 2 {
                return read_le_u16(data, entry_offset + 8);
            }

            let value_offset = read_le_u32(data, entry_offset + 8)? as usize;
            return read_le_u16(data, value_offset);
        }

        if field_type == 4 && count == 1 {
            let value = read_le_u32(data, entry_offset + 8)?;
            return Some((value & 0xffff) as u16);
        }

        return None;
    }

    None
}

fn read_le_u16(data: &[u8], offset: usize) -> Option<u16> {
    let bytes: [u8; 2] = data.get(offset..offset.checked_add(2)?)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read_le_u32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn map_fujifilm_film_mode(code: u16) -> Option<&'static str> {
    match code {
        0x000 => Some("PROVIA"),
        0x100 => Some("STUDIO-PORTRAIT"),
        0x110 => Some("STUDIO-PORTRAIT-ENHANCED-SATURATION"),
        0x120 => Some("ASTIA"),
        0x130 => Some("STUDIO-PORTRAIT-INCREASED-SHARPNESS"),
        0x200 => Some("VELVIA"),
        0x300 => Some("STUDIO-PORTRAIT-EX"),
        0x400 => Some("VELVIA"),
        0x500 => Some("PRO-NEG-STD"),
        0x501 => Some("PRO-NEG-HI"),
        0x600 => Some("CLASSIC-CHROME"),
        0x700 => Some("ETERNA"),
        0x800 => Some("CLASSIC-NEG"),
        0x900 => Some("BLEACH-BYPASS"),
        0xA00 => Some("NOSTALGIC-NEG"),
        0xB00 => Some("REALA ACE"),
        0xC00 => Some("FORTE CHROME"),
        _ => None,
    }
}

fn parse_date(input: &str) -> Option<jiff::ZonedDateTime> {
    let normalized = input.trim();

    crate::datetime::parse_local_datetime(
        normalized,
        &[
            "%Y:%m:%d %H:%M:%S",
            "%Y-%m-%d %H:%M:%S",
            "%Y-%m-%dT%H:%M:%S%.f",
        ],
        &["%Y:%m:%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f"],
        &jiff::tz::TimeZone::system(),
    )
}

#[cfg(test)]
mod tests {
    use super::{
        map_fujifilm_film_mode, normalize_film_simulation_from_saturation,
        normalize_film_simulation_name, parse_fujifilm_film_mode_code,
        pick_film_simulation_from_json,
    };
    use serde_json::json;

    #[test]
    fn parse_fujifilm_film_mode_from_maker_note() {
        // Minimal Fujifilm MakerNote:
        // "FUJIFILM" + 0x0000000c + first IFD offset(0x1a)
        // IFD[1]: tag=0x1401(FilmMode), type=SHORT, count=1, value=0x0700(ETERNA)
        let mut note = vec![0u8; 26 + 2 + 12 + 4];
        note[0..8].copy_from_slice(b"FUJIFILM");
        note[8..12].copy_from_slice(&12u32.to_le_bytes());
        note[12..16].copy_from_slice(&26u32.to_le_bytes());
        note[26..28].copy_from_slice(&1u16.to_le_bytes());

        let entry = 28usize;
        note[entry..entry + 2].copy_from_slice(&0x1401u16.to_le_bytes());
        note[entry + 2..entry + 4].copy_from_slice(&3u16.to_le_bytes());
        note[entry + 4..entry + 8].copy_from_slice(&1u32.to_le_bytes());
        note[entry + 8..entry + 10].copy_from_slice(&0x0700u16.to_le_bytes());

        let code = parse_fujifilm_film_mode_code(&note);
        assert_eq!(code, Some(0x0700));
    }

    #[test]
    fn map_fujifilm_film_mode_name() {
        assert_eq!(map_fujifilm_film_mode(0x000), Some("PROVIA"));
        assert_eq!(map_fujifilm_film_mode(0x700), Some("ETERNA"));
        assert_eq!(map_fujifilm_film_mode(0xB00), Some("REALA ACE"));
        assert_eq!(map_fujifilm_film_mode(0xC00), Some("FORTE CHROME"));
        assert_eq!(map_fujifilm_film_mode(0xFFFF), None);
    }

    #[test]
    fn normalize_film_simulation_name_from_text() {
        assert_eq!(
            normalize_film_simulation_name("F0/Standard (Provia)", true).as_deref(),
            Some("PROVIA")
        );
        assert_eq!(
            normalize_film_simulation_name("Reala ACE", true).as_deref(),
            Some("REALA ACE")
        );
        assert_eq!(
            normalize_film_simulation_name("Aperture-priority AE", false),
            None
        );
    }

    #[test]
    fn normalize_film_simulation_from_saturation_values() {
        assert_eq!(
            normalize_film_simulation_from_saturation("Acros").as_deref(),
            Some("ACROS")
        );
        assert_eq!(
            normalize_film_simulation_from_saturation("Acros Red Filter").as_deref(),
            Some("ACROS+ R FILTER")
        );
        assert_eq!(
            normalize_film_simulation_from_saturation("ACROS+Ye Filter").as_deref(),
            Some("ACROS+ Ye FILTER")
        );
        assert_eq!(
            normalize_film_simulation_from_saturation("B&W Green Filter").as_deref(),
            Some("MONOCHROME+ G FILTER")
        );
        assert_eq!(
            normalize_film_simulation_from_saturation("B&W Sepia").as_deref(),
            Some("SEPIA")
        );
        assert_eq!(
            normalize_film_simulation_from_saturation("Monochrome +R").as_deref(),
            Some("MONOCHROME+ R FILTER")
        );
        assert_eq!(normalize_film_simulation_from_saturation("+2 (high)"), None);
    }

    #[test]
    fn pick_film_simulation_prefers_saturation_over_film_mode() {
        let json = json!({
            "Saturation": "Acros Red Filter",
            "FilmMode": "F0/Standard (Provia)"
        });
        assert_eq!(
            pick_film_simulation_from_json(&json, false).as_deref(),
            Some("ACROS+ R FILTER")
        );
    }

    #[test]
    fn pick_film_simulation_uses_film_mode_when_saturation_not_bw_family() {
        let json = json!({
            "Saturation": "+2 (high)",
            "FilmMode": "F0/Standard (Provia)"
        });
        assert_eq!(
            pick_film_simulation_from_json(&json, false).as_deref(),
            Some("PROVIA")
        );
    }

    #[test]
    fn pick_film_simulation_uses_camera_profile_when_film_mode_missing() {
        let json = json!({
            "Saturation": "+2 (high)",
            "CameraProfile": "Camera PROVIA/Standard"
        });
        assert_eq!(
            pick_film_simulation_from_json(&json, false).as_deref(),
            Some("PROVIA")
        );
    }

    #[test]
    fn pick_film_simulation_parses_acros_filter_from_camera_profile() {
        let json = json!({
            "CameraProfile": "Camera ACROS+R Filter"
        });
        assert_eq!(
            pick_film_simulation_from_json(&json, false).as_deref(),
            Some("ACROS+ R FILTER")
        );
    }

    #[test]
    fn dng_prefers_development_profile_over_capture_film_mode() {
        let json = json!({
            "FilmMode": "Reala ACE",
            "CameraProfile": "Camera CLASSIC CHROME"
        });
        assert_eq!(
            pick_film_simulation_from_json(&json, true).as_deref(),
            Some("CLASSIC CHROME")
        );
        assert_eq!(
            pick_film_simulation_from_json(&json, false).as_deref(),
            Some("REALA ACE")
        );
    }

    #[test]
    fn forte_chrome_capture_with_different_exiftool_versions() {
        for mode in [json!("Forte Chrome"), json!("Unknown (0xc00)"), json!(3072)] {
            let json = json!({"FilmMode": mode});
            assert_eq!(
                pick_film_simulation_from_json(&json, false).as_deref(),
                Some("FORTE CHROME")
            );
        }
    }

    #[test]
    fn forte_chrome_look_overrides_provia_and_velvia() {
        for (look, expected) in [
            ("Camera FORTE CHROME", "FORTE CHROME"),
            ("Camera FORTE-CHROME", "FORTE CHROME"),
            ("Camera FORTE CHROME Custom", "Velvia"),
        ] {
            let json = json!({
                "LookName": look,
                "CameraProfile": "Camera PROVIA/Standard",
                "FilmMode": "F2/Fujichrome (Velvia)"
            });
            assert_eq!(
                pick_film_simulation_from_json(&json, false).as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn embedded_look_overrides_base_profile_and_capture_film_mode() {
        let json = json!({
            "LookName": "Camera BLEACH BYPASS",
            "CameraProfile": "Camera PROVIA/Standard",
            "FilmMode": "Reala ACE"
        });
        assert_eq!(
            pick_film_simulation_from_json(&json, false).as_deref(),
            Some("ETERNA BLEACH BYPASS")
        );
        assert_eq!(
            pick_film_simulation_from_json(&json, true).as_deref(),
            Some("ETERNA BLEACH BYPASS")
        );
    }

    #[test]
    fn unrecognized_embedded_look_preserves_existing_profile_precedence() {
        let json = json!({
            "LookName": "Adobe Color",
            "CameraProfile": "Camera PROVIA/Standard",
            "FilmMode": "Reala ACE"
        });
        assert_eq!(
            pick_film_simulation_from_json(&json, false).as_deref(),
            Some("REALA ACE")
        );
        assert_eq!(
            pick_film_simulation_from_json(&json, true).as_deref(),
            Some("PROVIA")
        );
    }

    #[test]
    fn dng_uses_capture_film_mode_when_profile_is_unrecognized() {
        let json = json!({
            "FilmMode": "Reala ACE",
            "CameraProfile": "Adobe Standard"
        });
        assert_eq!(
            pick_film_simulation_from_json(&json, true).as_deref(),
            Some("REALA ACE")
        );
    }
}

//! Windows path encoding shared by Platform adapters.

use std::path::Path;

pub fn is_absolute(path: &Path) -> bool {
    is_drive_absolute(path) || path.is_absolute()
}

pub fn has_drive_prefix(path: &Path) -> bool {
    drive_units(path).get(1) == Some(&u16::from(b':'))
}

fn normalized_windows_path_units(units: Vec<u16>) -> Vec<u16> {
    let units = strip_verbatim_prefix(units);
    let mut normalized = Vec::with_capacity(units.len());
    for unit in units {
        let unit = match unit {
            unit if unit == u16::from(b'/') => u16::from(b'\\'),
            unit if (b'A' as u16..=b'Z' as u16).contains(&unit) => unit + 32,
            unit => unit,
        };
        normalized.push(unit);
    }
    normalize_components(normalized)
}

fn normalize_components(units: Vec<u16>) -> Vec<u16> {
    let separator = u16::from(b'\\');
    let has_root = units.get(1) == Some(&u16::from(b':')) || units.starts_with(&[separator]);
    let (mut result, rest) =
        if units.get(1) == Some(&u16::from(b':')) && units.get(2) == Some(&separator) {
            (units[..3].to_vec(), &units[3..])
        } else if units.starts_with(&[separator, separator]) {
            (vec![separator, separator], &units[2..])
        } else {
            (Vec::new(), units.as_slice())
        };
    let mut components = Vec::<Vec<u16>>::new();
    for component in rest.split(|unit| *unit == separator) {
        if component.is_empty() || component == [u16::from(b'.')] {
            continue;
        }
        if component == [u16::from(b'.'), u16::from(b'.')] {
            if !has_root && components.is_empty() {
                continue;
            }
            components.pop();
            continue;
        }
        components.push(component.to_vec());
    }
    for (index, component) in components.into_iter().enumerate() {
        if index > 0 {
            result.push(separator);
        }
        result.extend(component);
    }
    result
}

fn strip_verbatim_prefix(units: Vec<u16>) -> Vec<u16> {
    const VERBATIM: &[u16] = &[b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    let Some(rest) = units.strip_prefix(VERBATIM) else {
        return units;
    };
    let is_unc = rest.len() >= 4
        && rest[..3]
            .iter()
            .map(|unit| unit | 0x20)
            .eq([b'u' as u16, b'n' as u16, b'c' as u16])
        && rest[3] == b'\\' as u16;
    if is_unc {
        let mut value = vec![b'\\' as u16, b'\\' as u16];
        value.extend_from_slice(&rest[4..]);
        value
    } else {
        rest.to_vec()
    }
}

pub fn same_windows_path(left: &Path, right: &Path) -> bool {
    normalized_windows_path_units(path_units(left))
        == normalized_windows_path_units(path_units(right))
}

pub fn parent_windows_path(path: &Path) -> Vec<u16> {
    let mut normalized = normalized_windows_path_units(path_units(path));
    let Some(separator) = normalized
        .iter()
        .rposition(|unit| *unit == u16::from(b'\\'))
    else {
        return normalized;
    };
    normalized.truncate(separator);
    normalized
}

pub fn from_wide(units: &[u16]) -> std::ffi::OsString {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStringExt;

        std::ffi::OsString::from_wide(units)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let length = units
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(units.len());
        std::ffi::OsString::from(String::from_utf16_lossy(&units[..length]))
    }
}

fn is_drive_absolute(path: &Path) -> bool {
    let units = drive_units(path);
    units
        .first()
        .is_some_and(|unit| u8::try_from(*unit).is_ok_and(|byte| byte.is_ascii_alphabetic()))
        && units.get(1) == Some(&u16::from(b':'))
        && matches!(
            units.get(2),
            Some(unit) if *unit == u16::from(b'/') || *unit == u16::from(b'\\')
        )
}

fn drive_units(path: &Path) -> Vec<u16> {
    path_units(path).into_iter().take(3).collect()
}

pub fn path_units(path: &Path) -> Vec<u16> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;

        path.as_os_str().encode_wide().collect()
    }
    #[cfg(not(target_os = "windows"))]
    {
        path.as_os_str().to_string_lossy().encode_utf16().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drive_relative_paths_are_not_absolute() {
        assert!(!is_absolute(Path::new(r"C:relative\wcenter.log")));
        assert!(is_absolute(Path::new(r"C:\absolute\wcenter.log")));
        assert!(is_absolute(Path::new(r"C:/absolute/wcenter.log")));
    }

    #[test]
    fn managed_path_comparison_normalizes_extended_prefixes_and_separators() {
        assert!(same_windows_path(
            Path::new(r"\\?\C:\Users\Alice\AppData\Local\Programs\wcenter\wcenter.exe"),
            Path::new(r"c:/users/alice/appdata/local/programs/wcenter/wcenter.exe")
        ));
        assert!(same_windows_path(
            Path::new(r"\\?\UNC\server\share\wcenter.exe"),
            Path::new(r"\\server\share\wcenter.exe")
        ));
        assert!(same_windows_path(
            Path::new(r"\\?\unc\server\share\wcenter.exe"),
            Path::new(r"\\SERVER\share\wcenter.exe")
        ));
        assert!(same_windows_path(
            Path::new(r"C:\Program Files\wcenter\wcenter.exe"),
            Path::new(r"C:\Program Files\.\wcenter\wcenter.exe")
        ));
        assert!(same_windows_path(
            Path::new(r"C:\Program Files\wcenter\sub\..\wcenter.exe"),
            Path::new(r"C:\Program Files\wcenter\wcenter.exe")
        ));
        assert!(!same_windows_path(
            Path::new(r"C:\Program Files\wcenter\wcenter.exe"),
            Path::new(r"C:\Program Files\other\wcenter.exe")
        ));
        assert!(!same_windows_path(
            Path::new(r"\\server\share\wcenter.exe"),
            Path::new(r"\server\share\wcenter.exe")
        ));
        assert!(same_windows_path(
            Path::new(r"C:\Program Files\..\..\wcenter.exe"),
            Path::new(r"C:\wcenter.exe")
        ));
        assert_eq!(
            parent_windows_path(Path::new(
                r"\\?\C:\Users\Alice\AppData\Local\Programs\wcenter\wcenter.exe"
            )),
            normalized_windows_path_units(path_units(Path::new(
                r"C:\Users\Alice\AppData\Local\Programs\wcenter"
            )))
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn wide_round_trip_preserves_non_unicode_units() {
        let mut units = r"C:\logs\".encode_utf16().collect::<Vec<_>>();
        units.extend([0xD800, b'w' as u16]);
        units.extend(r"\wcenter.log".encode_utf16());
        let wide = from_wide(&units);
        let path = Path::new(&wide);

        assert_eq!(path_units(path), units);
        assert!(is_absolute(path));
    }
}

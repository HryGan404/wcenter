//! Windows path encoding shared by Platform adapters.

use std::path::Path;

pub fn is_absolute(path: &Path) -> bool {
    is_drive_absolute(path) || path.is_absolute()
}

pub fn has_drive_prefix(path: &Path) -> bool {
    drive_units(path).get(1) == Some(&u16::from(b':'))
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

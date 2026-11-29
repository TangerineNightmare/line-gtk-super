use std::path::{Path, PathBuf};

pub fn unique_download_dest(dir: &Path, suggested_name: &str) -> PathBuf {
    let safe = sanitize_filename(suggested_name);
    let candidate = dir.join(&safe);
    if !candidate.exists() {
        return candidate;
    }
    let stem = Path::new(&safe)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("download");
    let extension = Path::new(&safe)
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| format!(".{value}"))
        .unwrap_or_default();
    // Leave room for the "-N" suffix inside the file name length limit.
    let stem = truncate_bytes(stem, MAX_NAME_BYTES - 6 - extension.len());
    for sequence in 1..10_000 {
        let alternative = dir.join(format!("{stem}-{sequence}{extension}"));
        if !alternative.exists() {
            return alternative;
        }
    }
    dir.join(format!("{stem}-dup{extension}"))
}

pub fn sanitize_filename(suggested_name: &str) -> String {
    let safe = suggested_name
        .chars()
        .map(|character| {
            if matches!(character, '/' | '\\' | '\0') || character.is_control() {
                '_'
            } else {
                character
            }
        })
        .collect::<String>();
    let safe = safe.trim().trim_matches('.');
    if safe.is_empty() || matches!(safe, "." | "..") {
        return "download.bin".into();
    }
    if safe.len() <= MAX_NAME_BYTES {
        return safe.to_string();
    }
    // Linux file names stop at 255 bytes; a long multibyte name exceeds that.
    // Shorten the stem on a character boundary and keep a short extension.
    let path = Path::new(safe);
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .filter(|value| value.len() <= 16)
        .map(|value| format!(".{value}"))
        .unwrap_or_default();
    let stem = if extension.is_empty() {
        safe
    } else {
        path.file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or(safe)
    };
    format!(
        "{}{extension}",
        truncate_bytes(stem, MAX_NAME_BYTES - extension.len())
    )
}

const MAX_NAME_BYTES: usize = 240;

fn truncate_bytes(value: &str, limit: usize) -> &str {
    if value.len() <= limit {
        return value;
    }
    let mut end = limit;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_paths_and_control_characters() {
        assert_eq!(sanitize_filename("../../secret\n.txt"), "_.._secret_.txt");
        assert_eq!(sanitize_filename(".."), "download.bin");
        assert_eq!(sanitize_filename(""), "download.bin");
    }

    #[test]
    fn long_multibyte_names_fit_and_keep_their_extension() {
        let name = format!("{}.txt", "ก".repeat(100));
        let safe = sanitize_filename(&name);
        assert!(safe.len() <= MAX_NAME_BYTES);
        assert!(safe.ends_with(".txt"));
        assert!(safe.starts_with("ก"));

        let dir = std::env::temp_dir().join(format!("line-long-name-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = unique_download_dest(&dir, &name);
        std::fs::write(&first, b"first").unwrap();
        let second = unique_download_dest(&dir, &name);
        std::fs::write(&second, b"second").unwrap();
        assert_ne!(first, second);
        let second_name = second.file_name().unwrap().to_str().unwrap();
        assert!(second_name.len() <= 255);
        assert!(second_name.ends_with("-1.txt"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn chooses_a_non_overwriting_destination() {
        let dir =
            std::env::temp_dir().join(format!("line-gtk-download-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("photo.jpg"), b"existing").unwrap();
        assert_eq!(
            unique_download_dest(&dir, "photo.jpg"),
            dir.join("photo-1.jpg")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}

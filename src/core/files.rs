//! Files that only the user may read, and which file a path is.

use std::path::Path;

/// Whether two paths lead to the same file, with whatever links or capitals they are written.
pub fn is_same(a: &Path, b: &Path) -> bool {
    a == b || std::fs::canonicalize(a).is_ok_and(|a| std::fs::canonicalize(b).is_ok_and(|b| a == b))
}

/// The program of a command line of Windows: what goes between quotes or, without them, all until the first option.
pub fn program_of(command: &str) -> &Path {
    let command = command.trim();
    let program = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next(),
        None => command.split(" -").next(),
    };
    Path::new(program.unwrap_or(command))
}

#[cfg(unix)]
pub fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    f.write_all(text.as_bytes())
}

/// On Windows, the data folder is under the user profile, which is already private.
#[cfg(not(unix))]
pub fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    std::fs::write(path, text)
}

/// Replaces a private file at once: whoever reads it finds the old one or the new one, never half.
pub fn replace_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let aside = path.with_extension("new");
    let _ = std::fs::remove_file(&aside);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options.open(&aside).and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()));
    written.and_then(|()| std::fs::rename(&aside, path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&aside);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_the_file_it_leads_to() {
        let dir = std::env::temp_dir().join(format!("skydive-same-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("in")).unwrap();
        let file = dir.join("app");
        std::fs::write(&file, "").unwrap();
        assert!(is_same(&file, &dir.join("in").join("..").join("app")));
        assert!(!is_same(&file, &dir.join("other")) && !is_same(&dir.join("other"), &dir.join("another")));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_program_of_a_command_line() {
        for command in [r#""C:\my apps\app.exe" --background"#, r"C:\my apps\app.exe --background", r"C:\my apps\app.exe"] {
            assert_eq!(program_of(command), Path::new(r"C:\my apps\app.exe"));
        }
    }
}

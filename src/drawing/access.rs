//! File access rules for Drawing Studio.
//!
//! MCP tools may only read and write pictures inside the drawings folder
//! (`Studio::default_dir()`), the folders the person picked on screen this
//! session (`Studio::grants`), and the folders listed in the
//! `RUSTUDIO_DRAW_ROOTS` environment variable (desktop development; the
//! platform path separator splits the list). A relative path means "inside the
//! drawings folder". Paths with `..`, NUL bytes, links that lead out of a root,
//! and files that are not .png, .jpg, .jpeg, .rsd or .ipv (.ipv is read only) are refused, and reads are
//! size-checked before the file is loaded.

use std::path::{Component, Path, PathBuf};

pub const MAX_READ_BYTES: u64 = 64 * 1024 * 1024;
const EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "rsd", "ipv"];

fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// The folders a path may live in.
pub fn roots(default_dir: &Path, grants: &[PathBuf]) -> Vec<PathBuf> {
    let mut v = vec![default_dir.to_path_buf()];
    v.extend(grants.iter().cloned());
    if let Some(extra) = std::env::var_os("RUSTUDIO_DRAW_ROOTS") {
        v.extend(std::env::split_paths(&extra).filter(|p| p.is_absolute()));
    }
    v
}

fn lexical(path: &str, default_dir: &Path) -> Result<PathBuf, String> {
    if path.trim().is_empty() {
        return Err("The path is empty.".into());
    }
    if path.contains('\0') || path.len() > 4096 {
        return Err("The path is not valid.".into());
    }
    let p = Path::new(path);
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("Paths with \"..\" are not allowed.".into());
    }
    Ok(if p.is_absolute() { p.to_path_buf() } else { default_dir.join(p) })
}

fn check_extension(p: &Path, exts: &[&str]) -> Result<(), String> {
    let ext = p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
    match ext {
        Some(e) if exts.contains(&e.as_str()) => Ok(()),
        _ => Err(format!("Only {} files can be used.", exts.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(", "))),
    }
}

fn denied(path: &Path, default_dir: &Path) -> String {
    format!(
        "{} is outside the folders Drawing Studio may use. Put the file in {} (or pass \"data\" as base64), or open it on screen first.",
        path.display(),
        default_dir.display()
    )
}

fn inside(p: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|r| p.starts_with(canon(r)))
}

/// A file to read: it exists, is a regular file inside a root, has an allowed
/// extension and is not larger than `MAX_READ_BYTES`.
pub fn resolve_read(path: &str, default_dir: &Path, grants: &[PathBuf]) -> Result<PathBuf, String> {
    resolve_read_ext(path, default_dir, grants, &EXTENSIONS, MAX_READ_BYTES)
}

/// `resolve_read` for another set of file types and size limit (Motion X media).
pub fn resolve_read_ext(path: &str, default_dir: &Path, grants: &[PathBuf], exts: &[&str], max_bytes: u64) -> Result<PathBuf, String> {
    let p = lexical(path, default_dir)?;
    check_extension(&p, exts)?;
    let real = std::fs::canonicalize(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    if !inside(&real, &roots(default_dir, grants)) {
        return Err(denied(&p, default_dir));
    }
    let meta = std::fs::metadata(&real).map_err(|e| format!("{}: {e}", p.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file.", p.display()));
    }
    if meta.len() > max_bytes {
        return Err(format!("{} is too large ({} MB; the limit is {} MB).", p.display(), meta.len() / (1024 * 1024), max_bytes / (1024 * 1024)));
    }
    Ok(real)
}

/// A file to write: the folder is created inside a root, an existing link is
/// never followed, and the extension is allowed.
pub fn resolve_write(path: &str, default_dir: &Path, grants: &[PathBuf]) -> Result<PathBuf, String> {
    resolve_write_ext(path, default_dir, grants, &EXTENSIONS)
}

/// `resolve_write` for another set of file types.
pub fn resolve_write_ext(path: &str, default_dir: &Path, grants: &[PathBuf], exts: &[&str]) -> Result<PathBuf, String> {
    let p = lexical(path, default_dir)?;
    check_extension(&p, exts)?;
    let rs = roots(default_dir, grants);
    // Which root is it under, judged by the written path before any folder exists.
    let root = rs.iter().find(|r| p.starts_with(r) || p.starts_with(canon(r))).ok_or_else(|| denied(&p, default_dir))?;
    let parent = p.parent().ok_or("The path has no folder.")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let real_parent = std::fs::canonicalize(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    if !real_parent.starts_with(canon(root)) {
        return Err(denied(&p, default_dir));
    }
    let name = p.file_name().ok_or("The path has no file name.")?;
    let target = real_parent.join(name);
    if let Ok(m) = std::fs::symlink_metadata(&target) {
        if m.file_type().is_symlink() || m.is_dir() {
            return Err(format!("{} is a link or a folder.", target.display()));
        }
    }
    Ok(target)
}

/// Reads a whole file after `resolve_read`.
pub fn read(path: &str, default_dir: &Path, grants: &[PathBuf]) -> Result<Vec<u8>, String> {
    let real = resolve_read(path, default_dir, grants)?;
    std::fs::read(&real).map_err(|e| format!("{}: {e}", real.display()))
}

/// Writes through a temporary file and a rename, so a crash never leaves half a picture.
pub fn write_atomic(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = target.with_extension("tmp-write");
    std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", target.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rsd-access-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn relative_paths_live_in_the_drawings_folder() {
        let d = dir("rel");
        let t = resolve_write("sub/a.png", &d, &[]).unwrap();
        assert!(t.starts_with(canon(&d)) && t.ends_with("sub/a.png"));
        std::fs::write(&t, b"x").unwrap();
        assert!(resolve_read("sub/a.png", &d, &[]).is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn parent_dirs_other_roots_and_odd_names_are_refused() {
        let d = dir("deny");
        let other = dir("other");
        assert!(resolve_write("../x.png", &d, &[]).is_err());
        assert!(resolve_write("a\0b.png", &d, &[]).is_err());
        assert!(resolve_write("", &d, &[]).is_err());
        assert!(resolve_write("notes.txt", &d, &[]).is_err());
        let outside = other.join("o.png");
        std::fs::write(&outside, b"x").unwrap();
        assert!(resolve_read(outside.to_str().unwrap(), &d, &[]).unwrap_err().contains("outside"));
        assert!(resolve_write(other.join("n.png").to_str().unwrap(), &d, &[]).is_err());
        assert!(resolve_read(outside.to_str().unwrap(), &d, &[other.clone()]).is_ok(), "a granted folder is allowed");
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[cfg(unix)]
    #[test]
    fn links_cannot_lead_out_of_a_root() {
        let d = dir("link");
        let other = dir("linkother");
        std::fs::write(other.join("secret.png"), b"x").unwrap();
        std::os::unix::fs::symlink(&other, d.join("out")).unwrap();
        assert!(resolve_read("out/secret.png", &d, &[]).is_err());
        assert!(resolve_write("out/new.png", &d, &[]).is_err());
        std::os::unix::fs::symlink(other.join("secret.png"), d.join("l.png")).unwrap();
        assert!(resolve_write("l.png", &d, &[]).is_err());
        assert!(resolve_read("l.png", &d, &[]).is_err());
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn big_files_are_refused_before_loading() {
        let d = dir("big");
        let f = d.join("big.png");
        let file = std::fs::File::create(&f).unwrap();
        file.set_len(MAX_READ_BYTES + 1).unwrap();
        assert!(resolve_read("big.png", &d, &[]).unwrap_err().contains("too large"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn atomic_write_replaces_the_file() {
        let d = dir("atomic");
        let t = d.join("a.rsd");
        write_atomic(&t, b"one").unwrap();
        write_atomic(&t, b"two").unwrap();
        assert_eq!(std::fs::read(&t).unwrap(), b"two");
        assert!(!d.join("a.tmp-write").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}

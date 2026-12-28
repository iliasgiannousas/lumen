use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{BufferId, BufferManager, Language, normalize_path};

pub fn create_file(path: &Path) -> io::Result<PathBuf> {
    if path.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "file path cannot be empty",
        ));
    }
    if path.file_name().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "file path must include a file name",
        ));
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        if parent.exists() && !parent.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("parent path is not a directory: {}", parent.display()),
            ));
        }
        fs::create_dir_all(parent)?;
    }

    OpenOptions::new().write(true).create_new(true).open(path)?;
    Ok(path.to_path_buf())
}

pub fn create_dir(path: &Path) -> io::Result<PathBuf> {
    if path.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "directory path cannot be empty",
        ));
    }
    if path.file_name().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "directory path must include a directory name",
        ));
    }
    if fs::symlink_metadata(path).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("path already exists: {}", path.display()),
        ));
    }
    fs::create_dir_all(path)?;
    Ok(path.to_path_buf())
}

pub fn rename_path(from: &Path, to: &Path) -> io::Result<PathBuf> {
    if from.as_os_str().is_empty() || to.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "rename paths cannot be empty",
        ));
    }
    let _meta = fs::symlink_metadata(from)?;
    if to.file_name().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "target path must include a file or directory name",
        ));
    }
    if from == to {
        return Ok(to.to_path_buf());
    }

    let case_only_same_parent = is_case_only_sibling_rename(from, to);
    if !case_only_same_parent && fs::symlink_metadata(to).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("target path already exists: {}", to.display()),
        ));
    }

    if let Some(parent) = to.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    fs::rename(from, to)?;
    Ok(to.to_path_buf())
}

pub fn delete_path(path: &Path) -> io::Result<()> {
    if path.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "delete path cannot be empty",
        ));
    }
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if path.is_dir() => fs::remove_dir(path).map_err(|_| err),
            Err(err) => Err(err),
        }
    } else if meta.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

pub fn duplicate_path(src: &Path) -> io::Result<PathBuf> {
    if src.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "source path cannot be empty",
        ));
    }
    let meta = fs::symlink_metadata(src)?;
    let is_dir = meta.is_dir() || (meta.file_type().is_symlink() && src.is_dir());
    let dest = next_duplicate_destination(src, is_dir)?;

    if is_dir {
        copy_dir_recursive(src, &dest)?;
    } else {
        fs::copy(src, &dest)?;
    }
    Ok(dest)
}

pub fn move_path(src: &Path, dest_dir: &Path) -> io::Result<PathBuf> {
    if src.as_os_str().is_empty() || dest_dir.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "move paths cannot be empty",
        ));
    }
    let meta = fs::symlink_metadata(src)?;
    if !dest_dir.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("destination is not a directory: {}", dest_dir.display()),
        ));
    }
    let file_name = src.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "source path must include a file or directory name",
        )
    })?;
    let target = dest_dir.join(file_name);

    let norm_src = normalize_path(src);
    let norm_dest_dir = normalize_path(dest_dir);
    let norm_target = normalize_path(&target);
    if norm_src == norm_target {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "source is already in destination directory",
        ));
    }
    if meta.is_dir() && norm_dest_dir.starts_with(&norm_src) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "cannot move a directory into itself",
        ));
    }
    if fs::symlink_metadata(&target).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("target path already exists: {}", target.display()),
        ));
    }

    match fs::rename(src, &target) {
        Ok(()) => Ok(target),
        Err(err) => {
            if is_cross_device_error(&err) {
                if meta.is_dir() {
                    copy_dir_recursive(src, &target)?;
                    fs::remove_dir_all(src)?;
                } else {
                    fs::copy(src, &target)?;
                    fs::remove_file(src)?;
                }
                Ok(target)
            } else {
                Err(err)
            }
        }
    }
}

pub fn remap_path_for_rename(doc_path: &Path, old_path: &Path, new_path: &Path) -> Option<PathBuf> {
    let norm_doc = normalize_path(doc_path);
    let norm_old = normalize_path(old_path);
    if norm_doc == norm_old {
        return Some(new_path.to_path_buf());
    }
    if let Ok(rel) = norm_doc.strip_prefix(&norm_old)
        && !rel.as_os_str().is_empty()
    {
        return Some(new_path.join(rel));
    }
    if doc_path == old_path {
        return Some(new_path.to_path_buf());
    }
    if let Ok(rel) = doc_path.strip_prefix(old_path)
        && !rel.as_os_str().is_empty()
    {
        return Some(new_path.join(rel));
    }
    None
}

pub fn remap_open_buffers(
    buffers: &mut BufferManager,
    old_path: &Path,
    new_path: &Path,
) -> Vec<(BufferId, PathBuf, PathBuf)> {
    let ids: Vec<BufferId> = buffers.buffer_ids().to_vec();
    let mut remapped = Vec::new();
    for id in ids {
        let Some(doc) = buffers.get_mut(id) else {
            continue;
        };
        let Some(current_path) = doc.path().map(Path::to_path_buf) else {
            continue;
        };
        let Some(updated_path) = remap_path_for_rename(&current_path, old_path, new_path) else {
            continue;
        };
        doc.path = Some(updated_path.clone());
        let text = doc.text();
        let new_lang = Language::from_path_and_content(Some(&updated_path), &text);
        if new_lang != doc.language() {
            doc.set_language(new_lang);
        }
        remapped.push((id, current_path, updated_path));
    }
    remapped
}

pub fn find_buffers_under_path(buffers: &BufferManager, target: &Path) -> Vec<BufferId> {
    let norm_target = normalize_path(target);
    buffers
        .iter()
        .filter_map(|(id, doc)| {
            let doc_path = doc.path()?;
            let norm_doc = normalize_path(doc_path);
            if norm_doc == norm_target || norm_doc.starts_with(&norm_target) {
                Some(id)
            } else {
                None
            }
        })
        .collect()
}

pub fn strip_windows_verbatim_prefix(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\unc\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        return rest.to_string();
    }
    raw.to_string()
}

pub fn format_explorer_select_arg(path: &Path) -> String {
    let stripped = strip_windows_verbatim_prefix(&path.to_string_lossy());
    format!("/select,{stripped}")
}

pub fn reveal_in_os_file_manager(path: &Path) -> io::Result<()> {
    if path.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path cannot be empty",
        ));
    }
    if fs::symlink_metadata(path).is_err() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("path does not exist: {}", path.display()),
        ));
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let select_arg = format_explorer_select_arg(&resolved);
        Command::new("explorer.exe")
            .arg(select_arg)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg("-R").arg(path).spawn()?;
        return Ok(());
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target_dir = if path.is_dir() {
            path
        } else {
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
        };
        Command::new("xdg-open").arg(target_dir).spawn()?;
        return Ok(());
    }

    #[allow(unreachable_code)]
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "unsupported platform for reveal_in_os_file_manager",
    ))
}

fn is_case_only_sibling_rename(from: &Path, to: &Path) -> bool {
    if !cfg!(any(target_os = "windows", target_os = "macos")) {
        return false;
    }
    let Some(from_name) = from.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some(to_name) = to.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if from_name == to_name || !from_name.eq_ignore_ascii_case(to_name) {
        return false;
    }
    let from_parent = from.parent().map(normalize_path);
    let to_parent = to.parent().map(normalize_path);
    from_parent.is_some() && from_parent == to_parent
}

fn next_duplicate_destination(src: &Path, is_dir: bool) -> io::Result<PathBuf> {
    let parent = src
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = src
        .file_name()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "source path must include a file or directory name",
            )
        })?
        .to_string_lossy();

    let (stem, ext) = if is_dir {
        (file_name.as_ref(), None)
    } else if let Some((s, e)) = split_file_name_for_copy(&file_name) {
        (s, Some(e))
    } else {
        (file_name.as_ref(), None)
    };

    for idx in 1usize..=10_000 {
        let candidate_name = match (idx, ext) {
            (1, Some(e)) => format!("{stem} copy.{e}"),
            (1, None) => format!("{stem} copy"),
            (n, Some(e)) => format!("{stem} copy {n}.{e}"),
            (n, None) => format!("{stem} copy {n}"),
        };
        let candidate = parent.join(candidate_name);
        if fs::symlink_metadata(&candidate).is_err() {
            return Ok(candidate);
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not find an available duplicate filename",
    ))
}

fn split_file_name_for_copy(name: &str) -> Option<(&str, &str)> {
    let dot_idx = name.rfind('.')?;
    if dot_idx == 0 || dot_idx + 1 >= name.len() {
        return None;
    }
    Some((&name[..dot_idx], &name[dot_idx + 1..]))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry_res in fs::read_dir(src)? {
        let entry = entry_res?;
        let src_child = entry.path();
        let dst_child = dst.join(entry.file_name());
        let ft = entry.file_type()?;
        if ft.is_dir() {
            copy_dir_recursive(&src_child, &dst_child)?;
        } else if ft.is_symlink() {
            if src_child.is_dir() {
                copy_dir_recursive(&src_child, &dst_child)?;
            } else {
                fs::copy(&src_child, &dst_child)?;
            }
        } else {
            fs::copy(&src_child, &dst_child)?;
        }
    }
    Ok(())
}

fn is_cross_device_error(err: &io::Error) -> bool {
    #[cfg(unix)]
    if err.raw_os_error() == Some(18) {
        return true;
    }
    #[cfg(windows)]
    if err.raw_os_error() == Some(17) {
        return true;
    }
    let _ = err;
    false
}

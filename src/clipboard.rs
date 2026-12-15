use std::path::Path;

use anyhow::Result;

/// Copy `paths` to the clipboard the way a file manager does: pasting into
/// Explorer/Dolphin creates the original files with their original names.
#[cfg(windows)]
pub fn copy_files(app: &gpui::App, paths: &[&Path]) -> Result<()> {
    use gpui::{ClipboardEntry, ClipboardItem, ExternalPaths};

    let owned: Vec<_> = paths.iter().map(|p| (*p).to_path_buf()).collect();
    app.write_to_clipboard(ClipboardItem {
        entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(
            owned.into_iter().collect(),
        ))],
    });
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn copy_files(_app: &gpui::App, paths: &[&Path]) -> Result<()> {
    copy_files_uri(paths)
}

#[cfg(target_os = "linux")]
pub fn copy_files_uri(paths: &[&Path]) -> Result<()> {
    use anyhow::anyhow;

    // Wayland: gpui has no file clipboard, so offer text/uri-list
    // the same payload a drag of these files carries.
    let list = file_uri_list(paths);
    // Kill any selection owned from a previous copy, otherwise a
    // pasted-from offer keeps the clipboard and new copies are ignored.
    wl_clipboard_rs::copy::clear(
        wl_clipboard_rs::copy::ClipboardType::Regular,
        wl_clipboard_rs::copy::Seat::All,
    )
    .ok();
    wl_clipboard_rs::copy::Options::new()
        .copy(
            wl_clipboard_rs::copy::Source::Bytes(list.into_bytes().into()),
            wl_clipboard_rs::copy::MimeType::Specific("text/uri-list".into()),
        )
        .map_err(|e| anyhow!("clipboard: {e}"))?;
    Ok(())
}

fn file_uri_list(paths: &[&Path]) -> String {
    paths
        .iter()
        .map(|p| format!("file://{}\n", encode_uri_path(&p.to_string_lossy())))
        .collect()
}

fn encode_uri_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.as_bytes() {
        let c = *b;
        // unreserved + ':' (Windows drive letters)
        if c.is_ascii_alphanumeric() || matches!(c, b'/' | b'-' | b'.' | b'_' | b'~' | b':') {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}


use std::path::Path;

use anyhow::Result;

/// Copy `paths` to the clipboard the way a file manager does: pasting into
/// Explorer/Dolphin creates the original files with their original names.
#[cfg(windows)]
pub fn copy_files(_app: &gpui::App, paths: &[&Path]) -> Result<()> {
    win::copy_files(paths)
}

/// Offer `paths` as an external file drag to the OS (Explorer etc.).
/// Windows only: on Linux this is handled by gpui's Wayland backend.
#[cfg(windows)]
pub fn start_drag(paths: &[std::path::PathBuf]) {
    win::start_drag(paths)
}

/// Release gpui's mouse capture so OLE's drag loop can receive mouse input.
/// Must be called from the UI thread, at drag start, before `start_drag`.
#[cfg(windows)]
pub fn release_mouse_capture() {
    unsafe {
        windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture().ok();
    }
}

/// Open with the system default app via our own ShellExecuteW so failures
/// are logged (gpui's open_url swallows the error code).
#[cfg(windows)]
pub fn open_file_win(path: &Path) {
    win::shell_open(path)
}

#[cfg(target_os = "linux")]
pub fn copy_files(_app: &gpui::App, paths: &[&Path]) -> Result<()> {
    copy_files_uri(paths)
}

/// Offer `paths` the way a portal-aware file manager does: `text/uri-list`
/// for native receivers, plus `application/vnd.portal.filetransfer` (a
/// FileTransfer portal key) so sandboxed receivers can retrieve copies
/// through the document store regardless of their filesystem permissions.
#[cfg(target_os = "linux")]
pub fn copy_files_uri(paths: &[&Path]) -> Result<()> {
    use anyhow::anyhow;

    let key = portal_transfer(paths).ok();
    let list = file_uri_list(paths);
    // Kill any selection owned from a previous copy, otherwise a
    // pasted-from offer keeps the clipboard and new copies are ignored.
    wl_clipboard_rs::copy::clear(
        wl_clipboard_rs::copy::ClipboardType::Regular,
        wl_clipboard_rs::copy::Seat::All,
    )
    .ok();
    let mut sources = vec![wl_clipboard_rs::copy::MimeSource {
        source: wl_clipboard_rs::copy::Source::Bytes(list.into_bytes().into()),
        mime_type: wl_clipboard_rs::copy::MimeType::Specific("text/uri-list".into()),
    }];
    if let Some(key) = &key {
        sources.push(wl_clipboard_rs::copy::MimeSource {
            source: wl_clipboard_rs::copy::Source::Bytes(key.clone().into_bytes().into()),
            mime_type: wl_clipboard_rs::copy::MimeType::Specific(
                "application/vnd.portal.filetransfer".into(),
            ),
        });
    }
    wl_clipboard_rs::copy::Options::new()
        .copy_multi(sources)
        .map_err(|e| anyhow!("clipboard: {e}"))?;
    Ok(())
}

/// Register `paths` with the FileTransfer portal; returns the session key.
/// Stale keys from our previous copy are stopped.
#[cfg(target_os = "linux")]
pub(crate) fn portal_transfer(paths: &[&Path]) -> Result<String> {
    use std::{fs::File, sync::Mutex};

    use ashpd::documents::file_transfer::{AddFilesOptions, FileTransfer, StartTransferOptions};

    static LAST_KEY: Mutex<Option<String>> = Mutex::new(None);

    async_io::block_on(async {
        let proxy = FileTransfer::new().await?;
        if let Some(old) = LAST_KEY.lock().unwrap().take() {
            proxy.stop_transfer(&old).await.ok();
        }
        let key = proxy
            .start_transfer(
                StartTransferOptions::default()
                    .set_writeable(false)
                    .set_auto_stop(false),
            )
            .await?;
        let files: Vec<File> = paths
            .iter()
            .map(File::open)
            .collect::<std::io::Result<_>>()?;
        proxy
            .add_files(
                &key,
                &files.iter().collect::<Vec<_>>(),
                AddFilesOptions::default(),
            )
            .await?;
        *LAST_KEY.lock().unwrap() = Some(key.clone());
        Ok(key)
    })
}

#[cfg(target_os = "linux")]
fn file_uri_list(paths: &[&Path]) -> String {
    paths
        .iter()
        .map(|p| format!("file://{}\n", encode_uri_path(&p.to_string_lossy())))
        .collect()
}

/// Open `path` with the system default app. gpui routes this through
/// xdg-open/the File portal on Wayland and ShellExecute on Windows.
/// Wayland needs a percent-encoded `file://` URI; on Windows a bare path
/// is passed straight to ShellExecute (which misparses drive-letter URIs).
pub fn open_file(app: &gpui::App, path: &Path) {
    let _ = app;
    #[cfg(windows)]
    {
        open_file_win(path);
    }
    #[cfg(not(windows))]
    {
        app.open_url(&format!(
            "file://{}",
            encode_uri_path(&path.to_string_lossy())
        ));
    }
}

#[cfg(target_os = "linux")]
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

/// Direct Win32 file clipboard + drag: gpui 0.3's Windows backend silently
/// ignores ExternalPaths clipboard entries (write is a no-op) and never
/// initiates external drags, so we drive CF_HDROP / DoDragDrop ourselves.
#[cfg(windows)]
mod win {
    use std::mem::ManuallyDrop;
    use std::path::{Path, PathBuf};
    use std::ptr;
    use std::thread;
    use std::time::Duration;

    use anyhow::{Result, anyhow};
    use windows::Win32::Foundation::{
        DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, DV_E_FORMATETC,
        E_NOTIMPL, GlobalFree, HANDLE, HGLOBAL, POINT, S_OK,
    };
    use windows::Win32::System::Com::{
        DVASPECT_CONTENT, FORMATETC, IAdviseSink, IDataObject, IDataObject_Impl, IEnumFORMATETC,
        IEnumSTATDATA, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
    };
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::{
        CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DoDragDrop, IDropSource, IDropSource_Impl,
        OleInitialize, OleUninitialize,
    };
    use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::Shell::{DROPFILES, SHCreateStdEnumFmtEtc, ShellExecuteW};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId, SW_SHOWDEFAULT,
    };
    use windows::core::{BOOL, Error, HRESULT, HSTRING, h, implement};

    // CF_HDROP payload: DROPFILES header + NUL-separated UTF-16 path list +
    // final NUL (double-NUL terminated).
    fn hdrop_bytes(paths: &[&Path]) -> Vec<u8> {
        let wide: Vec<u16> = paths
            .iter()
            .flat_map(|p| {
                let s = p.to_string_lossy();
                s.encode_utf16().chain([0]).collect::<Vec<u16>>()
            })
            .chain([0])
            .collect();
        let hdr = std::mem::size_of::<DROPFILES>();
        let mut buf = vec![0u8; hdr + wide.len() * 2];
        let df = DROPFILES {
            pFiles: hdr as u32,
            pt: POINT { x: 0, y: 0 },
            fNC: BOOL(0),
            fWide: BOOL(1),
        };
        unsafe { ptr::write(buf.as_mut_ptr() as *mut DROPFILES, df) };
        for (i, w) in wide.iter().enumerate() {
            buf[hdr + i * 2..hdr + i * 2 + 2].copy_from_slice(&w.to_le_bytes());
        }
        buf
    }

    fn hdrop_global(data: &[u8]) -> windows::core::Result<HGLOBAL> {
        let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, data.len())? };
        let p = unsafe { GlobalLock(hmem) } as *mut u8;
        if p.is_null() {
            unsafe {
                let _ = GlobalFree(Some(hmem));
            }
            return Err(windows::core::Error::from_hresult(HRESULT(-1)));
        }
        unsafe { ptr::copy_nonoverlapping(data.as_ptr(), p, data.len()) };
        let _ = unsafe { GlobalUnlock(hmem) };
        Ok(hmem)
    }

    pub fn shell_open(path: &Path) {
        let mut ret = unsafe {
            ShellExecuteW(
                None,
                h!("open"),
                &HSTRING::from(path),
                None,
                None,
                SW_SHOWDEFAULT,
            )
        };
        if ret.0 as isize == 31 {
            // Windows quirk when Paint is the default for .jpg/.png/.bmp: the
            // ProgID has no "open" verb (error 31 NOASSOC) even though
            // Explorer double-click works. Retrying with the default verb
            // (NULL) matches what Explorer's double-click resolves to.
            ret = unsafe {
                ShellExecuteW(
                    None,
                    windows::core::PCWSTR::null(),
                    &HSTRING::from(path),
                    None,
                    None,
                    SW_SHOWDEFAULT,
                )
            };
        }
        let _ = ret;
    }

    pub fn copy_files(paths: &[&Path]) -> Result<()> {
        let data = hdrop_bytes(paths);
        unsafe {
            let mut opened = false;
            for _ in 0..10 {
                if OpenClipboard(None).is_ok() {
                    opened = true;
                    break;
                }
                thread::sleep(Duration::from_millis(30));
            }
            if !opened {
                return Err(anyhow!("clipboard busy"));
            }
            let hmem = hdrop_global(&data)?;
            let _ = EmptyClipboard();
            if SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(hmem.0))).is_err() {
                let _ = GlobalFree(Some(hmem));
                let _ = CloseClipboard();
                return Err(anyhow!("clipboard write failed"));
            }
            let _ = CloseClipboard();
        }
        Ok(())
    }

    pub fn start_drag(paths: &[PathBuf]) {
        let paths: Vec<PathBuf> = paths.to_vec();
        thread::spawn(move || unsafe {
            if OleInitialize(None).is_err() {
                return;
            }
            // OLE's drag loop runs on this thread, but mouse input goes to
            // the UI thread that got the button press. Share input state so
            // DoDragDrop can capture the mouse (the UI thread keeps pumping
            // messages meanwhile).
            let hwnd = GetForegroundWindow();
            let ui_tid = GetWindowThreadProcessId(hwnd, None);
            let our_tid = GetCurrentThreadId();
            let attached = AttachThreadInput(our_tid, ui_tid, true).as_bool();
            let obj = FileDrag { paths };
            let data: IDataObject = obj.clone().into();
            let source: IDropSource = obj.into();
            let mut effect = DROPEFFECT(0);
            // Block in OLE's modal drag loop until the user drops or cancels.
            let _ = DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut effect);
            if attached {
                let _ = AttachThreadInput(our_tid, ui_tid, false);
            }
            OleUninitialize();
        });
    }

    fn wants_hdrop(fmt: *const FORMATETC) -> bool {
        !fmt.is_null()
            && unsafe { (*fmt).cfFormat == CF_HDROP.0 && (*fmt).lindex == -1 }
            && unsafe { (*fmt).tymed & TYMED_HGLOBAL.0 as u32 != 0 }
            && unsafe { (*fmt).dwAspect == DVASPECT_CONTENT.0 }
    }

    #[derive(Clone)]
    #[implement(IDropSource, IDataObject)]
    struct FileDrag {
        paths: Vec<PathBuf>,
    }

    impl IDropSource_Impl for FileDrag_Impl {
        fn QueryContinueDrag(&self, escape: BOOL, state: MODIFIERKEYS_FLAGS) -> HRESULT {
            if escape.as_bool() {
                DRAGDROP_S_CANCEL
            } else if state & MK_LBUTTON == MODIFIERKEYS_FLAGS(0) {
                DRAGDROP_S_DROP
            } else {
                S_OK
            }
        }
        fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
            DRAGDROP_S_USEDEFAULTCURSORS
        }
    }

    impl IDataObject_Impl for FileDrag_Impl {
        fn GetData(&self, fmt: *const FORMATETC) -> windows::core::Result<STGMEDIUM> {
            if !wants_hdrop(fmt) {
                return Err(Error::from_hresult(DV_E_FORMATETC));
            }
            let refs: Vec<&Path> = self.paths.iter().map(|p| p.as_path()).collect();
            let hmem = hdrop_global(&hdrop_bytes(&refs))?;
            Ok(STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: STGMEDIUM_0 { hGlobal: hmem },
                pUnkForRelease: ManuallyDrop::new(None),
            })
        }
        fn GetDataHere(
            &self,
            _fmt: *const FORMATETC,
            _medium: *mut STGMEDIUM,
        ) -> windows::core::Result<()> {
            // Only TYMED_HGLOBAL via GetData is supported.
            Err(Error::from_hresult(DV_E_FORMATETC))
        }
        fn QueryGetData(&self, fmt: *const FORMATETC) -> HRESULT {
            if wants_hdrop(fmt) {
                S_OK
            } else {
                DV_E_FORMATETC
            }
        }
        fn GetCanonicalFormatEtc(
            &self,
            _fmtin: *const FORMATETC,
            _fmtout: *mut FORMATETC,
        ) -> HRESULT {
            DV_E_FORMATETC
        }
        fn SetData(
            &self,
            _fmt: *const FORMATETC,
            _medium: *const STGMEDIUM,
            _release: BOOL,
        ) -> windows::core::Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn EnumFormatEtc(&self, _direction: u32) -> windows::core::Result<IEnumFORMATETC> {
            unsafe {
                SHCreateStdEnumFmtEtc(&[FORMATETC {
                    cfFormat: CF_HDROP.0,
                    ptd: ptr::null_mut(),
                    dwAspect: DVASPECT_CONTENT.0,
                    lindex: -1,
                    tymed: TYMED_HGLOBAL.0 as u32,
                }])
            }
        }
        fn DAdvise(
            &self,
            _fmt: *const FORMATETC,
            _advf: u32,
            _sink: windows::core::Ref<IAdviseSink>,
        ) -> windows::core::Result<u32> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn DUnadvise(&self, _connection: u32) -> windows::core::Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn EnumDAdvise(&self) -> windows::core::Result<IEnumSTATDATA> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
    }
}

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use gpui::{
    App, AppContext, Bounds, ClickEvent, Context, ElementId, Entity, ExternalDragPayload,
    FileDragPaths, FocusHandle, FontWeight, IntoElement, KeyBinding, Menu, MenuItem, ObjectFit,
    Render, ScrollHandle, SharedString, TitlebarOptions, Window, WindowBounds, WindowHandle,
    WindowOptions, actions, div, img, prelude::*, px, rgb, size,
};

use crate::clipboard;
use crate::save::{self, Photo};

const PKG: &str = env!("CARGO_PKG_NAME");
const DESC: &str = env!("CARGO_PKG_DESCRIPTION");
/// Display name shown in the window title and desktop entry.
const APP_NAME: &str = DESC;
use gpui_scroll::{ScrollableExt, ScrollbarLayout, ScrollbarTheme, TrackClickBehavior};

const BG: u32 = 0x14151A;
const PANEL: u32 = 0x1C1E26;
const PANEL_ACTIVE: u32 = 0x262833;
const BORDER: u32 = 0x2C2F3A;
const ACCENT: u32 = 0xE5B84E;
const FG: u32 = 0xE8E8EF;
const MUTED: u32 = 0x9497A3;
const TILE_W: f32 = 184.;
const TILE_H: f32 = 123.;

actions!(
    sombras,
    [
        OpenSave,
        OpenPhoto,
        CopyImage,
        SelectAll,
        ClearSelection,
        ExportSelected,
        ExportAll,
        NextTab,
        PrevTab,
        QuitApp
    ]
);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    All,
    Sights,
    Favourites,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::All => "All 📷",
            Tab::Sights => "Sights 👁",
            Tab::Favourites => "Favourites ♥",
        }
    }
}

pub struct PhotoAlbum {
    slots: Vec<PathBuf>,
    loaded_path: Option<PathBuf>,
    photos: Vec<Photo>,
    tab: Tab,
    selected: HashSet<usize>,
    anchor: Option<usize>,
    status: SharedString,
    scroll: ScrollHandle,
    focus: FocusHandle,
}

pub fn run() {
    gpui_platform::application().run(|cx: &mut App| {
        install_desktop_entry();

        cx.activate(true);
        cx.on_action(|_: &QuitApp, cx| cx.quit());
        cx.bind_keys([
            KeyBinding::new("ctrl-c", CopyImage, None),
            KeyBinding::new("ctrl-enter", OpenPhoto, None),
            KeyBinding::new("ctrl-a", SelectAll, None),
            KeyBinding::new("escape", ClearSelection, None),
            KeyBinding::new("ctrl-o", OpenSave, None),
            KeyBinding::new("ctrl-e", ExportSelected, None),
            KeyBinding::new("ctrl-tab", NextTab, None),
            KeyBinding::new("ctrl-shift-tab", PrevTab, None),
            KeyBinding::new("cmd-c", CopyImage, None),
            KeyBinding::new("cmd-a", SelectAll, None),
            KeyBinding::new("cmd-o", OpenSave, None),
        ]);
        cx.set_menus(vec![
            Menu::new("File").items([
                MenuItem::action("Open Save…", OpenSave),
                MenuItem::separator(),
                MenuItem::action("Quit", QuitApp),
            ]),
            Menu::new("Edit").items([
                MenuItem::action("Copy as File", CopyImage),
                MenuItem::action("Select All", SelectAll),
                MenuItem::action("Clear Selection", ClearSelection),
                MenuItem::separator(),
                MenuItem::action("Export Selected…", ExportSelected),
                MenuItem::action("Export All…", ExportAll),
            ]),
        ]);

        let win_task = cx.open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from(APP_NAME)),
                    appears_transparent: false,
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1280.), px(880.)),
                    cx,
                ))),
                // Wayland app_id: must match the .desktop filename/StartupWMClass
                // for the compositor to resolve our icon instead of the generic one.
                app_id: Some(PKG.into()),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| PhotoAlbum::new(window, cx)),
        );

        cx.spawn(async move |cx| -> anyhow::Result<()> {
            let win: WindowHandle<PhotoAlbum> = win_task.await?;
            // Focus the root view so key bindings reach the app.
            win.update(cx, |album, window, cx| window.focus(&album.focus, cx))
                .ok();
            Ok(())
        })
        .detach();
    });
}

impl PhotoAlbum {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let slots = save::discover_slots();
        let mut album = PhotoAlbum {
            slots,
            loaded_path: None,
            photos: Vec::new(),
            tab: Tab::All,
            selected: HashSet::new(),
            anchor: None,
            status: "No save loaded — use Open Save…".into(),
            scroll: ScrollHandle::default(),
            focus: cx.focus_handle(),
        };
        if let Some(first) = album.slots.first().cloned() {
            album.begin_load(first, window, cx);
        }
        album
    }

    // === state helpers ===

    fn indices(&self) -> Vec<usize> {
        match self.tab {
            Tab::All => (0..self.photos.len()).collect(),
            Tab::Sights => self
                .photos
                .iter()
                .enumerate()
                .filter(|(_, p)| !p.category.is_empty())
                .map(|(i, _)| i)
                .collect(),
            Tab::Favourites => self
                .photos
                .iter()
                .enumerate()
                .filter(|(_, p)| p.favourite)
                .map(|(i, _)| i)
                .collect(),
        }
    }

    fn sight_groups(&self) -> Vec<(String, Vec<usize>)> {
        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        for i in self.indices() {
            let cat = &self.photos[i].category;
            match groups.iter_mut().find(|(c, _)| c == cat) {
                Some(g) => g.1.push(i),
                None => groups.push((cat.clone(), vec![i])),
            }
        }
        groups
    }

    fn set_status<S: Into<SharedString>>(&mut self, s: S, cx: &mut Context<Self>) {
        self.status = s.into();
        cx.notify();
    }

    /// Shift-click: add every visible tile between the anchor (last plain or
    /// ctrl click, else the first visible tile) and `ix`, inclusive —
    /// works in both directions.
    fn select_range(&mut self, ix: usize) {
        let order = self.indices();
        let Some(pos) = order.iter().position(|&i| i == ix) else {
            return;
        };
        let start = self
            .anchor
            .and_then(|a| order.iter().position(|&i| i == a))
            .unwrap_or(0);
        self.selected
            .extend(order[start.min(pos)..=start.max(pos)].iter().copied());
    }

    fn selected_paths(&self, ix: usize) -> Arc<Vec<PathBuf>> {
        if self.selected.len() > 1 && self.selected.contains(&ix) {
            let mut v: Vec<PathBuf> = self
                .selected
                .iter()
                .map(|i| self.photos[*i].image_path.clone())
                .collect();
            v.sort();
            Arc::new(v)
        } else {
            Arc::new(vec![self.photos[ix].image_path.clone()])
        }
    }

    // === load ===

    fn begin_load(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.loaded_path = Some(path.clone());
        self.selected.clear();
        self.anchor = None;
        self.scroll = ScrollHandle::default();
        self.set_status(
            format!(
                "Loading {}…",
                path.file_name().unwrap_or_default().to_string_lossy()
            ),
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { save::load(&path) })
                .await;
            this.update(cx, |album, cx| {
                album.apply_load(res);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn apply_load(&mut self, res: Result<Vec<Photo>>) {
        match res {
            Ok(photos) => {
                let sights = photos.iter().filter(|p| !p.category.is_empty()).count();
                let favs = photos.iter().filter(|p| p.favourite).count();
                self.photos = photos;
                self.status = format!(
                    "{} — {} photos · {sights} sights · {favs} favourites",
                    self.loaded_path
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    self.photos.len()
                )
                .into();
            }
            Err(e) => self.status = format!("Load failed: {e}").into(),
        }
    }

    // === actions ===

    fn begin_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_status("Pick a .sav file…", cx);
        cx.spawn_in(window, async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let mut dialog = rfd::FileDialog::new()
                        .set_title("Open Sombras save")
                        .add_filter("Sombras save", &["sav"]);
                    if let Some(dir) = save::save_dir() {
                        dialog = dialog.set_directory(dir);
                    }
                    dialog.pick_file()
                })
                .await;
            this.update_in(cx, |album, window, cx| match picked {
                Some(path) => album.begin_load(path, window, cx),
                None => album.set_status("Nothing opened", cx),
            })
            .ok();
        })
        .detach();
    }

    fn photo_label(&self, ix: usize) -> String {
        let name: &str = &self.photos[ix].name;
        if name.is_empty() {
            format!("#{ix:03}")
        } else {
            name.to_string()
        }
    }

    fn on_copy(&mut self, cx: &mut Context<Self>) {
        match self.selected.len() {
            0 => self.set_status("Select a photo first (click a thumbnail)", cx),
            1 => {
                let ix = *self.selected.iter().next().unwrap();
                let path = self.photos[ix].image_path.clone();
                match clipboard::copy_files(cx, &[&path]) {
                    Ok(()) => self.set_status(
                        format!("Copied “{}” as JPEG file", self.photo_label(ix)),
                        cx,
                    ),
                    Err(e) => self.set_status(format!("Copy failed: {e}"), cx),
                }
            }
            n => self.set_status(
                format!("Copy works with one photo selected, {n} selected"),
                cx,
            ),
        }
    }

    fn on_open(&mut self, cx: &mut Context<Self>) {
        match self.selected.len() {
            0 => self.set_status("Select a photo first (click a thumbnail)", cx),
            1 => {
                let ix = *self.selected.iter().next().unwrap();
                clipboard::open_file(cx, &self.photos[ix].image_path);
                self.set_status(format!("Opened “{}”", self.photo_label(ix)), cx);
            }
            n => {
                for &ix in &self.selected {
                    let path = self.photos[ix].image_path.clone();
                    clipboard::open_file(cx, &path);
                }
                self.set_status(format!("Opened {n} photos"), cx);
            }
        }
    }

    fn on_select_all(&mut self, cx: &mut Context<Self>) {
        self.selected = self.indices().into_iter().collect();
        cx.notify();
    }

    fn on_clear(&mut self, cx: &mut Context<Self>) {
        self.selected.clear();
        self.anchor = None;
        cx.notify();
    }

    fn on_next_tab(&mut self, cx: &mut Context<Self>) {
        self.tab = match self.tab {
            Tab::All => Tab::Sights,
            Tab::Sights => Tab::Favourites,
            Tab::Favourites => Tab::All,
        };
        self.selected.clear();
        self.anchor = None;
        cx.notify();
    }

    fn on_prev_tab(&mut self, cx: &mut Context<Self>) {
        self.tab = match self.tab {
            Tab::All => Tab::Favourites,
            Tab::Sights => Tab::All,
            Tab::Favourites => Tab::Sights,
        };
        self.selected.clear();
        self.anchor = None;
        cx.notify();
    }

    fn on_export_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut indices: Vec<usize> = self.selected.iter().copied().collect();
        indices.sort();
        let items: Vec<(String, Vec<u8>)> = indices
            .iter()
            .enumerate()
            .filter_map(|(n, i)| {
                self.photos.get(*i).map(|p| {
                    (
                        format!("{n:03}_{}.jpg", save::sanitize(&p.name)),
                        p.image.clone(),
                    )
                })
            })
            .collect();
        if items.is_empty() {
            self.set_status("Select photos to export first", cx);
            return;
        }
        let count = items.len();
        self.pick_folder_export(items, count, window, cx);
    }

    fn on_export_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items: Vec<(String, Vec<u8>)> = self
            .photos
            .iter()
            .enumerate()
            .map(|(i, p)| {
                (
                    format!("{i:03}_{}.jpg", save::sanitize(&p.name)),
                    p.image.clone(),
                )
            })
            .collect();
        if items.is_empty() {
            self.set_status("Nothing loaded to export", cx);
            return;
        }
        let n = items.len();
        self.pick_folder_export(items, n, window, cx);
    }

    fn pick_folder_export(
        &mut self,
        items: Vec<(String, Vec<u8>)>,
        n: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_status(format!("Pick a folder to export {n} photos…"), cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let Some(dir) = rfd::FileDialog::new()
                        .set_title("Export photos")
                        .pick_folder()
                    else {
                        return Ok((0, "Export cancelled".to_string()));
                    };
                    let mut done = 0;
                    let mut errors = 0;
                    for (name, bytes) in &items {
                        match fs::write(dir.join(name), bytes) {
                            Ok(()) => done += 1,
                            Err(e) => {
                                errors += 1;
                                log::error!("export {name}: {e}");
                            }
                        }
                    }
                    Ok::<_, std::io::Error>(if errors == 0 {
                        (done, format!("Exported {done} photos to {}", dir.display()))
                    } else {
                        (
                            done,
                            format!("Exported {done}, {errors} failed → {}", dir.display()),
                        )
                    })
                })
                .await;
            this.update(cx, |album, cx| {
                match result {
                    Ok((_, msg)) => album.status = msg.into(),
                    Err(e) => album.status = format!("Export failed: {e}").into(),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // === rendering ===

    fn button<E: Into<ElementId>, S: Into<SharedString>>(
        album: Entity<PhotoAlbum>,
        id: E,
        label: S,
        active: bool,
        enabled: bool,
        cx_handler: impl Fn(&mut PhotoAlbum, &ClickEvent, &mut Window, &mut Context<PhotoAlbum>)
        + 'static,
    ) -> gpui::AnyElement {
        let label: SharedString = label.into();
        div()
            .id(id)
            .flex()
            .items_center()
            .px_3()
            .h(px(28.))
            .rounded(px(6.))
            .when(active, |d| d.bg(rgb(PANEL_ACTIVE)))
            .when(!active && enabled, |d| d.hover(|d| d.bg(rgb(BORDER))))
            .when(enabled, |d| d.child(label.clone()))
            .when(!enabled, |d| {
                d.child(div().text_color(rgb(MUTED)).child(label).opacity(0.4))
            })
            .when(enabled, move |d| {
                d.on_click(move |e: &ClickEvent, window: &mut Window, app: &mut App| {
                    album.update(app, |a, cx| cx_handler(a, e, window, cx));
                })
            })
            .into_any_element()
    }

    fn tile(&self, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let photo = &self.photos[ix];
        let selected = self.selected.contains(&ix);
        let drag_paths = self.selected_paths(ix);
        let badge_count = drag_paths.len();
        let me = cx.entity();

        div()
            .id(("tile", ix))
            .flex()
            .flex_col()
            .gap_1()
            .w(px(TILE_W))
            .child(
                div()
                    .id(("thumb", ix))
                    .cursor_pointer()
                    .w(px(TILE_W))
                    .h(px(TILE_H))
                    .overflow_hidden()
                    .rounded(px(6.))
                    .bg(rgb(0x0C0D10))
                    .border_1()
                    .border_color(if selected { rgb(ACCENT) } else { rgb(BORDER) })
                    .when(selected, |d| d.border_2())
                    .child(
                        img(photo.thumb_path.clone())
                            .w_full()
                            .h_full()
                            .object_fit(ObjectFit::Cover),
                    )
                    .on_click(cx.listener(move |album, e: &ClickEvent, _w, cx| {
                        let m = e.modifiers();
                        let double = matches!(e, ClickEvent::Mouse(mc) if mc.up.click_count >= 2);
                        if double && !m.shift && !m.control && !m.platform {
                            // Double-click opens the clicked photo, selection kept.
                            if !album.selected.contains(&ix) {
                                album.selected.clear();
                                album.selected.insert(ix);
                                album.anchor = Some(ix);
                            }
                            clipboard::open_file(cx, &album.photos[ix].image_path);
                            album.set_status(format!("Opened “{}”", album.photo_label(ix)), cx);
                            return;
                        }
                        let multi = m.secondary(cx) || m.control || m.platform;
                        if m.shift {
                            album.select_range(ix);
                        } else if multi {
                            if !album.selected.insert(ix) {
                                album.selected.remove(&ix);
                            }
                            album.anchor = Some(ix);
                        } else if album.selected.contains(&ix) {
                            // Plain click on a selected tile deselects it.
                            album.selected.remove(&ix);
                            if album.anchor == Some(ix) {
                                album.anchor = None;
                            }
                        } else {
                            album.selected.clear();
                            album.selected.insert(ix);
                            album.anchor = Some(ix);
                        }
                        cx.notify();
                    }))
                    .on_drag(drag_paths.clone(), move |_v, _p, _w, app| {
                        // Dragging an unselected tile selects it (drag starts with it).
                        me.update(app, |album, cx| {
                            if !album.selected.contains(&ix) {
                                album.selected.clear();
                                album.selected.insert(ix);
                                album.anchor = Some(ix);
                                cx.notify();
                            }
                        });
                        // gpui's Windows backend never starts an external drag,
                        // so hand the files to OLE ourselves. Release gpui's
                        // mouse capture first: without it OLE's loop starves.
                        #[cfg(windows)]
                        {
                            crate::clipboard::release_mouse_capture();
                            crate::clipboard::start_drag(&drag_paths);
                        }
                        app.new(|_| DragBadge(badge_count))
                    })
                    .external_drag_payload(move |paths: &Arc<Vec<PathBuf>>, _w, _cx| {
                        Some(ExternalDragPayload::Files(FileDragPaths::new(
                            paths.iter().map(|p| (p.clone(), false)),
                        )))
                    })
                    .tooltip(|_, app| app.new(|_| TileTip).into()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(if selected { rgb(ACCENT) } else { rgb(FG) })
                    .truncate()
                    .child(photo.name.clone())
                    .when(photo.favourite, |d| d.child("♥"))
                    .when(!photo.name.is_empty(), |d| d.child("👁"))
                    .when(photo.ghost, |d| d.child("👻")),
            )
            .into_any_element()
    }
}

impl Render for PhotoAlbum {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let loaded = self.loaded_path.is_some();
        let n_selected = self.selected.len();
        let n_total = self.photos.len();

        let body = match self.tab {
            Tab::All | Tab::Favourites => div()
                .flex()
                .flex_wrap()
                .gap_3()
                .children(self.indices().into_iter().map(|i| self.tile(i, cx)))
                .into_any_element(),
            Tab::Sights => div()
                .flex()
                .flex_col()
                .gap_4()
                .children(self.sight_groups().into_iter().map(|(cat, idxs)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(ACCENT))
                                .child(cat),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_3()
                                .children(idxs.into_iter().map(|i| self.tile(i, cx))),
                        )
                }))
                .into_any_element(),
        };

        let me = cx.entity();
        let active_path = self.loaded_path.clone();
        let slot_btns = self
            .slots
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let path = path.clone();
                Self::button(
                    me.clone(),
                    ("slot", i),
                    name,
                    active_path.as_deref() == Some(path.as_path()),
                    true,
                    move |album, _: &ClickEvent, window, cx| {
                        album.begin_load(path.clone(), window, cx);
                    },
                )
            })
            .collect::<Vec<_>>();
        div()
            .bg(rgb(BG))
            .text_color(rgb(FG))
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .on_action(cx.listener(|m, _: &CopyImage, _w, cx| m.on_copy(cx)))
            .on_action(cx.listener(|m, _: &OpenPhoto, _w, cx| m.on_open(cx)))
            .on_action(cx.listener(|m, _: &OpenSave, w, cx| m.begin_open(w, cx)))
            .on_action(cx.listener(|m, _: &SelectAll, _w, cx| m.on_select_all(cx)))
            .on_action(cx.listener(|m, _: &ClearSelection, _w, cx| m.on_clear(cx)))
            .on_action(cx.listener(|m, _: &ExportSelected, w, cx| m.on_export_selected(w, cx)))
            .on_action(cx.listener(|m, _: &ExportAll, w, cx| m.on_export_all(w, cx)))
            .on_action(cx.listener(|m, _: &NextTab, _w, cx| m.on_next_tab(cx)))
            .on_action(cx.listener(|m, _: &PrevTab, _w, cx| m.on_prev_tab(cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(44.))
                    .bg(rgb(PANEL))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(ACCENT))
                            .child("SOMBRAS: negative frames"),
                    )
                    .child(div().text_sm().text_color(rgb(MUTED)).child("Photo Album"))
                    .child(div().w_6())
                    .children(slot_btns)
                    .child(Self::button(
                        me.clone(),
                        "open",
                        "Open .sav…",
                        false,
                        true,
                        |album, _: &ClickEvent, window, cx| album.begin_open(window, cx),
                    ))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .when(n_total > 0, |d| d.child(format!("{n_total} photos"))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_3()
                    .h(px(36.))
                    .bg(rgb(PANEL))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .children(
                        [
                            (Tab::All, "all"),
                            (Tab::Sights, "sights"),
                            (Tab::Favourites, "fav"),
                        ]
                        .map(|(tab, id)| {
                            Self::button(
                                me.clone(),
                                id,
                                tab.label(),
                                self.tab == tab,
                                loaded,
                                move |album, _: &ClickEvent, _w, cx| {
                                    album.tab = tab;
                                    album.selected.clear();
                                    album.anchor = None;
                                    cx.notify();
                                },
                            )
                        }),
                    )
                    .child(div().flex_1())
                    .children(
                        [
                            ("selall", "Select all", loaded),
                            ("clear", "Clear", n_selected > 0),
                        ]
                        .map(|(id, label, enabled)| {
                            Self::button(
                                me.clone(),
                                id,
                                label,
                                false,
                                enabled,
                                move |album, _: &ClickEvent, _w, cx| {
                                    if id == "selall" {
                                        album.selected = album.indices().into_iter().collect();
                                    } else {
                                        album.selected.clear();
                                        album.anchor = None;
                                    }
                                    cx.notify();
                                },
                            )
                        }),
                    )
                    .child(div().w_3())
                    .children(
                        [
                            ("copy", "Copy"),
                            ("open_img", "Open"),
                            ("exp_sel", "Export selected…"),
                            ("exp_all", "Export all…"),
                        ]
                        .map(|(id, label)| {
                            let enabled = match id {
                                "copy" => n_selected == 1,
                                "open_img" => n_selected > 0,
                                "exp_sel" => n_selected > 0,
                                _ => n_total > 0,
                            };
                            Self::button(
                                me.clone(),
                                id,
                                label,
                                false,
                                enabled,
                                move |album, _: &ClickEvent, window, cx| match id {
                                    "copy" => album.on_copy(cx),
                                    "open_img" => album.on_open(cx),
                                    "exp_sel" => album.on_export_selected(window, cx),
                                    _ => album.on_export_all(window, cx),
                                },
                            )
                        }),
                    ),
            )
            .child(
                div()
                    .id("scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .p_3()
                    .child(body)
                    .with_scrollbar("photos-sb", &self.scroll)
                    .flex_1()
                    .scrollbar_theme(ScrollbarTheme::always_visible())
                    .scrollbar_layout(ScrollbarLayout::Reserved)
                    .scrollbar_w(8., 10.)
                    .track_click(TrackClickBehavior::Page),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .px_3()
                    .h(px(28.))
                    .bg(rgb(PANEL))
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(self.status.clone())
                    .child(div().flex_1())
                    .when(n_selected > 0, |d| {
                        d.child(
                            div()
                                .mr_3()
                                .opacity(0.6)
                                .child("Ctrl: multi · Shift: range"),
                        )
                    })
                    .child(format!("{n_selected} selected"))
                    .child(div().ml_2().child(concat!("v", env!("CARGO_PKG_VERSION")))),
            )
    }
}

struct DragBadge(usize);

impl Render for DragBadge {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .rounded(px(8.))
            .bg(rgb(ACCENT))
            .text_color(rgb(0x101010))
            .px_3()
            .py_2()
            .font_weight(FontWeight::BOLD)
            .child(format!(
                "{} photo{}",
                self.0,
                if self.0 == 1 { "" } else { "s" }
            ))
    }
}

struct TileTip;

impl Render for TileTip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .rounded(px(6.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .text_color(rgb(FG))
            .text_xs()
            .px_3()
            .py_2()
            .child("Double-click opens · Ctrl+C copies · Drag & Drop")
    }
}

// === platform helpers ===

/// Wayland needs a .desktop entry (with icon) for proper window grouping/icon.
#[cfg(target_os = "linux")]
fn install_desktop_entry() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    let bd = xdg::BaseDirectories::new();
    if let Ok(p) = bd.place_data_file(
        Path::new("icons/hicolor/256x256/apps").join(PathBuf::from(format!("{PKG}.png"))),
    ) {
        let _ = std::fs::write(p, include_bytes!("../assets/icon.png"));
    }
    let Ok(p) =
        bd.place_data_file(Path::new("applications").join(PathBuf::from(format!("{PKG}.desktop"))))
    else {
        return;
    };
    let Ok(mut f) = std::fs::File::create(&p) else {
        return;
    };
    let exe = std::env::current_exe()
        .map(|e| e.display().to_string())
        .unwrap_or_else(|_| PKG.into());
    let _ = write!(
        f,
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name={APP_NAME}\n\
         Comment={DESC}\n\
         Exec={exe}\n\
         Icon={PKG}\n\
         Terminal=false\n\
         Categories=Utility;Viewer;\n\
         StartupWMClass={PKG}\n"
    );
    if let Ok(m) = f.metadata() {
        let mut perms = m.permissions();
        perms.set_mode(perms.mode() | 0o111);
        let _ = f.set_permissions(perms);
    }
}

#[cfg(not(target_os = "linux"))]
fn install_desktop_entry() {}

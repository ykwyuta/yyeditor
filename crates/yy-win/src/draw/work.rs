use super::*;
pub const CLOSE_SAVED: u32 = WM_APP + 91;
pub const ERROR_READY: u32 = WM_APP + 92;
pub struct Frame {
    pub camera: interaction::Camera,
    pub pixels: Vec<u8>,
    pub size: (u32, u32),
    pub preview: bool,
    pub sprite: Option<Sprite>,
    /// 動かしている図形と、それにつれて動く線。
    pub preview_ids: std::collections::HashSet<Id>,
}
pub struct Sprite {
    pub pixels: Vec<u8>,
    pub size: (u32, u32),
    pub bounds: Rect,
}
pub fn draw_frame(
    renderer: &Renderer,
    mut doc: Document,
    options: Export,
    scale: f64,
    moving: Option<Vec<Id>>,
    control: yy_draw::jobs::Control,
) -> std::result::Result<Frame, String> {
    control.checkpoint(5, "描画・経路計算中")?;
    let preview = moving.is_some();
    let camera = interaction::Camera {
        origin: Point::new(options.bounds.x, options.bounds.y),
        scale,
    };
    let preview_ids = moving
        .as_ref()
        .map(|ids| doc.touched(ids))
        .unwrap_or_default();
    let sprite = if let Some(ids) = moving {
        let mut fragment = doc.fragment(&ids);
        fragment.connectors.clear();
        // 折りたたんだ容器の外へ出る線も、容器と一緒に描き直す
        doc.nodes.retain(|n| !preview_ids.contains(&n.id));
        doc.connectors.retain(|c| !preview_ids.contains(&c.id));
        if fragment.nodes.is_empty() {
            None
        } else {
            let bounds = fragment.bounds();
            let sprite_scale = scale.min(2048. / bounds.w).min(2048. / bounds.h);
            let image = renderer.raster(
                &fragment,
                &Export {
                    bounds,
                    background: None,
                    grid: false,
                    text: false,
                    selected: ids,
                },
                sprite_scale,
            )?;
            let size = (image.width(), image.height());
            let mut pixels = image.take();
            for p in pixels.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            Some(Sprite {
                pixels,
                size,
                bounds,
            })
        }
    } else {
        None
    };
    control.checkpoint(40, "背景を描画中")?;
    let bitmap = renderer.raster(
        &doc,
        &Export {
            selected: if preview {
                vec![]
            } else {
                options.selected.clone()
            },
            ..options
        },
        scale,
    )?;
    control.checkpoint(95, "描画を反映")?;
    let size = (bitmap.width(), bitmap.height());
    let mut pixels = bitmap.take();
    for p in pixels.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    Ok(Frame {
        camera,
        pixels,
        size,
        preview,
        sprite,
        preview_ids,
    })
}
pub enum Outcome {
    Saved {
        uid: u64,
        path: PathBuf,
        snapshot: Document,
    },
    Opened {
        path: PathBuf,
        doc: Document,
        /// draw.io 形式から変換した文書か（元のファイルには保存しない）。
        converted: bool,
        focus: Option<Id>,
    },
    Exported,
    Imported {
        bundle: Box<Document>,
        library: Box<Document>,
        uid: u64,
    },
    LibrarySaved(Document),
    Image {
        formats: Vec<(u32, Vec<u8>)>,
    },
}
impl App {
    pub(super) fn begin_open(&mut self, path: PathBuf, focus: Option<(usize, Id)>) -> bool {
        if self.busy() {
            return false;
        }
        let renderer = self.renderer.clone();
        self.work = Some(yy_draw::jobs::Task::spawn(move |control| {
            control.checkpoint(5, "文書を読み込み中")?;
            let (mut doc, converted) = yy_draw::drawio_import::open(&path, &renderer, &control)?;
            if !converted {
                crate::draw_sheet::local_paths(&mut doc, &path)?;
            }
            if let Some((page, _)) = focus {
                doc.switch_page(page)?;
            }
            control.checkpoint(95, "文書を表示")?;
            Ok(Outcome::Opened {
                path,
                doc,
                converted,
                focus: focus.map(|(_, id)| id),
            })
        }));
        true
    }

    pub(super) fn begin_import(
        &mut self,
        load: impl FnOnce(&Renderer, &yy_draw::jobs::Control) -> std::result::Result<Document, String>
        + Send
        + 'static,
    ) {
        if self.busy() {
            return;
        }
        let renderer = self.renderer.clone();
        let mut library = self.library.clone();
        let uid = self.tabs[self.tab].uid;
        let path = features::library_path();
        self.work = Some(yy_draw::jobs::Task::spawn(move |c| {
            c.checkpoint(5, "素材を読み込み中")?;
            let bundle = load(&renderer, &c)?;
            c.checkpoint(60, "素材パックを検証中")?;
            yy_draw::library::install(&mut library, &bundle, true)?;
            let path = path?;
            std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
            format::save_control(&path, &library, &c)?;
            Ok(Outcome::Imported {
                bundle: Box::new(bundle),
                library: Box::new(library),
                uid,
            })
        }));
    }
    pub(super) fn busy(&self) -> bool {
        if self.work.is_some() {
            self.status("処理中です。取消または完了後に操作してください");
            true
        } else {
            false
        }
    }
    pub(super) fn begin_save(&mut self, path: PathBuf) -> bool {
        self.queue_save(path, false)
    }

    pub(super) fn queue_save(&mut self, path: PathBuf, create_new: bool) -> bool {
        if self.busy() {
            return false;
        }
        let snapshot = self.tabs[self.tab].doc.clone();
        let uid = self.tabs[self.tab].uid;
        self.work = Some(yy_draw::jobs::Task::spawn(move |control| {
            let stored = if crate::draw_sheet::has_links(&snapshot) {
                let mut doc = snapshot.clone();
                crate::draw_sheet::portable_paths(&mut doc, &path)?;
                Some(doc)
            } else {
                None
            };
            crate::mcp::write_destination(&path, create_new, |target| {
                format::save_control(target, stored.as_ref().unwrap_or(&snapshot), &control)
                    .map_err(std::io::Error::other)
            })
            .map_err(|e| e.to_string())?;
            Ok(Outcome::Saved {
                uid,
                path,
                snapshot,
            })
        }));
        self.status("保存中 — 取消メニューで取り消せます");
        true
    }
    pub(super) fn poll_work(&mut self) -> Option<u32> {
        if let Some((revision, task)) = &self.frame
            && let Some(result) = task.poll()
        {
            let revision = *revision;
            self.frame = None;
            // 形を変え続けるドラッグ中は、少し前の状態の画像でも同じ文書なら見せる
            // （次の画像はすぐ描き始める）
            let current = revision == self.revision
                || (self.live_edit() && self.frame_uid == self.tabs[self.tab].uid);
            match result {
                Ok(frame) if current && (revision == self.revision || !frame.preview) => {
                    self.pixels = frame.pixels;
                    self.image_camera = Some(frame.camera);
                    self.image_uid = self.tabs[self.tab].uid;
                    self.pending_connector = None;
                    self.pixsize = frame.size;
                    self.pixel_revision = revision;
                    self.preview_visible = frame.preview;
                    self.sprite = frame.sprite;
                    self.preview_ids = frame.preview_ids;
                    unsafe {
                        let _ = InvalidateRect(Some(self.hwnd), None, false);
                    }
                }
                Err(e) if revision == self.revision => self.status(&e),
                _ => {}
            }
        }
        if self.frame_ready() && self.frame.is_none() {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
        let task = self.work.as_ref()?;
        let Some(result) = task.poll() else {
            let (p, s) = task.control.status();
            self.status(&format!("{s} {p}% — 処理を取消で中止"));
            return None;
        };
        let result = if task.control.cancelled() {
            Err("処理を取り消しました".into())
        } else {
            result
        };
        self.work = None;
        let reply = self.mcp_reply.take();
        match result {
            Ok(Outcome::Saved {
                uid,
                path,
                mut snapshot,
            }) => {
                let mut close = false;
                let mut found = None;
                for (i, tab) in self.tabs.iter_mut().enumerate() {
                    if tab.uid == uid {
                        if tab.doc.active_page < snapshot.pages.len() {
                            let _ = snapshot.switch_page(tab.doc.active_page);
                        }
                        close = tab.doc == snapshot;
                        tab.saved = snapshot;
                        tab.path = Some(path);
                        tab.imported = None;
                        found = Some(i);
                        break;
                    }
                }
                self.refresh_tabs();
                self.status("保存しました");
                if let Some(reply) = &reply {
                    let _ = reply.send(Ok(mcp::state(self)));
                }
                if self.close_after.take() == Some(uid) && close {
                    if let Some(i) = found {
                        self.tab = i;
                    }
                    return Some(if self.closing_all {
                        WM_CLOSE
                    } else {
                        CLOSE_SAVED
                    });
                }
                self.closing_all = false;
            }
            Ok(Outcome::Opened {
                path,
                doc,
                converted,
                focus,
            }) => {
                if self.tabs.len() == 1
                    && self.tabs[0].path.is_none()
                    && !self.tabs[0].dirty()
                    && self.tabs[0].doc.pages.len() == 1
                    && self.tabs[0].doc.nodes.is_empty()
                    && self.tabs[0].doc.connectors.is_empty()
                {
                    self.tabs.clear();
                }
                // draw.io 形式は書き戻せないので、保存先のない文書にする
                self.tabs.push(if converted {
                    let mut tab = Tab::new(doc, None);
                    tab.imported = Some(path);
                    tab
                } else {
                    Tab::new(doc, Some(path))
                });
                self.tab = self.tabs.len() - 1;
                if let Some(id) = focus {
                    let (_, _, w, h) = self.viewport();
                    let dpi = self.dpi;
                    let tab = self.current();
                    let bounds = if let Some(node) = tab.doc.node(id) {
                        let bounds = node.rect.expand(48.);
                        tab.selected = vec![id];
                        bounds
                    } else {
                        tab.doc.bounds()
                    };
                    tab.zoom =
                        ((w as f64 / bounds.w).min(h as f64 / bounds.h) / dpi).clamp(0.1, 2.);
                    tab.origin = Point::new(bounds.x, bounds.y);
                }
                self.properties();
                self.rebuild_palette();
                self.refresh_tabs();
                self.invalidate();
                if converted {
                    self.status(
                        "draw.io 形式を読み込みました（保存は .yyd の別ファイルになります）",
                    );
                }
                if let Some(reply) = &reply {
                    let _ = reply.send(Ok(mcp::state(self)));
                }
            }
            Ok(Outcome::Imported {
                bundle,
                library,
                uid,
            }) => {
                self.library = *library;
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.uid == uid) {
                    let before = tab.doc.clone();
                    if let Err(e) = yy_draw::library::install(&mut tab.doc, &bundle, true) {
                        self.pending_error = Some(e);
                        return Some(ERROR_READY);
                    }
                    tab.history.commit(before, &tab.doc);
                }
                self.rebuild_palette();
                self.refresh_tabs();
                self.invalidate();
                self.status("素材パックを追加しました");
            }
            Ok(Outcome::Image { formats }) => {
                if !crate::clipboard::set_formats(self.hwnd, &formats) {
                    self.pending_error = Some("クリップボードへ書き込めませんでした".into());
                    return Some(ERROR_READY);
                }
                self.status("画像をコピーしました");
            }
            Ok(Outcome::Exported) => self.status("エクスポートしました"),
            Ok(Outcome::LibrarySaved(library)) => {
                self.library = library;
                self.rebuild_palette();
                self.status("素材パックを保存しました");
            }
            Err(e) => {
                self.close_after = None;
                self.closing_all = false;
                if let Some(reply) = reply {
                    self.status(&format!("MCP: {e}"));
                    let _ = reply.send(Err(e));
                } else if e.contains("取り消") {
                    self.status(&e);
                } else {
                    self.pending_error = Some(e);
                    return Some(ERROR_READY);
                }
            }
        }
        None
    }
}

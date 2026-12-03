//! What the window knows, and the changes to it.
//!
//! The same fields and the same rules as cie-gui's `state.rs`, minus the
//! `Message` enum: in immediate mode the view mutates the state directly, and
//! the methods here are what a message arm used to be.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use anyhow::Result;
use cie_firma::StampImage;
use cie_firma::keyring::{self, CardSecret};
use cie_lib::{PcscContext, Presence, Watch};
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use rust_i18n::t;

use crate::preview::{Document, move_stamp};
use crate::settings::{self, Settings};
use crate::snap::Drag;
use crate::theme::Mode;

/// Where the stamp is proposed: bottom right, the same place `cie sign-pdf`
/// uses from the command line.
pub const DEFAULT_STAMP: [f32; 4] = [0.56, 0.87, 0.95, 0.96];

/// `1.0` fits the page to the window; the rest are the steps a press moves
/// between, so the zoom never lands on an odd number.
const ZOOM_STOPS: [f32; 8] = [1.0, 1.25, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0];

/// Width the page is rasterised at when zoom is `1.0`: above a typical window,
/// so resizing it never asks hayro for a new bitmap.
const BASE_RENDER_PX: f32 = 1600.0;

/// Past this the GPU scales the bitmap instead: hayro is synchronous and runs
/// on the window thread.
const MAX_RENDER_PX: f32 = 2600.0;

/// How often the reader watch checks that PC/SC is still alive, and how long
/// it waits before building a new context once it is not.
const PATIENCE: Duration = Duration::from_secs(1);
const RETRY: Duration = Duration::from_secs(2);

fn next_zoom(current: f32, direction: i32) -> f32 {
    let here = ZOOM_STOPS
        .iter()
        .position(|z| (z - current).abs() < 0.01)
        .unwrap_or(0) as i32;
    let next = (here + direction).clamp(0, ZOOM_STOPS.len() as i32 - 1);
    ZOOM_STOPS[next as usize]
}

/// ponytail: copied from cie-gui's `job.rs`, which cannot be included because
/// its watch is an iced stream. Moves to a shared module with the signing
/// thread in phase 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pades,
    P7m,
    Detached,
}

/// The path proposed for the signed file. Same suffixes as the CLI.
fn default_output(source: &Path, kind: Kind) -> PathBuf {
    let append = |ext: &str| {
        let mut name = source.file_name().unwrap_or_default().to_os_string();
        name.push(".");
        name.push(ext);
        source.with_file_name(name)
    };
    match kind {
        Kind::Pades => {
            let stem = source
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "documento".to_string());
            source.with_file_name(format!("{stem}-firmato.pdf"))
        }
        Kind::P7m => append("p7m"),
        Kind::Detached => append("sig"),
    }
}

/// The handwritten signature: the bytes for the card, the texture for the
/// preview.
pub struct Signature {
    pub image: StampImage,
    pub texture: TextureHandle,
}

impl Signature {
    fn load(ctx: &egui::Context, path: &Path) -> Result<Self> {
        let image = StampImage::read(path)?;
        let pixels = image::load_from_memory(&image.data)?.to_rgba8();
        let pixels = ColorImage::from_rgba_unmultiplied(
            [pixels.width() as usize, pixels.height() as usize],
            &pixels,
        );
        let texture = ctx.load_texture("firma", pixels, TextureOptions::LINEAR);
        Ok(Self { image, texture })
    }
}

/// The card on the reader, as far as we know. See cie-gui's `Card`.
#[derive(Debug, Default)]
pub struct Card {
    pub presence: Presence,
    pub id: Option<String>,
    pub stored: Option<CardSecret>,
    pub asked: bool,
}

impl Card {
    /// `Unknown` counts as here: refusing to sign because nobody could check
    /// would be worse than an attempt that fails with a reason.
    pub fn here(&self) -> bool {
        !matches!(self.presence, Presence::NoReader | Presence::Empty)
    }
}

pub struct State {
    // Document
    pub path: Option<PathBuf>,
    pub bytes: Option<Arc<Vec<u8>>>,
    pub document: Option<Document>,
    pub open_error: Option<String>,

    // Options
    pub kind: Kind,
    pub page: usize,
    /// Fractions of the page image (`0..1`, y downwards).
    pub stamp: [f32; 4],
    pub placed: Vec<(usize, [f32; 4])>,
    pub reason: String,
    pub certify: Option<u8>,
    pub zoom: f32,
    /// The current page, rasterised, keyed by what it was rasterised for.
    pub page_image: Option<((usize, u32), TextureHandle)>,

    // Destination
    pub output: PathBuf,
    output_chosen: bool,

    pub card: Card,
    pub notice: Option<String>,
    pub mode: Mode,

    pub settings: Settings,
    pub signature: Option<Signature>,
    settings_path: Option<PathBuf>,

    /// The box being dragged, unlatched. See `snap::Drag`.
    pub drag: Option<Drag>,
    /// The lines the box is sitting on while it is held.
    pub guides: (Vec<f32>, Vec<f32>),

    ctx: egui::Context,
    presence: Receiver<Presence>,
    identifying: Option<Receiver<Option<String>>>,
}

impl State {
    pub fn new(ctx: &egui::Context) -> Self {
        let settings_path = settings::path();
        let settings = settings_path
            .as_deref()
            .map(Settings::load)
            .unwrap_or_default();

        let mut state = Self {
            path: None,
            bytes: None,
            document: None,
            open_error: None,
            kind: Kind::Pades,
            page: 0,
            stamp: DEFAULT_STAMP,
            placed: Vec::new(),
            reason: String::new(),
            certify: None,
            zoom: 1.0,
            page_image: None,
            output: PathBuf::new(),
            output_chosen: false,
            card: Card::default(),
            notice: None,
            mode: settings.theme,
            settings,
            signature: None,
            settings_path,
            drag: None,
            guides: (Vec::new(), Vec::new()),
            ctx: ctx.clone(),
            presence: watch(ctx.clone()),
            identifying: None,
        };
        state.load_signature();
        state
    }

    pub fn looking(&self) -> bool {
        self.identifying.is_some()
    }

    pub fn can_look(&self) -> bool {
        self.identifying.is_none()
    }

    /// A document and a card are enough to press Firma: the PIN comes after.
    pub fn can_sign(&self) -> bool {
        self.bytes.is_some() && self.identifying.is_none() && self.card.here()
    }

    pub fn shows_preview(&self) -> bool {
        self.kind == Kind::Pades && self.document.is_some()
    }

    pub fn page_count(&self) -> usize {
        self.document.as_ref().map_or(0, Document::page_count)
    }

    pub fn choose_document(&mut self) {
        if let Some(path) = rfd::FileDialog::new().pick_file() {
            self.open(path);
        }
    }

    pub fn choose_output(&mut self) {
        if self.path.is_none() {
            return;
        }
        let mut dialog = rfd::FileDialog::new();
        if let Some(dir) = self.output.parent() {
            dialog = dialog.set_directory(dir);
        }
        if let Some(name) = self.output.file_name() {
            dialog = dialog.set_file_name(name.to_string_lossy());
        }
        if let Some(path) = dialog.save_file() {
            self.output = path;
            self.output_chosen = true;
        }
    }

    pub fn open(&mut self, path: PathBuf) {
        self.open_error = None;
        self.document = None;
        self.page = 0;
        self.stamp = DEFAULT_STAMP;
        self.zoom = 1.0;
        self.output_chosen = false;
        self.page_image = None;

        match std::fs::read(&path) {
            Ok(bytes) => {
                let bytes = Arc::new(bytes);
                if bytes.starts_with(b"%PDF-") {
                    match Document::open(&bytes) {
                        Ok(d) => self.document = Some(d),
                        Err(e) => self.open_error = Some(format!("{e:#}")),
                    }
                }
                // Not a PDF, or one hayro cannot open: still signable, just
                // not as PAdES.
                if self.document.is_none() && self.kind == Kind::Pades {
                    self.kind = Kind::P7m;
                }
                self.bytes = Some(bytes);
                self.path = Some(path);
            }
            Err(e) => {
                self.bytes = None;
                self.path = None;
                self.open_error =
                    Some(t!("document.read_failed", error = e.to_string()).to_string());
            }
        }
        self.propose_stamp();
        self.refresh_output();
    }

    pub fn set_kind(&mut self, kind: Kind) {
        self.kind = kind;
        self.output_chosen = false;
        self.refresh_output();
    }

    /// Pages in one document need not be the same size, and the box is a real
    /// measurement: the same fraction of another sheet is another stamp.
    pub fn turn(&mut self, forward: bool) {
        self.page = if forward {
            (self.page + 1).min(self.page_count().saturating_sub(1))
        } else {
            self.page.saturating_sub(1)
        };
        self.fit_stamp();
    }

    /// `None` puts the page back to fitting the window.
    pub fn zoom_by(&mut self, direction: Option<i32>) {
        self.zoom = direction.map_or(1.0, |d| next_zoom(self.zoom, d));
    }

    /// Width the current page is rasterised at for this zoom.
    pub fn render_width(&self) -> u32 {
        (BASE_RENDER_PX * self.zoom).min(MAX_RENDER_PX) as u32
    }

    /// Dragging the box over the page is another way of saying how big it is,
    /// so what it measures goes back to the template.
    pub fn stamp_changed(&mut self, stamp: [f32; 4]) {
        self.set_stamp(self.page, stamp);
    }

    fn set_stamp(&mut self, page: usize, stamp: [f32; 4]) {
        // The board's raster cache is keyed by page and zoom.
        self.page = page;
        self.stamp = stamp;
        if let Some(size) = self.stamp_size_pt() {
            self.settings.active_mut().set_size_pt(size);
        }
    }

    pub fn add_stamp(&mut self) {
        if self.document.is_none() {
            return;
        }
        self.placed.push((self.page, self.stamp));
        let [_, top, _, bottom] = self.stamp;
        let offset = bottom - top + 0.02;
        let dy = if top >= offset { -offset } else { offset };
        self.stamp = move_stamp(self.stamp, 0.0, dy);
    }

    pub fn pick_stamp(&mut self, index: usize) {
        if let Some(placed) = self.placed.get_mut(index) {
            let (page, stamp) = std::mem::replace(placed, (self.page, self.stamp));
            self.set_stamp(page, stamp);
        }
    }

    pub fn remove_stamp(&mut self) {
        if let Some((page, stamp)) = self.placed.pop() {
            self.set_stamp(page, stamp);
        }
    }

    pub fn choose_template(&mut self, index: usize) {
        self.settings.active = index.min(self.settings.templates.len() - 1);
        self.load_signature();
        self.fit_stamp();
        self.save_settings();
    }

    pub fn set_snapping(&mut self, on: bool) {
        self.settings.snapping = on;
        self.save_settings();
    }

    fn refresh_output(&mut self) {
        if self.output_chosen {
            return;
        }
        if let Some(p) = &self.path {
            self.output = default_output(p, self.kind);
        }
    }

    fn stamp_size_pt(&self) -> Option<(f32, f32)> {
        let doc = self.document.as_ref()?;
        let [x0, y0, x1, y1] = self.stamp;
        let (page_w, page_h) = doc.display_size(self.page);
        let (width, height) = ((x1 - x0) * page_w, (y1 - y0) * page_h);
        (width > 0.0 && height > 0.0).then_some((width, height))
    }

    /// The template's box as a fraction of the page now showing, capped at the
    /// whole sheet.
    fn box_share(&self) -> Option<(f32, f32)> {
        let doc = self.document.as_ref()?;
        let (page_w, page_h) = doc.display_size(self.page);
        let (width, height) = self.settings.active().size_pt();
        (page_w > 0.0 && page_h > 0.0)
            .then(|| ((width / page_w).min(1.0), (height / page_h).min(1.0)))
    }

    /// Back to the template's size, keeping the top left corner where it is.
    fn fit_stamp(&mut self) {
        let Some((width, height)) = self.box_share() else {
            return;
        };
        let [x0, y0, ..] = self.stamp;
        let x0 = x0.clamp(0.0, (1.0 - width).max(0.0));
        let y0 = y0.clamp(0.0, (1.0 - height).max(0.0));
        self.stamp = [x0, y0, (x0 + width).min(1.0), (y0 + height).min(1.0)];
    }

    /// Bottom right at the template's size, anchored on the far corner so a
    /// taller box grows away from the margin rather than off the sheet.
    pub fn propose_stamp(&mut self) {
        self.placed.clear();
        self.stamp = DEFAULT_STAMP;
        let Some((width, height)) = self.box_share() else {
            return;
        };
        let [.., x1, y1] = DEFAULT_STAMP;
        let x0 = (x1 - width).max(0.0);
        let y0 = (y1 - height).max(0.0);
        self.stamp = [x0, y0, (x0 + width).min(1.0), (y0 + height).min(1.0)];
    }

    /// A path that no longer resolves is said out loud: silently signing
    /// without the picture would be a signature that changed shape.
    fn load_signature(&mut self) {
        let Some(path) = self.settings.active().image.clone() else {
            self.signature = None;
            return;
        };
        match Signature::load(&self.ctx, &path) {
            Ok(signature) => self.signature = Some(signature),
            Err(e) => {
                self.signature = None;
                self.notice = Some(t!("signature.unusable", error = format!("{e:#}")).to_string());
            }
        }
    }

    /// A settings file that cannot be written must not stop anything.
    pub fn save_settings(&mut self) {
        let Some(path) = &self.settings_path else {
            return;
        };
        if let Err(e) = self.settings.save(path) {
            self.notice = Some(t!("settings.not_saved", error = format!("{e:#}")).to_string());
        }
    }

    /// Asks the reader again who is on it.
    pub fn look(&mut self) {
        if self.can_look() {
            self.identifying = Some(identify(self.ctx.clone()));
        }
    }

    /// Drains what the reader threads have said since the last frame.
    pub fn poll(&mut self) {
        while let Ok(presence) = self.presence.try_recv() {
            self.saw(presence);
        }

        let Some(Ok(id)) = self.identifying.as_ref().map(Receiver::try_recv) else {
            return;
        };
        // A card lifted while the look was out: the answer is about a card
        // that has left.
        let id = id.filter(|_| self.card.here());
        self.card.stored = id
            .as_deref()
            .and_then(keyring::read)
            .map(CardSecret::without_pin);
        self.card.id = id;
        self.card.asked = true;
        self.identifying = None;
    }

    /// Anything read off the old card stops being true the moment it leaves.
    fn saw(&mut self, presence: Presence) {
        if presence == self.card.presence {
            return;
        }
        self.card.presence = presence;
        self.card.asked = false;
        if presence == Presence::Card {
            self.look();
        } else {
            self.card.id = None;
            self.card.stored = None;
        }
    }

    /// What the stamp should say before the PIN; `None` draws placeholders.
    pub fn known_holder(&self) -> Option<cie_lib::DatiTitolare> {
        let stored = self.card.stored.as_ref()?;
        (stored.name.is_some() || stored.surname.is_some()).then(|| cie_lib::DatiTitolare {
            nome: stored.name.clone(),
            cognome: stored.surname.clone(),
            codice_fiscale: stored.tax_code.clone(),
            ..Default::default()
        })
    }
}

/// What the readers hold, pushed as it changes. Nothing here connects to the
/// card: a second connection would break a signature in progress.
fn watch(ctx: egui::Context) -> Receiver<Presence> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut last = None;
        let mut announce = |seen: Presence| {
            if last == Some(seen) {
                return Ok(());
            }
            last = Some(seen);
            let sent = tx.send(seen);
            ctx.request_repaint();
            sent
        };
        loop {
            // A context outlives the daemon that gave it and stays dead once
            // it does, so it is built again rather than mended.
            if let Ok(mut watch) = Watch::new() {
                while let Ok(seen) = watch.look(PATIENCE) {
                    if announce(seen).is_err() {
                        return;
                    }
                }
            }
            if announce(Presence::NoReader).is_err() {
                return;
            }
            std::thread::sleep(RETRY);
        }
    });
    rx
}

/// Which card is on the reader. Public files only, no PIN.
fn identify(ctx: egui::Context) -> Receiver<Option<String>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let id = PcscContext::new()
            .ok()
            .and_then(|pcsc| cie_firma::identify(&pcsc).ok());
        let _ = tx.send(id);
        ctx.request_repaint();
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL_PDF: &[u8] = include_bytes!("../../cie-firma/tests/fixtures/minimo.pdf");

    fn with_a_pdf() -> (State, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("documento.pdf");
        std::fs::write(&path, MINIMAL_PDF).unwrap();
        let mut state = State::new(&egui::Context::default());
        state.open(path);
        assert!(state.document.is_some(), "{:?}", state.open_error);
        (state, dir)
    }

    #[test]
    fn adding_a_stamp_keeps_the_old_box_and_moves_the_active_box() {
        let (mut state, _dir) = with_a_pdf();
        let stamp = [0.25, 0.5, 0.75, 0.75];
        state.stamp_changed(stamp);

        state.add_stamp();

        assert_eq!(state.placed, vec![(0, stamp)]);
        assert!(state.stamp[3] < stamp[1]);
        assert_eq!(state.stamp[3] - state.stamp[1], stamp[3] - stamp[1]);
    }

    #[test]
    fn picking_and_removing_a_stamp_restore_the_saved_boxes() {
        let (mut state, _dir) = with_a_pdf();
        let first = [0.25, 0.0, 0.75, 0.25];
        state.stamp_changed(first);
        state.add_stamp();
        let second = state.stamp;
        assert!(second[1] > first[3]);

        state.pick_stamp(0);
        assert_eq!(state.stamp, first);
        assert_eq!(state.placed, vec![(0, second)]);

        state.remove_stamp();
        assert_eq!(state.stamp, second);
        assert!(state.placed.is_empty());
    }

    #[test]
    fn opening_a_document_or_resetting_clears_placed_stamps() {
        let (mut state, dir) = with_a_pdf();
        state.add_stamp();
        state.propose_stamp();
        assert!(state.placed.is_empty());

        state.add_stamp();
        let path = dir.path().join("another.pdf");
        std::fs::write(&path, MINIMAL_PDF).unwrap();
        state.open(path);
        assert!(state.document.is_some());
        assert!(state.placed.is_empty());
    }

    #[test]
    fn zoom_walks_the_stops_and_stays_inside_them() {
        assert_eq!(next_zoom(1.0, 1), 1.25);
        assert_eq!(next_zoom(1.0, -1), 1.0);
        assert_eq!(next_zoom(8.0, 1), 8.0);
        assert_eq!(next_zoom(2.0, -1), 1.5);
    }

    #[test]
    fn the_proposed_names_are_the_cli_ones() {
        let f = Path::new("/tmp/contratto.pdf");
        assert_eq!(
            default_output(f, Kind::Pades),
            Path::new("/tmp/contratto-firmato.pdf")
        );
        assert_eq!(
            default_output(f, Kind::P7m),
            Path::new("/tmp/contratto.pdf.p7m")
        );
        assert_eq!(
            default_output(f, Kind::Detached),
            Path::new("/tmp/contratto.pdf.sig")
        );
    }
}

//! What the window knows, and the changes to it.
//!
//! The same fields and the same rules as cie-gui's `state.rs`, minus the
//! `Message` enum: in immediate mode the view mutates the state directly, and
//! the methods here are what a message arm used to be.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use anyhow::Result;
use cie_firma::keyring::{self, CardSecret};
use cie_firma::{Align, PadesOptions, Piece, Placed, StampImage, Template, Vertical};
use cie_lib::{PcscContext, Presence, Watch};
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use rust_i18n::t;

use crate::preview::{Document, move_stamp, to_pdf_rect};
use crate::settings::{self, Settings};
use crate::sign;
use crate::snap::Drag;
use crate::theme::{self, Mode};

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

const UNDO_DEPTH: usize = 64;

/// A run gives typing or dragging one undo step and one settings write.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edit {
    Name,
    Text,
    Size,
    Box(usize),
    Drag,
    Once,
}

fn written(size_mm: [f32; 2]) -> [String; 2] {
    // Omit an unnecessary decimal point so it needn't be edited out.
    size_mm.map(|mm| {
        if (mm - mm.round()).abs() < 0.05 {
            format!("{:.0}", mm.round())
        } else {
            format!("{mm:.1}")
        }
    })
}

fn next_zoom(current: f32, direction: i32) -> f32 {
    let here = ZOOM_STOPS
        .iter()
        .position(|z| (z - current).abs() < 0.01)
        .unwrap_or(0) as i32;
    let next = (here + direction).clamp(0, ZOOM_STOPS.len() as i32 - 1);
    ZOOM_STOPS[next as usize]
}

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

#[derive(Debug, Default)]
pub enum Phase {
    #[default]
    Idle,
    Pin {
        pin: String,
        remember: bool,
    },
    Running {
        step: usize,
    },
    Done(PathBuf),
    Failed(String),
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
    pub phase: Phase,
    pub about_open: bool,
    pub templates_open: bool,
    pub selected: Option<usize>,
    pub box_size: [String; 2],
    pub mode: Mode,

    pub settings: Settings,
    pub signature: Option<Signature>,
    settings_path: Option<PathBuf>,
    settings_dirty: bool,
    undo: Vec<Settings>,
    redo: Vec<Settings>,
    run: Option<(Edit, bool)>,

    /// The box being dragged, unlatched. See `snap::Drag`.
    pub drag: Option<Drag>,
    /// The lines the box is sitting on while it is held.
    pub guides: (Vec<f32>, Vec<f32>),

    ctx: egui::Context,
    presence: Receiver<Presence>,
    identifying: Option<Receiver<Option<String>>>,
    job: Option<Receiver<sign::Message>>,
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
            phase: Phase::Idle,
            about_open: false,
            templates_open: false,
            selected: None,
            box_size: written(settings.active().size_mm),
            mode: settings.theme,
            settings,
            signature: None,
            settings_path,
            settings_dirty: false,
            undo: Vec::new(),
            redo: Vec::new(),
            run: None,
            drag: None,
            guides: (Vec::new(), Vec::new()),
            ctx: ctx.clone(),
            presence: watch(ctx.clone()),
            identifying: None,
            job: None,
        };
        state.load_signature();
        state
    }

    pub fn looking(&self) -> bool {
        self.identifying.is_some()
    }

    pub fn can_look(&self) -> bool {
        self.identifying.is_none() && self.job.is_none()
    }

    /// A document and a card are enough to press Firma: the PIN comes after.
    pub fn can_sign(&self) -> bool {
        self.bytes.is_some() && self.can_look() && self.card.here()
    }

    pub fn sign(&mut self) {
        self.settle();
        if self.job.is_some() {
            return;
        }
        self.notice = None;
        // Knowing the keyring entry exists is enough here. The worker reads
        // the PIN because unlocking the keyring can block.
        match self.card.id.clone().filter(|_| self.card.stored.is_some()) {
            Some(id) => self.start_signing(sign::Pin::Stored(id), false),
            None => {
                // Riprova asks for a fresh PIN so a typo does not burn another try.
                self.phase = Phase::Pin {
                    pin: String::new(),
                    remember: true,
                };
            }
        }
    }

    pub fn pin_changed(&mut self, pin: String) {
        if let Phase::Pin { pin: slot, .. } = &mut self.phase {
            // The card allows three tries and must not burn one on a stray keystroke.
            *slot = pin.chars().filter(char::is_ascii_digit).take(8).collect();
        }
    }

    pub fn set_remember(&mut self, on: bool) {
        if let Phase::Pin { remember, .. } = &mut self.phase {
            *remember = on;
        }
    }

    pub fn confirm_pin(&mut self) {
        if let Phase::Pin { pin, remember } = &self.phase
            && pin.len() == 8
        {
            self.start_signing(sign::Pin::Typed(pin.clone()), *remember);
        }
    }

    pub fn dismiss(&mut self) {
        self.phase = Phase::Idle;
    }

    fn start_signing(&mut self, pin: sign::Pin, remember: bool) {
        // A card can arrive while the PIN prompt is open and start a look.
        if !self.can_look() {
            return;
        }
        let Some(bytes) = self.bytes.clone() else {
            self.phase = Phase::Failed(t!("sign.no_document").to_string());
            return;
        };

        // Only a PIN just typed is worth filing; a stored PIN is already in the keyring.
        if remember && let sign::Pin::Typed(typed) = &pin {
            self.remember(typed);
        }

        self.phase = Phase::Running { step: 0 };
        self.job = Some(sign::spawn(
            sign::Request {
                bytes,
                kind: self.kind,
                pin,
                output: self.output.clone(),
                options: self.pades_options(),
            },
            self.ctx.clone(),
        ));
    }

    fn pades_options(&self) -> PadesOptions {
        match &self.document {
            Some(doc) if self.kind == Kind::Pades => PadesOptions {
                page: self.page as u32,
                rect: to_pdf_rect(self.stamp, &doc.geometry(self.page)),
                also_on: self
                    .placed
                    .iter()
                    .map(|&(page, rect)| (page as u32, to_pdf_rect(rect, &doc.geometry(page))))
                    .collect(),
                reason: (!self.reason.trim().is_empty()).then(|| self.reason.trim().to_string()),
                certify: self.certify,
                stamp: cie_firma::Stamp::Composed {
                    template: self.settings.active().clone(),
                    image: self.signature.as_ref().map(|s| s.image.clone()),
                },
            },
            _ => PadesOptions::default(),
        }
    }

    pub fn shows_preview(&self) -> bool {
        self.kind == Kind::Pades && self.document.is_some()
    }

    pub fn page_count(&self) -> usize {
        self.document.as_ref().map_or(0, Document::page_count)
    }

    pub fn choose_document(&mut self) {
        self.settle();
        if let Some(path) = rfd::FileDialog::new().pick_file() {
            self.open(path);
        }
    }

    pub fn choose_output(&mut self) {
        self.settle();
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
        self.settle();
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
        self.settle();
        self.kind = kind;
        self.output_chosen = false;
        self.refresh_output();
    }

    /// Pages in one document need not be the same size, and the box is a real
    /// measurement: the same fraction of another sheet is another stamp.
    pub fn turn(&mut self, forward: bool) {
        self.settle();
        self.page = if forward {
            (self.page + 1).min(self.page_count().saturating_sub(1))
        } else {
            self.page.saturating_sub(1)
        };
        self.fit_stamp();
    }

    /// `None` puts the page back to fitting the window.
    pub fn zoom_by(&mut self, direction: Option<i32>) {
        self.settle();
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
        // A page drag must never join an editor undo run.
        if self.run.is_some() {
            self.settle();
        }
        // The board's raster cache is keyed by page and zoom.
        self.page = page;
        self.stamp = stamp;
        if let Some(size) = self.stamp_size_pt() {
            let template = self.settings.active_mut();
            let previous = template.size_mm;
            template.set_size_pt(size);
            self.settings_dirty |= template.size_mm != previous;
            self.show_box_size();
        }
    }

    pub fn add_stamp(&mut self) {
        self.settle();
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
        self.settle();
        if let Some(placed) = self.placed.get_mut(index) {
            let (page, stamp) = std::mem::replace(placed, (self.page, self.stamp));
            self.set_stamp(page, stamp);
        }
    }

    pub fn remove_stamp(&mut self) {
        self.settle();
        if let Some((page, stamp)) = self.placed.pop() {
            self.set_stamp(page, stamp);
        }
    }

    pub fn choose_template(&mut self, index: usize) {
        self.begin(Edit::Once);
        self.activate_template(index);
        self.settle();
    }

    fn activate_template(&mut self, index: usize) {
        self.settings.active = index.min(self.settings.templates.len() - 1);
        self.selected = None;
        self.load_signature();
        self.fit_stamp();
        self.show_box_size();
        self.settings_dirty = true;
    }

    pub fn set_snapping(&mut self, on: bool) {
        self.begin(Edit::Once);
        self.settings.snapping = on;
        self.settings_dirty = true;
        self.settle();
    }

    pub fn set_theme(&mut self, mode: Mode) {
        self.settle();
        self.mode = mode;
        self.settings.theme = mode;
        self.settings_dirty = true;
        self.save_settings();
        theme::install(&self.ctx, mode);
    }

    pub fn show_templates(&mut self) {
        self.settle();
        self.about_open = false;
        self.templates_open = true;
        self.selected = None;
    }

    pub fn escape(&mut self) {
        self.settle();
        if self.selected.take().is_none() {
            self.templates_open = false;
        }
    }

    fn begin(&mut self, edit: Edit) {
        if edit != Edit::Once && self.run.is_some_and(|(active, _)| active == edit) {
            return;
        }
        self.settle();
        self.undo.push(self.settings.clone());
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.run = Some((edit, self.settings_dirty));
    }

    pub fn settle(&mut self) {
        if let Some((_, was_dirty)) = self.run.take() {
            if self.undo.last() == Some(&self.settings) {
                // An unfinished number or a drag back to its start costs no undo step.
                self.undo.pop();
                self.settings_dirty = was_dirty;
            } else {
                self.redo.clear();
            }
        }
        self.save_settings();
    }

    pub fn undo(&mut self) {
        self.settle();
        let Some(previous) = self.undo.pop() else {
            return;
        };
        self.redo
            .push(std::mem::replace(&mut self.settings, previous));
        self.settings_replaced();
    }

    pub fn redo(&mut self) {
        self.settle();
        let Some(next) = self.redo.pop() else {
            return;
        };
        self.undo.push(std::mem::replace(&mut self.settings, next));
        self.settings_replaced();
    }

    fn settings_replaced(&mut self) {
        // Undo is for the template. The window keeps the look chosen from the menu.
        self.settings.theme = self.mode;
        self.selected = None;
        self.load_signature();
        self.fit_stamp();
        self.show_box_size();
        self.settings_dirty = true;
        self.save_settings();
    }

    pub fn remove_piece(&mut self) {
        self.begin(Edit::Once);
        if let Some(index) = self.selected.take()
            && index < self.settings.active().pieces.len()
        {
            self.settings.active_mut().pieces.remove(index);
            self.settings_dirty = true;
        }
    }

    fn show_box_size(&mut self) {
        self.box_size = written(self.settings.active().size_mm);
    }

    /// The template's size is available even before there is a document.
    pub fn box_size_pt(&self) -> (f32, f32) {
        self.settings.active().size_pt()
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
        let (width, height) = self.box_size_pt();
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
        self.settle();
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
        if !self.settings_dirty {
            return;
        }
        let Some(path) = &self.settings_path else {
            return;
        };
        match self.settings.save(path) {
            Ok(()) => self.settings_dirty = false,
            Err(e) => {
                self.notice = Some(t!("settings.not_saved", error = format!("{e:#}")).to_string());
            }
        }
    }

    /// Asks the reader again who is on it.
    pub fn look(&mut self) {
        self.settle();
        if self.can_look() {
            self.identifying = Some(identify(self.ctx.clone()));
        }
    }

    fn remember(&mut self, pin: &str) {
        let Some(id) = self.card.id.clone() else {
            return;
        };
        let entry = CardSecret {
            pin: pin.to_string().into(),
            ..self.card.stored.clone().unwrap_or_default()
        };
        match keyring::store(&id, &entry) {
            Ok(()) => {
                self.card.stored = Some(entry.without_pin());
                self.notice = Some(t!("keyring.saved").to_string());
            }
            Err(e) => {
                self.notice = Some(t!("keyring.not_saved", error = format!("{e:#}")).to_string());
            }
        }
    }

    pub fn forget(&mut self) {
        self.settle();
        let Some(id) = &self.card.id else { return };
        if keyring::forget(id).is_ok() {
            self.card.stored = None;
            self.notice = Some(t!("keyring.forgotten").to_string());
        }
    }

    /// Drains what the background threads have said since the last frame.
    pub fn poll(&mut self) {
        while let Ok(presence) = self.presence.try_recv() {
            self.saw(presence);
        }

        if let Some(Ok(id)) = self.identifying.as_ref().map(Receiver::try_recv) {
            // A card lifted while the look was out: the answer is about a card
            // that has left.
            tracing::debug!(read = id.is_some(), here = self.card.here(), "risposta del lettore");
            let id = id.filter(|_| self.card.here());
            self.card.stored = id
                .as_deref()
                .and_then(keyring::read)
                .map(CardSecret::without_pin);
            self.card.id = id;
            self.card.asked = true;
            self.identifying = None;
        }

        if self.job.is_some() {
            self.poll_job();
            self.identify_if_needed();
        }
    }

    fn poll_job(&mut self) {
        let Some(rx) = &self.job else { return };
        loop {
            match rx.try_recv() {
                Ok(sign::Message::Progress) => {
                    let step = match &self.phase {
                        Phase::Running { step } => step + 1,
                        _ => 1,
                    };
                    self.phase = Phase::Running { step };
                }
                Ok(sign::Message::Done { path, holder }) => {
                    self.learn(holder);
                    self.phase = Phase::Done(path);
                    self.job = None;
                    return;
                }
                Ok(sign::Message::Failed(e)) => {
                    self.phase = Phase::Failed(e);
                    self.job = None;
                    return;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    // A worker that exits without an outcome must still release the modal.
                    self.phase = Phase::Failed(String::new());
                    self.job = None;
                    return;
                }
            }
        }
    }

    /// Anything read off the old card stops being true the moment it leaves.
    fn saw(&mut self, presence: Presence) {
        if presence == self.card.presence {
            return;
        }
        tracing::debug!(
            ?presence,
            looking = self.identifying.is_some(),
            "lettore cambiato"
        );
        self.card.presence = presence;
        self.card.asked = false;
        if presence == Presence::Card {
            self.look();
        } else {
            self.card.id = None;
            self.card.stored = None;
        }
    }

    /// A card that arrived during signing still needs a look once the reader is free.
    fn identify_if_needed(&mut self) {
        if self.card.presence == Presence::Card && !self.card.asked {
            self.look();
        }
    }

    fn learn(&mut self, holder: Option<cie_lib::DatiTitolare>) {
        let (Some(holder), Some(id)) = (holder, self.card.id.clone()) else {
            return;
        };
        // Keep the holder only for a saved PIN. A plain read avoids a second unlock.
        let Some(stored) = keyring::read(&id) else {
            return;
        };
        let learnt = CardSecret {
            pin: stored.pin.clone(),
            name: holder.nome,
            surname: holder.cognome,
            tax_code: holder.codice_fiscale,
        };
        if learnt != stored && keyring::store(&id, &learnt).is_ok() {
            self.card.stored = Some(learnt.without_pin());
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

impl State {
    pub fn add_template(&mut self) {
        self.begin(Edit::Once);
        self.settings
            .templates
            .push(Template::classic(t!("template.new")));
        self.activate_template(self.settings.templates.len() - 1);
    }

    pub fn duplicate_template(&mut self) {
        self.begin(Edit::Once);
        let mut copy = self.settings.active().clone();
        copy.name = t!("template.copy_of", name = copy.name).to_string();
        self.settings.templates.push(copy);
        self.settings.active = self.settings.templates.len() - 1;
        self.selected = None;
        self.fit_stamp();
        self.show_box_size();
        self.settings_dirty = true;
    }

    pub fn delete_template(&mut self) {
        self.begin(Edit::Once);
        // The editor always needs a template to open on.
        if self.settings.templates.len() == 1 {
            return;
        }
        let index = self.settings.active.min(self.settings.templates.len() - 1);
        self.settings.templates.remove(index);
        self.activate_template(index);
    }

    pub fn rename_template(&mut self, name: String) {
        self.begin(Edit::Name);
        self.settings.active_mut().name = name;
        self.settings_dirty = true;
    }

    pub fn set_box_size(&mut self, side: usize, mm: String) {
        self.begin(Edit::Box(side));
        let Some(field) = self.box_size.get_mut(side) else {
            return;
        };
        // An unfinished number belongs in the field until it can size the box.
        *field = mm;
        let Ok(mm) = field.trim().replace(',', ".").parse::<f32>() else {
            return;
        };
        if !(cie_firma::MIN_SIDE_MM..=cie_firma::MAX_SIDE_MM).contains(&mm) {
            return;
        }
        let mut size = self.settings.active().size_mm;
        size[side] = mm;
        self.settings.active_mut().set_size_mm(size);
        self.fit_stamp();
        self.settings_dirty = true;
    }

    pub fn stretch_box(&mut self, size: [f32; 2]) {
        self.begin(Edit::Drag);
        self.settings.active_mut().set_size_mm(size);
        self.fit_stamp();
        self.show_box_size();
        self.settings_dirty = true;
    }

    pub fn set_template_background(&mut self, on: bool) {
        self.begin(Edit::Once);
        self.settings.active_mut().background = on;
        self.settings_dirty = true;
    }

    pub fn set_template_border(&mut self, on: bool) {
        self.begin(Edit::Once);
        self.settings.active_mut().border = on;
        self.settings_dirty = true;
    }

    pub fn choose_signature_image(&mut self) {
        self.settle();
        if let Some(path) = rfd::FileDialog::new()
            .set_title(t!("signature.choose").into_owned())
            .add_filter(
                t!("signature.formats").into_owned(),
                &["png", "jpg", "jpeg"],
            )
            .pick_file()
        {
            self.set_signature_image(path);
        }
    }

    fn set_signature_image(&mut self, path: PathBuf) {
        self.begin(Edit::Once);
        self.notice = None;
        self.settings.active_mut().image = Some(path);
        self.load_signature();
        if self.signature.is_none() {
            // Remembering an unreadable file would fail again on startup.
            self.settings.active_mut().image = None;
        } else if !self.settings.active().holds(&Piece::Image) {
            // A chosen image needs a piece so it actually appears in the stamp.
            self.insert_piece(Piece::Image);
        }
        self.settings_dirty = true;
    }

    pub fn remove_signature_image(&mut self) {
        self.begin(Edit::Once);
        self.notice = None;
        self.settings.active_mut().image = None;
        self.signature = None;
        self.settings_dirty = true;
    }

    pub fn add_piece(&mut self, piece: Piece) {
        self.begin(Edit::Once);
        self.insert_piece(piece);
        self.settings_dirty = true;
    }

    fn insert_piece(&mut self, piece: Piece) {
        // Pictures need room; text starts with a single line in the middle.
        let (rect, align) = if piece == Piece::Image {
            ([0.30, 0.25, 0.70, 0.75], Align::Centre)
        } else {
            ([0.20, 0.40, 0.80, 0.60], Align::Left)
        };
        let pieces = &mut self.settings.active_mut().pieces;
        pieces.push(Placed {
            piece,
            rect,
            size: 7.0,
            bold: false,
            align,
            vertical: Vertical::Middle,
        });
        if self.templates_open {
            self.selected = Some(pieces.len() - 1);
        }
    }

    pub fn select_piece(&mut self, which: Option<usize>) {
        self.settle();
        if self.templates_open {
            self.selected = which.filter(|&index| index < self.settings.active().pieces.len());
        }
    }

    fn selected_piece_mut(&mut self) -> Option<&mut Placed> {
        self.settings.active_mut().pieces.get_mut(self.selected?)
    }

    pub fn move_piece(&mut self, rect: [f32; 4]) {
        self.begin(Edit::Drag);
        if let Some(piece) = self.selected_piece_mut() {
            piece.rect = rect;
            self.settings_dirty = true;
        }
    }

    pub fn resize_piece(&mut self, size: f32) {
        self.begin(Edit::Size);
        if let Some(piece) = self.selected_piece_mut() {
            piece.size = size.clamp(4.0, 48.0);
            self.settings_dirty = true;
        }
    }

    pub fn set_piece_bold(&mut self, bold: bool) {
        self.begin(Edit::Once);
        if let Some(piece) = self.selected_piece_mut() {
            piece.bold = bold;
            self.settings_dirty = true;
        }
    }

    pub fn set_piece_align(&mut self, align: Align) {
        self.begin(Edit::Once);
        if let Some(piece) = self.selected_piece_mut() {
            piece.align = align;
            self.settings_dirty = true;
        }
    }

    pub fn set_piece_vertical(&mut self, vertical: Vertical) {
        self.begin(Edit::Once);
        if let Some(piece) = self.selected_piece_mut() {
            piece.vertical = vertical;
            self.settings_dirty = true;
        }
    }

    pub fn set_piece_text(&mut self, content: String) {
        self.begin(Edit::Text);
        if let Some(piece) = self.selected_piece_mut()
            && let Piece::Text { content: slot } = &mut piece.piece
        {
            *slot = content;
            self.settings_dirty = true;
        }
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
            match Watch::new() {
                Ok(mut watch) => loop {
                    match watch.look(PATIENCE) {
                        Ok(seen) => {
                            if announce(seen).is_err() {
                                return;
                            }
                        }
                        Err(e) => {
                            tracing::warn!("attesa sui lettori interrotta: {e}");
                            break;
                        }
                    }
                },
                Err(e) => tracing::warn!("PC/SC non disponibile: {e}"),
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
        let id = match PcscContext::new()
            .map_err(anyhow::Error::from)
            .and_then(|pcsc| cie_firma::identify(&pcsc))
        {
            Ok(id) => Some(id),
            Err(e) => {
                tracing::warn!("lettura della carta fallita: {e:#}");
                None
            }
        };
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
        with_pdf_bytes(MINIMAL_PDF)
    }

    fn with_pdf_bytes(pdf: &[u8]) -> (State, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("documento.pdf");
        std::fs::write(&path, pdf).unwrap();
        let mut state = State::new(&egui::Context::default());
        state.settings = Settings::default();
        state.settings_path = Some(dir.path().join("gui.json"));
        state.notice = None;
        state.load_signature();
        state.show_box_size();
        state.open(path);
        assert!(state.document.is_some(), "{:?}", state.open_error);
        (state, dir)
    }

    const SIGNATURE_PNG: &[u8] = include_bytes!("../../cie-firma/tests/fixtures/firma.png");

    fn with_a_signature() -> (State, tempfile::TempDir, PathBuf) {
        let (mut state, dir) = with_a_pdf();
        let picture = dir.path().join("firma.png");
        std::fs::write(&picture, SIGNATURE_PNG).unwrap();

        state.show_templates();
        state.set_signature_image(picture.clone());
        (state, dir, picture)
    }

    #[test]
    fn the_active_template_is_the_one_that_signs() {
        let (state, _dir, picture) = with_a_signature();

        assert_eq!(state.settings.active().image.as_ref(), Some(&picture));
        assert!(state.signature.is_some(), "the picture was never read");
        assert_eq!(state.notice, None, "nothing went wrong, so nothing to say");

        let cie_firma::Stamp::Composed { template, image } = state.pades_options().stamp else {
            panic!("the GUI must sign with a template");
        };
        assert_eq!(&template, state.settings.active());
        assert_eq!(image.map(|i| (i.width, i.height)), Some((2, 1)));
    }

    #[test]
    fn a_chosen_picture_lands_in_the_box() {
        let (state, _dir, _) = with_a_signature();
        assert!(state.settings.active().holds(&Piece::Image));
    }

    #[test]
    fn changing_the_picture_does_not_add_it_again() {
        let (mut state, dir, _) = with_a_signature();
        let other = dir.path().join("altra.png");
        std::fs::write(&other, SIGNATURE_PNG).unwrap();

        state.set_signature_image(other);

        let pictures = state
            .settings
            .active()
            .pieces
            .iter()
            .filter(|p| p.piece == Piece::Image)
            .count();
        assert_eq!(pictures, 1);
    }

    #[test]
    fn a_file_that_is_not_a_picture_is_refused_and_not_remembered() {
        let (mut state, dir) = with_a_pdf();
        let not_a_picture = dir.path().join("lettera.png");
        std::fs::write(&not_a_picture, b"questo non e' un PNG").unwrap();

        state.set_signature_image(not_a_picture);

        assert!(state.signature.is_none());
        assert_eq!(state.settings.active().image, None);
        assert!(state.notice.is_some(), "the refusal has to be visible");
    }

    #[test]
    fn a_picture_that_is_no_longer_there_is_reported() {
        let (mut state, dir) = with_a_pdf();
        state.settings.active_mut().image = Some(dir.path().join("sparita.png"));

        state.load_signature();

        assert!(state.signature.is_none());
        assert!(state.notice.is_some());

        let cie_firma::Stamp::Composed { template, image } = state.pades_options().stamp else {
            panic!("the GUI must sign with a template");
        };
        assert!(image.is_none());
        assert!(
            !template.pieces.is_empty(),
            "the lines went with the picture"
        );
    }

    fn editing() -> (State, tempfile::TempDir) {
        let (mut state, dir) = with_a_pdf();
        state.show_templates();
        (state, dir)
    }

    const A4: (f32, f32) = (595.0, 842.0);

    #[test]
    fn the_box_is_the_size_the_template_says() {
        let (mut state, _dir) = with_a_pdf();
        state.set_box_size(0, "50".to_string());
        state.set_box_size(1, "20".to_string());

        let (width, height) = state.box_size_pt();
        assert!((width - cie_firma::mm_to_pt(50.0)).abs() < 0.01, "{width}");

        let [x0, y0, x1, y1] = state.stamp;
        assert!(((x1 - x0) * A4.0 - width).abs() < 0.5, "{:?}", state.stamp);
        assert!(((y1 - y0) * A4.1 - height).abs() < 0.5, "{:?}", state.stamp);
        assert!(
            x0 >= 0.0 && y0 >= 0.0 && x1 <= 1.0 && y1 <= 1.0,
            "{:?}",
            state.stamp
        );
    }

    #[test]
    fn a_resized_box_stays_where_it_was_put_and_on_the_page() {
        let (mut state, _dir) = with_a_pdf();
        state.stamp_changed([0.10, 0.20, 0.30, 0.30]);

        state.set_box_size(0, "40".to_string());
        state.set_box_size(1, "15".to_string());
        assert!((state.stamp[0] - 0.10).abs() < 1e-6, "{:?}", state.stamp);
        assert!((state.stamp[1] - 0.20).abs() < 1e-6, "{:?}", state.stamp);

        // Wider than the paper: it can only be the paper, and it has to stay
        // on it or there is no corner left to take hold of. A4 is 210 mm
        // across.
        state.set_box_size(0, "290".to_string());
        let [x0, y0, x1, y1] = state.stamp;
        assert!(
            x0 >= 0.0 && y0 >= 0.0 && x1 <= 1.0 && y1 <= 1.0,
            "{:?}",
            state.stamp
        );
        assert!(
            (x1 - x0 - 1.0).abs() < 1e-6,
            "should be the whole width: {:?}",
            state.stamp
        );
    }

    #[test]
    fn dragging_the_box_says_how_big_it_is() {
        let (mut state, _dir) = with_a_pdf();
        let (width, height) = (100.0, 50.0);

        state.stamp_changed([0.1, 0.1, 0.1 + width / A4.0, 0.1 + height / A4.1]);

        let [w, h] = state.settings.active().size_mm;
        assert!((w - cie_firma::pt_to_mm(width)).abs() < 0.1, "{w}");
        assert!((h - cie_firma::pt_to_mm(height)).abs() < 0.1, "{h}");
        state.settle();
        assert!(state.undo.is_empty());
    }

    #[test]
    fn an_opened_document_gets_the_template_box() {
        let (mut state, dir) = with_a_pdf();
        state.set_box_size(0, "40".to_string());
        state.set_box_size(1, "15".to_string());

        let path = dir.path().join("altro.pdf");
        std::fs::write(&path, MINIMAL_PDF).unwrap();
        state.open(path);

        let [x0, y0, x1, y1] = state.stamp;
        assert!(
            ((x1 - x0) * A4.0 - cie_firma::mm_to_pt(40.0)).abs() < 0.5,
            "{:?}",
            state.stamp
        );
        assert!(
            ((y1 - y0) * A4.1 - cie_firma::mm_to_pt(15.0)).abs() < 0.5,
            "{:?}",
            state.stamp
        );
        // Bottom right, where `cie sign-pdf` has always put it.
        assert!((x1 - DEFAULT_STAMP[2]).abs() < 1e-6 && (y1 - DEFAULT_STAMP[3]).abs() < 1e-6);
    }

    #[test]
    fn every_template_has_its_own_box() {
        let (mut state, _dir) = with_a_pdf();
        state.set_box_size(0, "40".to_string());
        state.set_box_size(1, "15".to_string());

        state.add_template();
        assert_eq!(state.settings.active().size_mm, cie_firma::DEFAULT_SIZE_MM);
        let fresh = state.stamp;

        state.choose_template(0);
        assert_eq!(state.settings.active().size_mm, [40.0, 15.0]);
        assert_ne!(state.stamp, fresh, "the box did not follow the template");
    }

    #[test]
    fn a_size_field_holds_what_was_typed_into_it() {
        let (mut state, _dir) = with_a_pdf();
        let before = state.settings.active().size_mm;

        // Cleared to type into: the words go, the box stays.
        state.set_box_size(0, String::new());
        assert_eq!(state.box_size[0], "");
        assert_eq!(state.settings.active().size_mm, before);

        // Halfway through a number, and below anything a box can be: still
        // only words.
        state.set_box_size(0, "6".to_string());
        assert_eq!(state.box_size[0], "6");
        assert_eq!(state.settings.active().size_mm, before);

        // And there it is.
        state.set_box_size(0, "60".to_string());
        assert_eq!(state.settings.active().size_mm[0], 60.0);

        // The keyboard this is used on has a comma on it.
        state.set_box_size(1, "24,5".to_string());
        assert_eq!(state.settings.active().size_mm[1], 24.5);
    }

    #[test]
    fn the_fields_follow_the_box_around() {
        let (mut state, _dir) = with_a_pdf();
        state.set_box_size(0, "60".to_string());
        assert_eq!(state.box_size[0], "60");

        state.stamp_changed([0.1, 0.1, 0.1 + 100.0 / A4.0, 0.2]);
        assert_eq!(state.box_size[0], "35.3", "{:?}", state.box_size);

        // A template of its own, and the fields say so the moment it is
        // switched to.
        state.add_template();
        assert_eq!(state.box_size, ["81".to_string(), "24.7".to_string()]);
    }

    #[test]
    fn the_box_can_be_pulled_bigger_by_its_edge() {
        let (mut state, _dir) = with_a_pdf();
        state.show_templates();

        state.stretch_box([100.0, 40.0]);

        assert_eq!(state.settings.active().size_mm, [100.0, 40.0]);
        assert_eq!(state.box_size, ["100".to_string(), "40".to_string()]);

        let [x0, y0, x1, y1] = state.stamp;
        assert!(
            ((x1 - x0) * A4.0 - cie_firma::mm_to_pt(100.0)).abs() < 0.5,
            "{:?}",
            state.stamp
        );
        assert!(
            ((y1 - y0) * A4.1 - cie_firma::mm_to_pt(40.0)).abs() < 0.5,
            "{:?}",
            state.stamp
        );

        // Pulled past what a box can be, it stops at what a box can be rather
        // than at nothing.
        state.stretch_box([0.0, 0.0]);
        assert_eq!(
            state.settings.active().size_mm,
            [cie_firma::MIN_SIDE_MM, cie_firma::MIN_SIDE_MM]
        );
    }

    #[test]
    fn an_added_piece_arrives_selected() {
        let (mut state, _dir) = editing();
        let before = state.settings.active().pieces.len();

        state.add_piece(Piece::Text {
            content: "ciao".to_string(),
        });

        assert_eq!(state.settings.active().pieces.len(), before + 1);
        assert_eq!(state.selected, Some(before));
    }

    #[test]
    fn dragging_moves_the_selected_piece_alone() {
        let (mut state, _dir) = editing();
        let untouched = state.settings.active().pieces[1].rect;

        state.select_piece(Some(0));
        state.move_piece([0.5, 0.5, 0.9, 0.7]);

        assert_eq!(state.settings.active().pieces[0].rect, [0.5, 0.5, 0.9, 0.7]);
        assert_eq!(state.settings.active().pieces[1].rect, untouched);
    }

    #[test]
    fn nothing_selected_means_nothing_changes() {
        let (mut state, _dir) = editing();
        let before = state.settings.active().clone();

        state.select_piece(None);
        state.move_piece([0.0, 0.0, 1.0, 1.0]);
        state.resize_piece(30.0);
        state.remove_piece();

        assert_eq!(state.settings.active(), &before);
    }

    #[test]
    fn the_type_size_stays_within_reason() {
        let (mut state, _dir) = editing();
        state.select_piece(Some(0));

        state.resize_piece(500.0);
        assert_eq!(state.settings.active().pieces[0].size, 48.0);

        state.resize_piece(0.0);
        assert_eq!(state.settings.active().pieces[0].size, 4.0);
    }

    #[test]
    fn free_text_can_be_typed_and_the_rest_cannot() {
        let (mut state, _dir) = editing();

        state.add_piece(Piece::Text {
            content: "prima".to_string(),
        });
        state.set_piece_text("dopo".to_string());

        let last = state.settings.active().pieces.last().unwrap();
        assert_eq!(
            last.piece,
            Piece::Text {
                content: "dopo".to_string()
            }
        );

        // The date says what the clock says, whatever anybody types.
        state.select_piece(Some(3));
        let before = state.settings.active().pieces[3].piece.clone();
        state.set_piece_text("il mio compleanno".to_string());
        assert_eq!(state.settings.active().pieces[3].piece, before);
    }

    #[test]
    fn removing_a_piece_clears_the_selection() {
        let (mut state, _dir) = editing();
        let before = state.settings.active().pieces.len();

        state.select_piece(Some(0));
        state.remove_piece();

        assert_eq!(state.settings.active().pieces.len(), before - 1);
        assert_eq!(state.selected, None);
    }

    #[test]
    fn templates_can_be_added_copied_and_removed_but_never_all() {
        let (mut state, _dir) = editing();
        assert_eq!(state.settings.templates.len(), 1);

        state.add_template();
        assert_eq!(state.settings.templates.len(), 2);
        assert_eq!(state.settings.active, 1, "the new one is the one you edit");

        state.rename_template("il mio".to_string());
        state.duplicate_template();
        assert_eq!(state.settings.templates.len(), 3);
        assert!(
            state.settings.active().name.contains("il mio"),
            "a copy should say what it is a copy of: {}",
            state.settings.active().name
        );

        for _ in 0..5 {
            state.delete_template();
        }
        assert_eq!(
            state.settings.templates.len(),
            1,
            "the last one has to stay"
        );
    }

    #[test]
    fn switching_template_switches_the_picture() {
        let (mut state, _dir, _) = with_a_signature();
        assert!(state.signature.is_some());

        state.add_template();
        assert!(state.signature.is_none(), "a fresh template has no picture");

        state.choose_template(0);
        assert!(state.signature.is_some(), "the first one still has one");
    }

    #[test]
    fn discrete_editor_changes_undo_individually() {
        let (mut state, _dir, picture) = with_a_signature();
        let index = state.selected.unwrap();
        let original = state.settings.active().pieces[index].clone();
        state.set_template_background(false);
        state.set_template_border(false);
        state.set_piece_bold(true);
        state.set_piece_align(Align::Right);
        state.set_piece_vertical(Vertical::Bottom);
        state.remove_signature_image();

        assert!(state.signature.is_none());
        assert!(state.settings.active().holds(&Piece::Image));
        state.undo();
        assert_eq!(state.settings.active().image.as_ref(), Some(&picture));
        assert!(state.signature.is_some());
        let piece = &state.settings.active().pieces[index];
        assert_eq!(piece.vertical, Vertical::Bottom);
        assert_eq!(piece.align, Align::Right);
        assert!(piece.bold);

        state.undo();
        assert_eq!(
            state.settings.active().pieces[index].vertical,
            original.vertical
        );
        state.undo();
        assert_eq!(state.settings.active().pieces[index].align, original.align);
        state.undo();
        assert!(!state.settings.active().pieces[index].bold);
        state.undo();
        assert!(state.settings.active().border);
        assert!(!state.settings.active().background);
        state.undo();
        assert!(state.settings.active().background);
    }

    #[test]
    fn consecutive_drags_merge_until_settled() {
        let (mut state, _dir) = editing();
        let original = state.settings.active().pieces[0].rect;
        let first = [0.1, 0.1, 0.4, 0.4];
        state.select_piece(Some(0));
        state.move_piece([0.0, 0.0, 0.3, 0.3]);
        state.move_piece(first);
        state.settle();
        state.move_piece([0.2, 0.2, 0.5, 0.5]);
        state.undo();
        assert_eq!(state.settings.active().pieces[0].rect, first);
        state.undo();
        assert_eq!(state.settings.active().pieces[0].rect, original);
    }

    #[test]
    fn undo_leaves_the_look_alone() {
        let (mut state, _dir) = editing();

        state.add_piece(Piece::Caption);
        state.set_theme(Mode::Dark);
        state.undo();

        assert_eq!(state.mode, Mode::Dark, "undo went back past the look");
        assert_eq!(state.settings.theme, Mode::Dark, "and would write it back");
    }

    #[test]
    fn typing_a_name_is_one_change() {
        let (mut state, _dir) = editing();
        let before = state.settings.active().name.clone();

        for name in ["N", "No", "Nom", "Nome"] {
            state.rename_template(name.to_string());
        }
        assert_eq!(state.undo.len(), 1, "one step per letter");

        state.undo();
        assert_eq!(state.settings.active().name, before);
    }

    #[test]
    fn a_keystroke_that_changes_nothing_leaves_no_step() {
        let (mut state, _dir) = editing();

        state.set_box_size(0, "4".to_string());
        state.select_piece(None);
        assert!(
            state.undo.is_empty(),
            "4 mm is under the minimum: nothing moved"
        );
        assert!(state.redo.is_empty());
    }

    #[test]
    fn undo_and_redo_go_both_ways() {
        let (mut state, _dir) = editing();
        let before = state.settings.active().pieces.len();

        state.add_piece(Piece::Caption);
        assert_eq!(state.settings.active().pieces.len(), before + 1);

        state.undo();
        assert_eq!(state.settings.active().pieces.len(), before);

        state.redo();
        assert_eq!(state.settings.active().pieces.len(), before + 1);
    }

    #[test]
    fn the_file_is_written_when_the_run_ends() {
        let (mut state, dir) = editing();
        let path = dir.path().join("gui.json");
        state.settings_path = Some(path.clone());

        state.rename_template("Nuovo".to_string());
        assert!(!path.exists(), "written in the middle of the typing");

        // Anything that is not more of the same run ends it.
        state.select_piece(None);
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("Nuovo"), "{written}");

        // So does the way out: Ctrl+Q must not take the last word with it.
        state.rename_template("Ultimo".to_string());
        eframe::App::on_exit(&mut state, None);
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("Ultimo"), "{written}");
    }

    #[test]
    fn escape_lets_go_of_the_piece_first() {
        let (mut state, _dir) = editing();
        state.add_piece(Piece::Caption);
        assert!(state.selected.is_some());

        state.escape();
        assert!(state.selected.is_none());
        assert!(state.templates_open, "the panel went too");

        state.escape();
        assert!(!state.templates_open);
    }

    #[test]
    fn editor_shortcuts_respect_focus_and_overlay() {
        use egui::{Key, Modifiers};

        let (mut state, _dir) = with_a_pdf();
        let ctx = state.ctx.clone();
        let press = |state: &mut State, key, modifiers| {
            let input = egui::RawInput {
                events: vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            };
            ctx.run_ui(input, |ui| state.input(ui.ctx()))
                .textures_delta
                .clear();
        };
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        press(&mut state, Key::T, ctrl);
        assert!(state.templates_open);

        state.add_piece(Piece::Caption);
        let added = state.settings.active().pieces.len();
        let field = egui::Id::unique("editor field");
        ctx.memory_mut(|m| m.request_focus(field));
        press(&mut state, Key::Z, ctrl);
        assert_eq!(state.settings.active().pieces.len(), added);
        ctx.memory_mut(|m| m.request_focus(field));
        press(&mut state, Key::Backspace, Modifiers::NONE);
        assert_eq!(state.settings.active().pieces.len(), added);
        ctx.memory_mut(|m| m.surrender_focus(field));

        press(&mut state, Key::Delete, Modifiers::NONE);
        assert_eq!(state.settings.active().pieces.len(), added - 1);
        press(&mut state, Key::Z, ctrl);
        assert_eq!(state.settings.active().pieces.len(), added);
        press(&mut state, Key::Z, ctrl | Modifiers::SHIFT);
        assert_eq!(state.settings.active().pieces.len(), added - 1);
        press(&mut state, Key::Z, ctrl);
        press(&mut state, Key::Y, ctrl);
        assert_eq!(state.settings.active().pieces.len(), added - 1);

        state.select_piece(Some(0));
        press(&mut state, Key::Backspace, Modifiers::NONE);
        assert_eq!(state.settings.active().pieces.len(), added - 2);
        state.select_piece(Some(0));
        press(&mut state, Key::Escape, Modifiers::NONE);
        assert!(state.templates_open);
        assert_eq!(state.selected, None);
        press(&mut state, Key::Escape, Modifiers::NONE);
        assert!(!state.templates_open);
    }

    #[test]
    fn the_look_is_written_down_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui.json");
        let ctx = egui::Context::default();
        let mut state = State::new(&ctx);
        state.settings_path = Some(path.clone());

        state.set_theme(Mode::Dark);

        assert_eq!(state.mode, Mode::Dark);
        assert_eq!(state.settings.theme, Mode::Dark);
        assert_eq!(Settings::load(&path).theme, Mode::Dark);
        assert_eq!(ctx.theme(), egui::Theme::Dark);
    }

    #[test]
    fn quitting_saves_a_stamp_resize_in_progress() {
        let (mut state, dir) = with_a_pdf();
        let path = dir.path().join("gui.json");
        state.settings_path = Some(path.clone());
        state.settings = Settings::default();
        let before = state.settings.active().size_pt();

        state.stamp_changed([0.0, 0.0, 0.5, 0.5]);
        let resized = state.settings.active().size_pt();
        assert_ne!(resized, before);
        assert!(!path.exists());

        eframe::App::on_exit(&mut state, None);

        assert_eq!(Settings::load(&path).active().size_pt(), resized);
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
    fn placed_stamps_use_the_geometry_of_their_own_pages() {
        let mut doc = lopdf::Document::load_mem(MINIMAL_PDF).unwrap();
        let first = doc.get_pages()[&1];
        let mut page = doc.get_dictionary(first).unwrap().clone();
        let parent = page.get(b"Parent").unwrap().as_reference().unwrap();
        let second = doc.add_object(page.clone());
        page.set(
            "CropBox",
            vec![10.into(), 20.into(), 210.into(), 420.into()],
        );
        page.set("Rotate", 90);
        let third = doc.add_object(page);
        let pages = doc.get_dictionary_mut(parent).unwrap();
        pages.set("Kids", vec![first.into(), second.into(), third.into()]);
        pages.set("Count", 3);
        let mut pdf = Vec::new();
        doc.save_to(&mut pdf).unwrap();

        let (mut state, _dir) = with_pdf_bytes(&pdf);
        let stamp = [0.25, 0.25, 0.75, 0.5];
        state.stamp_changed(stamp);
        let first_rect = state.pades_options().rect;
        state.add_stamp();
        state.turn(true);
        state.turn(true);
        state.stamp_changed(stamp);
        state.add_stamp();
        state.turn(false);

        let options = state.pades_options();
        assert_eq!(options.page, 1);
        assert_eq!(
            options.also_on,
            vec![(0, first_rect), (2, [60.0, 120.0, 110.0, 320.0])]
        );

        state.pick_stamp(0);
        assert_eq!(state.page, 0);
        assert_eq!(state.stamp, stamp);
        state.remove_stamp();
        assert_eq!(state.page, 2);
        assert_eq!(state.stamp, stamp);
    }

    #[test]
    fn signing_needs_a_document_and_a_card() {
        assert!(!State::new(&egui::Context::default()).can_sign());

        let (mut state, _dir) = with_a_pdf();
        state.saw(Presence::NoReader);
        assert!(!state.can_sign(), "no reader to sign with");

        state.saw(Presence::Empty);
        assert!(!state.can_sign(), "a reader on its own signs nothing");

        state.saw(Presence::Card);
        assert!(!state.can_sign(), "the look has the card");

        state.identifying = None;
        assert!(state.can_sign());
    }

    #[test]
    fn firma_asks_for_the_pin_when_the_keyring_is_empty() {
        let (mut state, _dir) = with_a_pdf();
        state.sign();

        assert!(matches!(state.phase, Phase::Pin { .. }));
    }

    #[test]
    fn the_pin_field_takes_eight_digits_and_no_more() {
        let (mut state, _dir) = with_a_pdf();
        state.sign();

        state.pin_changed("12ab34-56789".to_string());
        let Phase::Pin { pin, .. } = &state.phase else {
            panic!("not asking for a PIN");
        };
        assert_eq!(pin, "12345678");
    }

    #[test]
    fn a_short_pin_does_not_start_the_card() {
        let (mut state, _dir) = with_a_pdf();
        state.sign();
        state.pin_changed("1234".to_string());
        state.confirm_pin();

        assert!(
            matches!(state.phase, Phase::Pin { .. }),
            "should still be asking"
        );
        assert!(state.job.is_none());
    }

    #[test]
    fn the_reader_is_left_alone_while_a_signature_runs() {
        let (mut state, _dir) = with_a_pdf();
        let (_tx, rx) = channel();
        state.job = Some(rx);

        state.look();

        assert!(!state.looking());
        assert!(!state.can_look());
        assert!(!state.can_sign());
    }

    #[test]
    fn a_card_arriving_mid_signature_is_not_looked_at() {
        let mut state = State::new(&egui::Context::default());
        let (presence_tx, presence_rx) = channel();
        state.presence = presence_rx;
        let (job_tx, job_rx) = channel();
        state.job = Some(job_rx);

        presence_tx.send(Presence::Card).unwrap();
        job_tx.send(sign::Message::Progress).unwrap();
        state.poll();

        assert_eq!(state.card.presence, Presence::Card);
        assert!(!state.looking(), "the signing thread has the card");
        assert!(matches!(state.phase, Phase::Running { step: 1 }));

        job_tx.send(sign::Message::Failed("Errore".into())).unwrap();
        state.poll();

        assert!(matches!(state.phase, Phase::Failed(_)));
        assert!(state.job.is_none());
        assert!(state.looking(), "the reader is free");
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

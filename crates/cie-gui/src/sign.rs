//! The signing panel blocks the window while the card works off the UI thread.

use std::cmp::Ordering;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use anyhow::{Context, Result};
use cie_firma::{PadesOptions, Step, sign_detached, sign_p7m, sign_pdf};
use cie_lib::{DatiTitolare, PcscContext};
use eframe::egui::{self, Align, Id, Key, Layout, Margin, Modal, Modifiers, RichText, Ui};
use rust_i18n::t;
use zeroize::Zeroizing;

use crate::state::{Kind, Phase, State};
use crate::theme;

pub fn panel(state: &mut State, ui: &Ui) {
    let ctx = ui.ctx();
    let id = Id::unique("signing");
    let pin_id = id.with("pin");
    if !matches!(state.phase, Phase::Pin { .. }) {
        ctx.data_mut(|data| data.remove::<bool>(pin_id));
    }
    if matches!(state.phase, Phase::Idle) {
        return;
    }

    // Blocking the rest of the window is the point: the card must be left alone here.
    let frame = theme::card(ui).inner_margin(Margin::same(24));
    let response = Modal::new(id).frame(frame).show(ctx, |ui| {
        ui.set_width(460.0 - frame.total_margin().sum().x);
        ui.spacing_mut().item_spacing.y = 14.0;
        let palette = theme::palette(ui);
        match &state.phase {
            Phase::Pin { pin, remember } => {
                let mut pin = pin.clone();
                let mut remember = *remember;
                let enter = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                ui.label(RichText::new(t!("sign.pin_title")).font(theme::strong(17.0)));
                ui.horizontal(|ui| {
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut pin)
                            .id(pin_id)
                            .password(true)
                            .desired_width(160.0)
                            .return_key(None),
                    );
                    if !ui.is_sizing_pass()
                        && ctx.data_mut(|data| {
                            !std::mem::replace(data.get_temp_mut_or_default(pin_id), true)
                        })
                    {
                        field.request_focus();
                    }
                    if field.changed() {
                        state.pin_changed(pin);
                    }
                    ui.label(RichText::new(t!("sign.pin_hint")).size(12.0).weak());
                });
                let Phase::Pin { pin, .. } = &state.phase else {
                    return;
                };
                let complete = pin.len() == 8;
                if !pin.is_empty() && !complete {
                    ui.label(RichText::new(t!("sign.pin_short")).size(12.0).weak());
                }
                // The keyring needs a card id to remember the PIN for this card.
                if state.card.id.is_some()
                    && ui
                        .checkbox(&mut remember, t!("sign.pin_remember"))
                        .changed()
                {
                    state.set_remember(remember);
                }
                let enabled = complete && state.can_look();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let confirm = theme::primary(ui, RichText::new(t!("sign.action")), enabled);
                    let cancel = theme::quiet(ui, t!("sign.cancel"), true);
                    if enabled && (enter || confirm.clicked()) {
                        state.confirm_pin();
                    } else if cancel.clicked() {
                        state.dismiss();
                    }
                });
            }
            Phase::Running { step } => {
                ui.label(RichText::new(t!("sign.in_progress")).font(theme::strong(17.0)));
                let steps = [
                    t!("sign.step_connecting"),
                    t!("sign.step_channel"),
                    t!("sign.step_pin"),
                    t!("sign.step_certificate"),
                    t!("sign.step_signing"),
                ];
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for (i, name) in steps.into_iter().enumerate() {
                        let mark = match i.cmp(step) {
                            Ordering::Less => "✓",
                            Ordering::Equal => "◐",
                            Ordering::Greater => "·",
                        };
                        ui.horizontal(|ui| {
                            if i > *step {
                                ui.multiply_opacity(0.45);
                            }
                            ui.label(RichText::new(mark).size(14.0));
                            ui.label(RichText::new(name).size(14.0));
                        });
                    }
                });
                ui.label(RichText::new(t!("sign.do_not_remove")).size(12.0).weak());
            }
            Phase::Done(path) => {
                ui.label(
                    RichText::new(t!("sign.done"))
                        .font(theme::strong(17.0))
                        .color(palette.success),
                );
                ui.label(RichText::new(path.display().to_string()).size(13.0));
                ui.label(RichText::new(t!("sign.eku_warning")).size(11.0).weak());
                let close = ui.horizontal(|ui| {
                    // The file is already written if the desktop fails to open it.
                    if theme::primary(ui, RichText::new(t!("sign.open_file")), true).clicked() {
                        let _ = opener::open(path);
                    }
                    if theme::secondary(ui, RichText::new(t!("sign.open_folder"))).clicked()
                        && let Some(dir) = path.parent()
                    {
                        let _ = opener::open(dir);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        theme::quiet(ui, t!("sign.close"), true).clicked()
                    })
                    .inner
                });
                if close.inner {
                    state.dismiss();
                }
            }
            Phase::Failed(error) => {
                ui.label(
                    RichText::new(t!("sign.failed"))
                        .font(theme::strong(17.0))
                        .color(palette.danger),
                );
                if !error.is_empty() {
                    ui.label(RichText::new(error).size(13.0));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Riprova keeps the panel open so a wrong PIN does not cost a restart.
                    if theme::primary(ui, RichText::new(t!("sign.retry")), true).clicked() {
                        state.sign();
                    }
                    if theme::quiet(ui, t!("sign.close"), true).clicked() {
                        state.dismiss();
                    }
                });
            }
            Phase::Idle => {}
        }
    });
    if !matches!(state.phase, Phase::Running { .. }) && response.should_close() {
        state.dismiss();
    }
}

pub struct Request {
    pub bytes: Arc<Vec<u8>>,
    pub kind: Kind,
    pub pin: Pin,
    pub output: PathBuf,
    pub options: PadesOptions,
}

pub enum Pin {
    Typed(String),
    /// Read on the signing thread because the system unlock prompt can block.
    Stored(String),
}

pub enum Message {
    Progress,
    /// The certificate is available only after the PIN, while the signer is alive.
    Done {
        path: PathBuf,
        holder: Option<DatiTitolare>,
    },
    Failed(String),
}

pub fn spawn(request: Request, ctx: egui::Context) -> Receiver<Message> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let send = |message| {
            let _ = tx.send(message);
            ctx.request_repaint();
        };
        send(match run(&request, &send) {
            Ok((path, holder)) => Message::Done { path, holder },
            Err(e) => Message::Failed(format!("{e:#}")),
        });
    });
    rx
}

fn run(r: &Request, send: &impl Fn(Message)) -> Result<(PathBuf, Option<DatiTitolare>)> {
    let progress = |step: Step| {
        // The panel starts on Connecting, including while the keyring unlocks.
        if !matches!(step, Step::Connecting) {
            send(Message::Progress);
        }
    };

    // If the keyring refuses the PIN, there is no point opening a secure channel.
    let pin = match &r.pin {
        Pin::Typed(pin) => Zeroizing::new(pin.clone()),
        Pin::Stored(card) => cie_firma::keyring::read_with_prompt(card)
            .map(|entry| entry.pin)
            .context("il portachiavi non ha restituito il PIN")?,
    };

    let ctx = PcscContext::new()?;
    let signer = cie_firma::open_and_authenticate(&ctx, &pin, &progress)?;

    send(Message::Progress);

    let produced = match r.kind {
        Kind::Pades => sign_pdf(&r.bytes, &signer, &r.options)?,
        Kind::P7m => sign_p7m(&r.bytes, &signer)?,
        Kind::Detached => {
            let signature = sign_detached(&r.bytes, &signer)?;
            // The recipient needs the certificate to verify a detached signature.
            let cert = r.output.with_extension("cer");
            std::fs::write(&cert, cie_firma::CryptoSigner::certificate_der(&signer))
                .with_context(|| format!("scrittura di {}", cert.display()))?;
            signature
        }
    };

    std::fs::write(&r.output, &produced)
        .with_context(|| format!("scrittura di {}", r.output.display()))?;

    let holder =
        DatiTitolare::from_certificate_der(cie_firma::CryptoSigner::certificate_der(&signer));
    Ok((r.output.clone(), holder))
}

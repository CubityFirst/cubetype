//! The settings window, opened from the tray as `cubetype --settings`: its
//! own process, so the tray stays small while it isn't open. It saves as
//! you change things, once they're valid, and tells the tray to read them
//! again. Laid out like snapr's settings: headings over cards of rows, each
//! a setting's name and what it does, with its control on the right.

use eframe::egui::{self, RichText};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};

use crate::hotkey::Hotkey;
use crate::settings::{Settings, Speed};
use crate::install::{self, Place};
use crate::{autostart, icon, theme, wide};

pub const TITLE: &str = "CubeType settings";

pub fn run() {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([480.0, 448.0])
            .with_resizable(false)
            .with_maximize_button(false)
            .with_icon(egui::IconData { rgba: icon::rgba(64, icon::Look::Idle), width: 64, height: 64 }),
        centered: true,
        ..Default::default()
    };
    let result = eframe::run_native(
        TITLE,
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(Window::new()))
        }),
    );
    if let Err(e) = result {
        eprintln!("couldn't open the settings: {e}");
    }
}

struct Window {
    draft: Settings,
    saved: Settings,
    autostart: bool,
    /// Waiting for a key combination to fill the hotkey in with.
    recording: bool,
    /// The hotkey text last checked, and why it can't be used, if it can't.
    checked: String,
    hotkey_problem: Option<String>,
    /// Why the settings couldn't be read or saved.
    error: Option<String>,
}

impl Window {
    fn new() -> Self {
        let (settings, error) = Settings::load();
        Self {
            draft: settings.clone(),
            saved: settings,
            autostart: autostart::enabled(),
            recording: false,
            checked: String::new(),
            hotkey_problem: None,
            error: error.map(|e| format!("settings.toml couldn't be read ({e}), so these are the defaults.")),
        }
    }

    fn set_recording(&mut self, on: bool) {
        if self.recording != on {
            self.recording = on;
            // The tray lets go of its hotkey meanwhile, so pressing it comes
            // here rather than typing the clipboard.
            tell_tray(crate::WM_PAUSE_HOTKEY, usize::from(on));
        }
    }

    /// Takes the key presses while recording, before any button sees them,
    /// and fills the hotkey in with the first combination.
    fn record(&mut self, ctx: &egui::Context) {
        if !self.recording {
            return;
        }
        let presses: Vec<(egui::Key, egui::Modifiers)> = ctx.input_mut(|i| {
            let presses = i
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key { key, physical_key, pressed: true, modifiers, .. } => {
                        Some((physical_key.unwrap_or(*key), *modifiers))
                    }
                    _ => None,
                })
                .collect();
            i.events.retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_)));
            presses
        });
        for (key, mods) in presses {
            if key == egui::Key::Escape && mods.is_none() {
                self.set_recording(false);
                return;
            }
            let mut parts = Vec::new();
            for (on, name) in [(mods.ctrl, "Ctrl"), (mods.alt, "Alt"), (mods.shift, "Shift")] {
                if on {
                    parts.push(name);
                }
            }
            parts.push(key.name());
            if let Ok(h) = Hotkey::parse(&parts.join(" + ")) {
                self.draft.hotkey = h.to_string();
                self.set_recording(false);
                return;
            }
        }
    }

    /// Checks the hotkey when it's been changed: that it's one, and that
    /// another app hasn't taken it (the tray's own is left alone).
    fn check_hotkey(&mut self) {
        if self.checked == self.draft.hotkey {
            return;
        }
        self.checked = self.draft.hotkey.clone();
        self.hotkey_problem = match Hotkey::parse(&self.draft.hotkey) {
            Err(e) => Some(e),
            Ok(h) if Hotkey::parse(&self.saved.hotkey).ok() == Some(h) => None,
            Ok(h) if !h.available() => Some(format!("{h} is taken by another app.")),
            Ok(_) => None,
        };
    }

    /// Saves the draft if it's changed and can be used.
    fn autosave(&mut self) {
        if self.hotkey_problem.is_some() || self.recording {
            return;
        }
        let Ok(h) = Hotkey::parse(&self.draft.hotkey) else { return };
        let settings = Settings { hotkey: h.to_string(), ..self.draft.clone() };
        if settings == self.saved {
            return;
        }
        match settings.save() {
            Ok(()) => {
                self.saved = settings;
                self.error = None;
                tell_tray(crate::WM_RELOAD, 0);
            }
            Err(e) => self.error = Some(format!("Couldn't save the settings: {e}")),
        }
    }

    /// Whether CubeType's installed, and a button to install it if not.
    fn install_row(&mut self, ui: &mut egui::Ui) {
        if install::place() == Place::Home {
            row(ui, "install", "Installed", Some("Uninstall it from Windows' Settings \u{203a} Apps."), |_| {});
            return;
        }
        let note = "Copies it to your Programs folder, adds it to the Start menu and starts it with Windows.";
        row(ui, "install", "Install CubeType", Some(note), |ui| {
            if ui.button("Install").clicked() {
                match install::install() {
                    // The installed copy takes over the tray and says so.
                    Ok(()) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                    Err(e) => self.error = Some(e),
                }
            }
        });
    }

    fn hotkey_editor(&mut self, ui: &mut egui::Ui) {
        if self.recording {
            ui.add(egui::Button::new("Press a key combination\u{2026}").selected(true));
            if ui.button("Cancel").clicked() {
                self.set_recording(false);
            }
            return;
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.draft.hotkey)
                .margin(theme::FIELD_MARGIN)
                .desired_width(150.0),
        );
        if ui.button("Record").clicked() {
            self.set_recording(true);
        }
    }
}

impl eframe::App for Window {
    /// The panel's colour, for anywhere it isn't drawn yet: as the window
    /// opens, say.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.record(ui.ctx());
        let p = theme::palette(ui);
        egui::Frame::central_panel(ui.style())
            .inner_margin(egui::Margin::symmetric(20, 18))
            .show(ui, |ui| {
                // Down to the bottom of the window, so it's the panel's
                // colour all the way.
                ui.set_min_height(ui.available_height());
                heading(ui, "General");
                card(ui, |ui| {
                    row(ui, "autostart", "Start with Windows", None, |ui| {
                        let mut on = self.autostart;
                        if theme::switch(ui, &mut on, "").changed() {
                            match autostart::set(on) {
                                Ok(()) => self.autostart = on,
                                Err(e) => self.error = Some(e),
                            }
                        }
                    });
                    self.install_row(ui);
                });

                heading(ui, "Typing");
                card(ui, |ui| {
                    row(ui, "hotkey", "Hotkey", Some("Types the clipboard where you're typing."), |ui| {
                        self.hotkey_editor(ui)
                    });
                    self.check_hotkey();
                    if let Some(problem) = self.hotkey_problem.clone() {
                        row(ui, "hotkey-problem", RichText::new(problem).color(p.danger), None, |_| {});
                    }
                    row(
                        ui,
                        "speed",
                        "Speed",
                        Some("Slow suits remote desktops and virtual machines that drop keys."),
                        |ui| {
                            theme::segmented(ui, |ui| {
                                for speed in Speed::ALL {
                                    ui.selectable_value(&mut self.draft.speed, speed, speed.label());
                                }
                            });
                        },
                    );
                    row(
                        ui,
                        "countdown",
                        "Countdown",
                        Some("How long a click on the tray icon waits for you to click where the text goes."),
                        |ui| {
                            theme::slider(
                                ui,
                                egui::Slider::new(&mut self.draft.countdown, 1..=10).suffix(" s"),
                                "10 s",
                            );
                        },
                    );
                });

                ui.add_space(14.0);
                match &self.error {
                    Some(e) => ui.label(RichText::new(e).color(p.danger)),
                    None => ui.label(
                        RichText::new("Changes are saved as you make them. Esc stops typing.")
                            .size(11.5)
                            .color(p.text_weak),
                    ),
                };
            });
        self.autosave();
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.set_recording(false);
    }
}

/// Posts `msg` to the tray, if it's running.
fn tell_tray(msg: u32, wparam: usize) {
    // SAFETY: FindWindowW/PostMessageW with a valid class name.
    unsafe {
        let hwnd = FindWindowW(wide(crate::CLASS_NAME).as_ptr(), std::ptr::null());
        if !hwnd.is_null() {
            PostMessageW(hwnd, msg, wparam, 0);
        }
    }
}

/// The title over a card, as snapr's settings have them.
fn heading(ui: &mut egui::Ui, title: &str) {
    let p = theme::palette(ui);
    // Space from what's above, not from the top of the page.
    if ui.cursor().top() > ui.min_rect().top() + 0.5 {
        ui.add_space(18.0);
    }
    ui.label(RichText::new(title.to_uppercase()).size(11.0).strong().color(p.text_weak));
    ui.add_space(2.0);
}

/// A card of [`row`]s, divided by lines.
fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let p = theme::palette(ui);
    egui::Frame::new()
        .fill(p.card)
        .stroke(egui::Stroke::new(1.0, p.divider))
        .corner_radius(8)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            let top = ui.cursor().top();
            ui.data_mut(|d| d.insert_temp(group_top_id(), top));
            add(ui);
        });
}

/// Where the card being laid out starts, so its first row knows it's first.
fn group_top_id() -> egui::Id {
    egui::Id::new("settings-group-top")
}

/// A row of a [`card`]: the setting's name, with what it does under it if
/// there's a `note`, and its control on the right. `key` tells rows apart.
fn row(
    ui: &mut egui::Ui,
    key: &str,
    title: impl Into<egui::WidgetText>,
    note: Option<&str>,
    control: impl FnOnce(&mut egui::Ui),
) {
    use egui::{Align, Layout, Rect, TextStyle, TextWrapMode, UiBuilder, Vec2, WidgetText, pos2, vec2};
    const PAD: Vec2 = vec2(14.0, 9.0);
    const GAP: f32 = 16.0;
    let p = theme::palette(ui);
    let full = ui.available_rect_before_wrap();
    let top = ui.cursor().top();
    let (left, right) = (full.left() + PAD.x, full.right() - PAD.x);
    let width = right - left;

    // The control is put at the right once its size is known: the first
    // time it's laid out after the text and measured, and that pass is
    // thrown away for another.
    let id = ui.id().with(("settings-row", key));
    let measured: Option<Vec2> = ui.data(|d| d.get_temp(id));
    let control_size = measured.unwrap_or(Vec2::ZERO);

    let wrap = (width - control_size.x - GAP).max(80.0);
    let title: WidgetText = title.into();
    let title = title.into_galley(ui, Some(TextWrapMode::Wrap), wrap, TextStyle::Body);
    let note = note.map(|n| {
        WidgetText::from(RichText::new(n).size(11.5).color(p.text_weak))
            .into_galley(ui, Some(TextWrapMode::Wrap), wrap, TextStyle::Body)
    });
    let text_height = title.size().y + note.as_ref().map_or(0.0, |n| n.size().y + 2.0);
    let height = text_height.max(control_size.y).max(ui.spacing().interact_size.y);
    let rect = Rect::from_min_max(pos2(full.left(), top), pos2(full.right(), top + height + 2.0 * PAD.y));
    let inner = rect.shrink2(vec2(0.0, PAD.y));

    let text_width = title.size().x.max(note.as_ref().map_or(0.0, |n| n.size().x));
    let control_left = match measured {
        Some(size) => right - size.x - 1.0,
        None => left + text_width + GAP,
    };
    let control_rect = Rect::from_min_max(pos2(control_left, inner.top()), pos2(right, inner.bottom()));
    let mut child = ui.new_child(UiBuilder::new().max_rect(control_rect).layout(Layout::left_to_right(Align::Center)));
    control(&mut child);
    let size = child.min_rect().size();
    if measured.is_none_or(|m| (m - size).length() > 0.5) {
        ui.data_mut(|d| d.insert_temp(id, size));
        ui.ctx().request_discard("settings row measured");
    }

    // The line between it and the row above, unless it's the first.
    let first = ui.data(|d| d.get_temp::<f32>(group_top_id())).is_some_and(|t| rect.top() <= t + 0.5);
    if !first {
        ui.painter().hline(rect.x_range(), rect.top(), egui::Stroke::new(1.0, p.divider));
    }
    let y = inner.center().y - text_height / 2.0;
    let text_color = if ui.is_enabled() { p.text } else { p.text_weak };
    let below = y + title.size().y + 2.0;
    ui.painter().galley(pos2(left, y), title, text_color);
    if let Some(note) = note {
        ui.painter().galley(pos2(left, below), note, p.text_weak);
    }
    ui.advance_cursor_after_rect(rect);
}

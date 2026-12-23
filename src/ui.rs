//! The window.

use std::{
    f32::consts::TAU,
    path::PathBuf,
    sync::mpsc::{Receiver, TryRecvError, channel},
    thread,
    time::{Duration, Instant},
};

use blitz_adblocker::{Error, List, Section, State, section};
use eframe::egui::{
    self, Align, CentralPanel, Color32, CursorIcon, FontData, FontDefinitions, FontFamily, FontId,
    Frame, IconData, Id, Layout, Margin, Rect, Response, RichText, Role, ScrollArea, Sense, Shape,
    Stroke, StrokeKind, TextEdit, Theme, Ui, UiBuilder, Vec2, ViewportBuilder, WidgetInfo,
    collapsing_header::CollapsingState, emath::easing, pos2, vec2,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::system;

const WINDOW: Color32 = Color32::from_rgb(0x1B, 0x1C, 0x1F);
const CARD: Color32 = Color32::from_rgb(0x24, 0x27, 0x2C);
const TRACK: Color32 = Color32::from_rgb(0x47, 0x4D, 0x56);
const TEXT: Color32 = Color32::from_rgb(0xF2, 0xF3, 0xF5);
const MUTED: Color32 = Color32::from_rgb(0xB3, 0xBA, 0xC2);
const GREEN: Color32 = Color32::from_rgb(0x2F, 0xD9, 0x5B);
const AMBER: Color32 = Color32::from_rgb(0xFF, 0xB0, 0x20);
/// A hairline on a card.
const LINE: Color32 = Color32::from_rgb(0x33, 0x37, 0x3D);
const RED: Color32 = Color32::from_rgb(0xFF, 0x7B, 0x6E);

const RECHECK: Duration = Duration::from_secs(2);
const ROW: f32 = 28.0;

// Seconds.
const HOVER: f32 = 0.12;
const SLIDE: f32 = 0.24;
/// The wave down the list: the delay from one row to the next, and the fade of each.
const WAVE_STEP: f32 = 0.022;
const WAVE_FADE: f32 = 0.2;

pub fn run(hosts: PathBuf) -> eframe::Result {
    let viewport = ViewportBuilder::default()
        .with_inner_size([460.0, 560.0])
        .with_min_inner_size([360.0, 380.0])
        .with_icon(icon());
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Blitz AdBlocker",
        options,
        Box::new(|context| {
            style(&context.egui_ctx);
            if let Ok(handle) = context.window_handle()
                && let RawWindowHandle::Win32(window) = handle.as_raw()
            {
                let rgb = |color: Color32| [color.r(), color.g(), color.b()];
                system::blend_title_bar(window.hwnd.get() as _, rgb(WINDOW), rgb(MUTED));
            }
            Ok(Box::new(App::new(hosts, &context.egui_ctx)))
        }),
    )
}

/// A change in progress. It waits on a UAC prompt, so it runs on a thread.
struct Job {
    on: bool,
    done: Receiver<Result<(), Error>>,
}

struct App {
    hosts: PathBuf,
    list: List,
    /// The download of a newer list, started when the window opens.
    download: Receiver<Result<List, Error>>,
    section: Result<Option<Section>, Error>,
    checked: Instant,
    job: Option<Job>,
    /// What was blocked before the last change, and when it changed.
    before: Option<Section>,
    changed: Option<Instant>,
    /// Kept after it is dismissed, so the text is still there while it slides shut.
    failure: String,
    failed: bool,
    /// What an update changes. Kept for the same reason.
    news: String,
    filter: String,
    animate: bool,
}

impl App {
    fn new(hosts: PathBuf, context: &egui::Context) -> Self {
        let (sender, download) = channel();
        let context = context.clone();
        thread::spawn(move || {
            let _ = sender.send(system::download_list());
            context.request_repaint();
        });
        Self {
            list: List::embedded(),
            download,
            section: section(&hosts),
            hosts,
            checked: Instant::now(),
            job: None,
            before: None,
            changed: None,
            failure: String::new(),
            failed: false,
            news: String::new(),
            filter: String::new(),
            animate: system::animations_enabled(),
        }
    }

    fn refresh(&mut self) {
        let now = section(&self.hosts);
        let same = match (&now, &self.section) {
            (Ok(now), Ok(old)) => now == old,
            (Err(_), Err(_)) => true,
            _ => false,
        };
        let old = std::mem::replace(&mut self.section, now);
        if !same {
            self.before = old.unwrap_or_default();
            self.changed = Some(Instant::now());
        }
        self.checked = Instant::now();
        self.animate = system::animations_enabled();
    }

    fn start(&mut self, on: bool, context: &egui::Context) {
        let (sender, done) = channel();
        let (hosts, context) = (self.hosts.clone(), context.clone());
        let list = on.then(|| self.list.clone());
        self.failed = false;
        self.job = Some(Job { on, done });
        thread::spawn(move || {
            let _ = sender.send(system::apply(&hosts, list.as_ref()));
            context.request_repaint();
        });
    }

    fn fail(&mut self, text: String) {
        self.failure = text;
        self.failed = true;
    }

    fn poll(&mut self) {
        // Without a connection the list we have still works, so a failure is silent.
        if let Ok(Ok(list)) = self.download.try_recv()
            && list.version >= self.list.version
        {
            self.list = list;
        }
        let result = match &self.job {
            Some(job) => job.done.try_recv(),
            None => {
                // Notice edits made outside this window.
                if self.checked.elapsed() >= RECHECK {
                    self.refresh();
                }
                return;
            }
        };
        match result {
            Err(TryRecvError::Empty) => return,
            Ok(Ok(())) => {}
            Ok(Err(error)) => self.fail(format!("Nothing was changed. {error}")),
            Err(_) => self.fail("The change stopped unexpectedly.".into()),
        }
        self.job = None;
        self.refresh();
    }

    fn seconds(&self, seconds: f32) -> f32 {
        if self.animate { seconds } else { 0.0 }
    }

    /// How far a change has got, from 0 to 1, for something that starts `delay` seconds in.
    fn progress(&self, ui: &Ui, delay: f32) -> f32 {
        let Some(changed) = self.changed.filter(|_| self.animate) else {
            return 1.0;
        };
        let progress = (changed.elapsed().as_secs_f32() - delay) / WAVE_FADE;
        if progress < 1.0 {
            ui.ctx().request_repaint();
        }
        easing::cubic_out(progress.clamp(0.0, 1.0))
    }

    /// The card with the switch.
    fn status(&mut self, ui: &mut Ui) {
        let section = self.section.as_ref();
        let state = section.map(|section| State::of(section.as_ref(), &self.list));
        let (color, title, detail) = match &state {
            Ok(State::On { count } | State::Outdated { count, .. }) => (
                TEXT,
                "Ads are blocked",
                format!("{count} ad hosts are blocked. Restart Blitz if ads are still showing."),
            ),
            Ok(State::Off) => (
                TEXT,
                "Ads are not blocked",
                "Turn on blocking to stop Blitz from loading ads.".into(),
            ),
            Err(error) => (AMBER, "Can't read the block status", error.to_string()),
        };
        let readable = state.is_ok();
        let outdated = matches!(state, Ok(State::Outdated { .. }));
        if let Ok(State::Outdated { missing, extra, .. }) = state {
            self.news = news(missing, extra);
        }
        let is_on = readable && !matches!(state, Ok(State::Off));
        let fade = self.progress(ui, 0.0);
        let mut request = None;

        card(ui, |ui| {
            ui.horizontal(|ui| {
                let text = vec2(ui.available_width() - SWITCH.x - 20.0, 68.0);
                ui.allocate_ui_with_layout(text, Layout::top_down(Align::Min), |ui| {
                    ui.set_min_size(text);
                    ui.multiply_opacity(fade);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let title =
                        egui::Label::new(RichText::new(title).font(semibold(19.0)).color(color));
                    // Center both lines against the switch.
                    let body = egui::TextStyle::Body.resolve(ui.style());
                    let detail = ui.painter().layout(detail, body, MUTED, text.x);
                    let height = ui.fonts_mut(|fonts| fonts.row_height(&semibold(19.0)));
                    ui.add_space(((text.y - height - 4.0 - detail.size().y) / 2.0).max(0.0));
                    ui.add(title);
                    ui.label(detail);
                });
                ui.add_space(ui.available_width() - SWITCH.x);
                if readable {
                    let on = self.job.as_ref().map_or(is_on, |job| job.on);
                    if self.switch(ui, on).clicked() {
                        request = Some(!is_on);
                    }
                }
            });
            self.reveal(ui, "update", outdated, |ui, app| {
                if app.update_row(ui).clicked() {
                    request = Some(true);
                }
            });
            self.reveal(ui, "failure", self.failed, |ui, app| {
                ui.add_space(12.0);
                ui.label(RichText::new(&app.failure).color(RED));
            });
        });
        if let Some(on) = request
            && self.job.is_none()
        {
            self.start(on, ui.ctx());
        }
    }

    /// Slides content open and shut.
    fn reveal(&mut self, ui: &mut Ui, id: &str, open: bool, add: impl FnOnce(&mut Ui, &mut Self)) {
        ui.scope(|ui| {
            ui.style_mut().animation_time = self.seconds(SLIDE);
            let mut state = CollapsingState::load_with_default_open(ui.ctx(), Id::unique(id), open);
            state.set_open(open);
            let openness = state.openness(ui.ctx());
            state.show_body_unindented(ui, |ui| {
                ui.multiply_opacity(openness);
                ui.set_width(ui.available_width());
                if !open {
                    ui.disable();
                }
                add(ui, self);
            });
        });
    }

    fn switch(&self, ui: &mut Ui, on: bool) -> Response {
        let waiting = self.job.is_some();
        let (rect, response) = ui.allocate_exact_size(SWITCH, Sense::click());
        response
            .widget_info(|| WidgetInfo::selected(Role::Switch, !waiting, on, "Block ads in Blitz"));
        let context = ui.ctx();
        let animate = |part: &str, value, seconds| {
            let id = response.id.with(part);
            let seconds = self.seconds(seconds);
            context.animate_bool_with_time_and_easing(id, value, seconds, easing::cubic_out)
        };
        let position = animate("on", on, SLIDE);
        let hover = animate("hover", response.hovered() && !waiting, HOVER);
        let press = animate(
            "press",
            response.is_pointer_button_down_on() || waiting,
            HOVER,
        );
        let wait = animate("wait", waiting, SLIDE);

        let radius = rect.height() / 2.0;
        let track = TRACK
            .lerp_to_gamma(GREEN, position * (1.0 - 0.55 * wait))
            .lerp_to_gamma(TEXT, 0.1 * hover);
        let painter = ui.painter();
        painter.rect_filled(rect, radius, track);
        focus_ring(ui, &response, rect, radius);

        // The thumb stretches a little while held, towards the side it will move to.
        let inset = 4.0;
        let height = rect.height() - 2.0 * inset;
        let width = height + 6.0 * press;
        let travel = rect.width() - 2.0 * inset - width;
        let left = rect.left() + inset + travel * position;
        let thumb = Rect::from_min_size(pos2(left, rect.top() + inset), vec2(width, height));
        painter.rect_filled(
            thumb.translate(vec2(0.0, 1.5)),
            height / 2.0,
            Color32::from_black_alpha(50),
        );
        painter.rect_filled(thumb, height / 2.0, TEXT);

        if wait > 0.0 {
            let turn = if self.animate {
                context.request_repaint();
                ui.input(|input| (input.time % 0.9 / 0.9) as f32 * TAU)
            } else {
                0.0
            };
            let arc = (0..=20)
                .map(|step| {
                    let angle = turn + step as f32 / 20.0 * TAU * 0.7;
                    thumb.center() + 6.0 * Vec2::angled(angle)
                })
                .collect();
            let stroke = Stroke::new(2.0, WINDOW.gamma_multiply(wait));
            painter.add(Shape::line(arc, stroke));
        }
        if waiting {
            response
        } else {
            response.on_hover_cursor(CursorIcon::PointingHand)
        }
    }

    /// A quiet line at the bottom of the card, with one small button.
    fn update_row(&self, ui: &mut Ui) -> Response {
        ui.add_space(14.0);
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().rect_filled(line, 0.0, LINE);
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(
                    RichText::new("New blocklist")
                        .font(semibold(14.0))
                        .color(TEXT),
                );
                ui.label(&self.news);
            });
            ui.add_space(ui.available_width() - PILL.x);
            self.update_button(ui)
        })
        .inner
    }

    fn update_button(&self, ui: &mut Ui) -> Response {
        let (rect, response) = ui.allocate_exact_size(PILL, Sense::click());
        let enabled = self.job.is_none() && ui.is_enabled();
        response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, "Update blocklist"));
        let animate = |part: &str, value| {
            let (id, seconds) = (response.id.with(part), self.seconds(HOVER));
            ui.ctx().animate_bool_with_time(id, value, seconds)
        };
        let hover = animate("hover", response.hovered() && enabled);
        let press = animate("press", response.is_pointer_button_down_on() && enabled);
        let ready = animate("ready", enabled);
        let fill = GREEN
            .gamma_multiply(0.16 + 0.12 * hover - 0.06 * press)
            .gamma_multiply(0.4 + 0.6 * ready);
        let radius = rect.height() / 2.0;
        ui.painter().rect_filled(rect, radius, fill);
        focus_ring(ui, &response, rect, radius);
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Update",
            semibold(14.0),
            GREEN.gamma_multiply(0.5 + 0.5 * ready),
        );
        if enabled {
            response.on_hover_cursor(CursorIcon::PointingHand)
        } else {
            response
        }
    }

    fn search(&mut self, ui: &mut Ui) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
        let background = ui.painter().add(Shape::Noop);
        let field = Rect::from_min_max(rect.min + vec2(36.0, 0.0), rect.max - vec2(12.0, 0.0));
        let response = ui.put(
            field,
            TextEdit::singleline(&mut self.filter)
                .hint_text(RichText::new("Search the blocklist").color(MUTED))
                .frame(Frame::NONE)
                .align(egui::Align2::LEFT_CENTER)
                .margin(Margin::ZERO)
                .min_size(field.size())
                .text_color(TEXT),
        );
        let (id, seconds) = (response.id.with("focus"), self.seconds(HOVER));
        let focus = ui
            .ctx()
            .animate_bool_with_time(id, response.has_focus(), seconds);
        ui.painter().set(
            background,
            egui::epaint::RectShape::new(
                rect,
                10.0,
                WINDOW,
                Stroke::new(1.5, GREEN.gamma_multiply(focus)),
                StrokeKind::Inside,
            ),
        );
        let center = pos2(rect.left() + 18.0, rect.center().y - 1.0);
        let stroke = Stroke::new(1.6, MUTED.lerp_to_gamma(TEXT, focus));
        ui.painter().circle_stroke(center, 5.0, stroke);
        let handle = [center + vec2(3.7, 3.7), center + vec2(7.5, 7.5)];
        ui.painter().line_segment(handle, stroke);
    }

    fn list(&mut self, ui: &mut Ui) {
        self.search(ui);
        ui.add_space(8.0);
        let filter = self.filter.trim().to_lowercase();
        let hosts = self.list.hosts.iter();
        let hosts: Vec<_> = hosts.filter(|host| host.contains(&filter)).collect();
        if hosts.is_empty() {
            ui.centered_and_justified(|ui| ui.label("No blocked host matches."));
            return;
        }
        let nothing = None;
        let now = self.section.as_ref().unwrap_or(&nothing);
        let level = |section: &Option<Section>, host: &str| {
            let blocked = section.as_ref().is_some_and(|s| s.hosts.contains(host));
            if blocked { 1.0 } else { 0.0 }
        };
        ui.spacing_mut().item_spacing.y = 0.0;
        ScrollArea::vertical()
            .auto_shrink(false)
            .show_rows(ui, ROW, hosts.len(), |ui, rows| {
                for (line, host) in hosts[rows].iter().enumerate() {
                    let size = vec2(ui.available_width(), ROW);
                    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                    let dot = pos2(rect.left() + 18.0, rect.center().y);
                    let wave = self.progress(ui, line as f32 * WAVE_STEP);
                    let lit = egui::lerp(level(&self.before, host)..=level(now, host), wave);
                    let painter = ui.painter();
                    painter.circle_stroke(dot, 3.5, Stroke::new(1.5, TRACK));
                    painter.circle_filled(dot, 4.25 * lit, GREEN);
                    let text = pos2(rect.left() + 36.0, rect.center().y);
                    let text = Rect::from_min_max(pos2(text.x, rect.top()), rect.max);
                    let color = MUTED.lerp_to_gamma(TEXT, lit);
                    ui.scope_builder(
                        UiBuilder::new()
                            .max_rect(text)
                            .layout(Layout::left_to_right(Align::Center)),
                        |ui| {
                            let label = egui::Label::new(RichText::new(*host).color(color));
                            ui.add(label.truncate())
                        },
                    );
                }
            });
    }

    fn footer(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            let link = ui.link("Show hosts file");
            if link.clicked()
                && let Err(error) = system::show_in_explorer(&self.hosts)
            {
                self.fail(format!("Explorer did not open. {error}"));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(4.0);
                ui.label(concat!("v", env!("CARGO_PKG_VERSION")));
            });
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.poll();
        ui.ctx().request_repaint_after(RECHECK);

        let margin = Margin {
            left: 16,
            right: 16,
            top: 8,
            bottom: 14,
        };
        let frame = Frame::new().fill(WINDOW).inner_margin(margin);
        CentralPanel::default().frame(frame).show(ui, |ui| {
            self.status(ui);
            ui.add_space(12.0);
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                self.footer(ui);
                ui.add_space(12.0);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    let card = Frame::new().fill(CARD).corner_radius(14).inner_margin(10);
                    card.show(ui, |ui| self.list(ui));
                });
            });
        });
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        WINDOW.to_normalized_gamma_f32()
    }
}

const SWITCH: Vec2 = vec2(62.0, 36.0);
const PILL: Vec2 = vec2(84.0, 34.0);

fn news(missing: usize, extra: usize) -> String {
    let hosts = |count| if count == 1 { "host" } else { "hosts" };
    match (missing, extra) {
        (missing, 0) => format!("Adds {missing} {}", hosts(missing)),
        (0, extra) => format!("Removes {extra} {}", hosts(extra)),
        _ => format!("Adds {missing} {}, removes {extra}", hosts(missing)),
    }
}

fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let frame = Frame::new().fill(CARD).corner_radius(14).inner_margin(18);
    frame.show(ui, |ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.set_width(ui.available_width());
        add(ui);
    });
}

fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: f32) {
    if response.has_focus() {
        let stroke = Stroke::new(2.0, TEXT);
        ui.painter()
            .rect_stroke(rect.expand(3.0), radius + 3.0, stroke, StrokeKind::Middle);
    }
}

fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

fn style(context: &egui::Context) {
    // Segoe UI ships with Windows. Without it, egui's own font is used.
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    for (family, name, file) in [
        (FontFamily::Proportional, "regular", "segoeui.ttf"),
        (
            FontFamily::Name("semibold".into()),
            "semibold",
            "seguisb.ttf",
        ),
    ] {
        let mut names = fallback.clone();
        if let Ok(data) = std::fs::read(format!(r"C:\Windows\Fonts\{file}")) {
            let data = FontData::from_owned(data);
            fonts.font_data.insert(name.into(), data.into());
            names.insert(0, name.into());
        }
        fonts.families.insert(family, names);
    }
    context.set_fonts(fonts);
    context.set_theme(Theme::Dark);
    context.all_styles_mut(|style| {
        for (kind, font) in &mut style.text_styles {
            if *kind == egui::TextStyle::Body {
                font.size = 14.0;
            }
        }
        let visuals = &mut style.visuals;
        visuals.panel_fill = WINDOW;
        visuals.hyperlink_color = MUTED;
        visuals.widgets.noninteractive.fg_stroke.color = MUTED;
        visuals.selection.bg_fill = GREEN.gamma_multiply(0.35);
        visuals.selection.stroke = Stroke::new(1.0, TEXT);
        visuals.text_cursor.stroke.color = GREEN;
    });
}

fn icon() -> IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
        .expect("assets/icon.png is a valid PNG")
}

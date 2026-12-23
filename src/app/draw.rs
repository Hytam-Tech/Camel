//! Drawing that is not a page: the closed pill (art, lyric line, clock, battery ring), the tab bar and the toast.

use crate::app::{GROUPS, MAIN_TABS, Notch, Tab, ToastIcon, group_of, tab_icon, tab_label, tab_name};
use crate::prelude::*;
use crate::{media, update};
use chrono::Local;

impl Notch {
    pub(crate) fn accent(&self) -> Color32 {
        self.art_tex.as_ref().map_or(Color32::from_gray(200), |a| a.2)
    }

    /// Orange while focusing, green during a break.
    pub(crate) fn phase_color(&self) -> Color32 {
        if self.focus.phase() == crate::focus::Phase::Focus { ORANGE } else { GREEN }
    }

    pub(crate) fn dots_active(&self) -> bool {
        let s = &self.monitor.stats;
        self.settings.privacy_dots && (s.mic || s.cam)
    }

    pub(crate) fn draw_compact(&self, ui: &mut egui::Ui, rect: Rect, m: &media::State, a: f32) {
        if self.settings.minimal {
            return;
        }
        let p = ui.painter().clone();
        let half = rect.width() / 2.0;
        // the first row: cover, clock and equalizer; a lyric line gets a row of its own below
        let c = pos2(rect.center().x, rect.top() + PILL_H / 2.0);
        let art = Rect::from_center_size(pos2(c.x - half + 21.0, c.y), Vec2::splat(22.0));
        match &self.art_tex {
            Some((_, tex, _)) => egui::Image::new(tex).corner_radius(5).tint(fade(Color32::WHITE, a)).paint_at(ui, art),
            None => {
                p.rect_filled(art, 5.0, fade(fill(16), a));
                ui::music_note(&p, art.center(), fade(GRAY, a), 0.8);
            }
        }
        if let Some((_, tex)) = &self.logo_tex {
            egui::Image::new(tex).tint(fade(Color32::WHITE, a)).paint_at(ui, Rect::from_center_size(art.right_bottom() - vec2(2.0, 2.0), Vec2::splat(11.0)));
        }
        if self.settings.readings {
            let s = &self.monitor.stats;
            let x = art.right() + GAP;
            for (dy, text) in [(-6.0, format!("CPU {:.0}%", s.cpu)), (6.0, format!("RAM {:.0}%", s.ram))] {
                p.text(pos2(x, c.y + dy), Align2::LEFT_CENTER, text, font(9.5), fade(GRAY, a));
            }
        }
        let time = ui.input(|i| i.time) as f32;
        ui::equalizer(&p, pos2(c.x + half - 23.0, c.y), 4, m.playing, time, fade(self.accent(), a), 15.0);
        // a Claude Code session that works breathes beside the equalizer; one that waits for you stays orange
        if self.settings.agents
            && let Some(status) = self.agents.attention()
        {
            let (col, glow) = match status {
                crate::agents::Status::Waiting => (ORANGE, 1.0),
                _ => {
                    p.ctx().request_repaint_after(Duration::from_millis(33));
                    (self.accent(), 0.5 + 0.5 * (time * 4.0).sin().abs())
                }
            };
            // beside the download arrow, when there is one
            let slot = if self.downloads.active().is_empty() { 17.0 } else { 33.0 };
            p.circle_filled(pos2(c.x + half - 23.0 - slot, c.y), 3.0, fade(col, a * glow));
        }
        // a download that is arriving: an arrow that bobs
        if self.settings.downloads && !self.downloads.active().is_empty() {
            p.ctx().request_repaint_after(Duration::from_millis(33));
            let at = pos2(c.x + half - 23.0 - 17.0, c.y + 1.2 * (time * 5.0).sin());
            ui::scaled(&p, at, 0.6, || ui::icon_download(&p, at, fade(GREEN, a)));
        }

        if !self.dots_active() {
            let running = self.focus.running();
            let (text, color) = if running {
                let left = self.focus.remaining(Instant::now()).as_secs_f32().ceil() as u64;
                (format!("{:02}:{:02}", left / 60, left % 60), self.phase_color())
            } else {
                (clock_text(&Local::now(), self.h24), Color32::WHITE.gamma_multiply(0.9))
            };
            let galley = p.layout_no_wrap(text, bold(12.0), fade(color, a));
            let half_w = galley.size().x / 2.0;
            p.galley(pos2(c.x - half_w, c.y - galley.size().y / 2.0), galley, color);
            let mut left = c.x - half_w - 8.0;
            if let crate::weather::Status::Ready(w) = self.weather.status() {
                let temp = p.layout_no_wrap(format!("{:.0}°", w.temp), font(11.0), fade(GRAY, a));
                let width = temp.size().x;
                p.galley(pos2(left - width, c.y - temp.size().y / 2.0), temp, GRAY);
                left -= width + 6.0;
            }
            if self.awake {
                let sun = pos2(left - 4.0, c.y);
                ui::scaled(&p, sun, 0.6, || ui::icon_sun(&p, sun, fade(Color32::from_rgb(255, 214, 10), a)));
            }
            // a ring beside the clock: the session while the timer runs, otherwise the battery
            let ring = if running {
                Some((self.focus.progress(Instant::now()), self.phase_color()))
            } else {
                self.monitor.stats.battery.map(|b| {
                    (
                        f32::from(b) / 100.0,
                        if self.monitor.stats.charging || b > 20 {
                            GREEN
                        } else if b > 15 {
                            ORANGE
                        } else {
                            RED
                        },
                    )
                })
            };
            if let Some((frac, col)) = ring {
                ui::ring(&p, pos2(c.x + half_w + 12.0, c.y), 5.5, frac, fade(col, a), fade(fill(30), a));
            }
        }
        let s = &self.monitor.stats;
        if self.dots_active() {
            let mut x = c.x - if s.mic && s.cam { 7.0 } else { 0.0 };
            for (on, col) in [(s.mic, GREEN), (s.cam, ORANGE)] {
                if on {
                    p.circle_filled(pos2(x, c.y), 3.5, fade(col, a));
                    x += 14.0;
                }
            }
        }
        self.draw_lyric_row(&p, rect, m, a);
    }

    /// While a song with synced lyrics plays, its current line is shown under the clock. The notch grows to fit the line;
    /// a line wider than the notch wraps onto more rows and the notch grows taller. `lyric_w` and `lyric_h` tell the window
    /// how big that is, 0 when there is no line.
    fn draw_lyric_row(&self, p: &egui::Painter, rect: Rect, m: &media::State, a: f32) {
        let shift = self.settings.lyric_offset(&m.track_key());
        // a plugin may use the row while no lyric line is shown
        let lyric = m.lyric_line(shift).filter(|_| self.settings.lyrics).map(str::to_owned);
        let Some(line) = lyric.or_else(|| self.plugins.pill()) else {
            self.lyric_w.set(0.0);
            self.lyric_h.set(0.0);
            return;
        };
        let line = crate::widgets::clean_text(&line);
        // PLACEHOLDER: the colour is chosen when the galley is painted, so each line can fade by itself
        let white = Color32::PLACEHOLDER;
        let room = LYRIC_MAX_W - LYRIC_PAD;
        let galley = crate::widgets::wrap_centered(p, line.clone(), bold(12.5), white, room);
        // The notch grows at once for a longer line. A shorter line shrinks it only after 1.5 s, and only when it is clearly
        // smaller (24 px or a whole row), so alternating long and short lines do not make it breathe on every change. The
        // spring then takes it to the new size smoothly.
        let need = (galley.size().x + LYRIC_PAD, galley.size().y + 8.0);
        let (hw, hh, since) = self.lyric_hold.get();
        let hold = if need.0 > hw || need.1 > hh {
            (hw.max(need.0), hh.max(need.1), Instant::now())
        } else if since.elapsed() > Duration::from_millis(1500) && (hw - need.0 > 24.0 || hh - need.1 > 4.0) {
            (need.0, need.1, Instant::now())
        } else {
            (hw, hh, since)
        };
        self.lyric_hold.set(hold);
        self.lyric_w.set(hold.0);
        self.lyric_h.set(hold.1);
        // The lines scroll like a reel: the old one leaves upwards while the new one comes in from below. The two are always
        // one travel distance apart, and that is more than the taller of them, so they never touch. The text is clipped to the
        // lyric row, so the old line slides away under the clock row instead of drawing over it.
        let (t, before) = {
            let mut last = self.lyric_last.borrow_mut();
            if last.0 != line {
                *last = (line, last.0.clone(), Instant::now());
            }
            ((last.2.elapsed().as_secs_f32() / 0.4).clamp(0.0, 1.0), last.1.clone())
        };
        let top = rect.top() + PILL_H - 2.0;
        let q = p.with_clip_rect(Rect::from_min_max(pos2(rect.left(), top), pos2(rect.right(), rect.bottom())));
        // ease in and out: the scroll starts and stops softly, with no jolt where the new line lands
        let ease = t * t * (3.0 - 2.0 * t);
        let old = (t < 1.0 && !before.is_empty()).then(|| crate::widgets::wrap_centered(p, before, bold(12.5), white, room));
        let travel = old.as_ref().map_or(0.0, |o| o.size().y).max(galley.size().y) + 4.0;
        if t < 1.0 {
            p.ctx().request_repaint();
        }
        if let Some(old) = old {
            q.galley(pos2(rect.center().x - old.rect.center().x, top - travel * ease), old, fade(Color32::WHITE, (1.0 - ease) * a));
        }
        // The text keeps its final layout while the notch springs to its size and is clipped by it. A longer line would be
        // revealed bit by bit as the notch widens, so the line only fades in as far as the notch has grown to hold it.
        let grown = (self.shape.width() / rect.width()).min(self.shape.height() / rect.height());
        let room_for_text = ((grown - 0.8) / 0.2).clamp(0.0, 1.0);
        if room_for_text < 1.0 {
            p.ctx().request_repaint();
        }
        let fresh = (if t < 1.0 { ease } else { 1.0 }) * room_for_text;
        q.galley(pos2(rect.center().x - galley.rect.center().x, top + travel * (1.0 - ease)), galley, fade(Color32::WHITE, fresh * a));
    }

    /// Version number next to Quit. It turns into an Update button when a newer release was found.
    fn draw_version(&mut self, ui: &mut egui::Ui, right_center: egui::Pos2, a: f32) {
        let p = ui.painter().clone();
        let status = self.updater.status();
        let version = format!("v{}", update::VERSION);
        let (label, color, tip) = match &status {
            update::Status::Available(r) => {
                let pill = Rect::from_center_size(pos2(right_center.x - 22.0, right_center.y), vec2(44.0, 18.0));
                let resp = hit(ui, "update", pill).on_hover_text(format!("Install Camel {} and restart", r.version));
                p.rect_filled(pill, 9.0, fade(accent_color().gamma_multiply(if resp.hovered() { 1.0 } else { 0.8 }), a));
                p.text(pill.center(), Align2::CENTER_CENTER, "Update", bold(11.0), fade(Color32::WHITE, a));
                if resp.clicked() {
                    self.update_action();
                }
                return;
            }
            update::Status::Checking => ("Checking".to_owned(), DIM, "Looking for a newer version".to_owned()),
            update::Status::Installing => ("Installing".to_owned(), DIM, "Camel restarts when it is done".to_owned()),
            update::Status::Failed(e) => (version, ORANGE, format!("Update failed: {e}. Click to retry")),
            _ => (version, DIM, "Click to check for updates".to_owned()),
        };
        let galley = p.layout_no_wrap(label, font(10.5), fade(color, a));
        let area = Rect::from_min_size(pos2(right_center.x - galley.size().x - 4.0, right_center.y - 9.0), vec2(galley.size().x + 8.0, 18.0));
        let resp = hit(ui, "version", area).on_hover_text(tip);
        let col = if resp.hovered() { Color32::WHITE } else { color };
        p.galley(pos2(area.left() + 4.0, right_center.y - galley.size().y / 2.0), galley, fade(col, a));
        if resp.clicked() {
            self.update_action();
        }
    }

    pub(crate) fn draw_toast(&self, ui: &mut egui::Ui, rect: Rect, a: f32) {
        let Some(t) = &self.toast else { return };
        let p = ui.painter().clone();
        let o = rect.min;
        let icon = Rect::from_center_size(pos2(o.x + 26.0, o.y + TOAST.y / 2.0), Vec2::splat(28.0));
        let (bg, glyph): (Color32, fn(&egui::Painter, egui::Pos2, Color32)) = match t.icon {
            ToastIcon::Clipboard => (accent_color(), ui::icon_clipboard),
            ToastIcon::Awake => (GREEN, ui::icon_sun),
            ToastIcon::Volume => (accent_color(), ui::icon_speaker),
            ToastIcon::Timer => (ORANGE, ui::icon_timer),
            ToastIcon::Apps => (accent_color(), ui::icon_app),
            ToastIcon::Keyboard => (Color32::from_rgb(94, 92, 230), ui::icon_keyboard),
            ToastIcon::Online => (GREEN, ui::icon_wifi),
            ToastIcon::Offline => (RED, ui::icon_wifi),
            ToastIcon::Battery => (GREEN, ui::icon_battery),
            ToastIcon::BatteryLow => (RED, ui::icon_battery),
            ToastIcon::Agent => (accent_color(), ui::icon_agent),
            ToastIcon::Download => (GREEN, ui::icon_download),
        };
        ui::tile(&p, icon, fade(bg, a));
        glyph(&p, icon.center(), fade(Color32::WHITE, a));
        let clip = Rect::from_x_y_ranges(o.x + 48.0..=o.x + TOAST.x - 16.0, o.y..=o.y + TOAST.y);
        let q = p.with_clip_rect(clip);
        q.text(pos2(o.x + 48.0, o.y + 7.0), Align2::LEFT_TOP, &t.title, bold(12.0), fade(Color32::WHITE, a));
        if let Some(l) = t.level {
            q.text(pos2(o.x + TOAST.x - 16.0, o.y + 7.0), Align2::RIGHT_TOP, &t.body, font(11.0), fade(GRAY, a));
            let track = Rect::from_min_size(o + vec2(48.0, 28.0), vec2(TOAST.x - 48.0 - 16.0, 6.0));
            p.rect_filled(track, 3.0, fade(fill(30), a));
            p.rect_filled(Rect::from_min_size(track.min, vec2(track.width() * l.clamp(0.0, 1.0), 6.0)), 3.0, fade(Color32::WHITE, a));
        } else {
            q.text(pos2(o.x + 48.0, o.y + 23.0), Align2::LEFT_TOP, &t.body, font(11.0), fade(GRAY, a));
        }
    }

    pub(crate) fn draw_open(&mut self, ui: &mut egui::Ui, rect: Rect, m: &media::State, a: f32) {
        let p = ui.painter().clone();
        let o = rect.min;
        let time = ui.input(|i| i.time) as f32;

        // The tab bar: four groups. A closed group is its first page's icon; the chosen group opens to show its pages and
        // the page you are on shows its name.
        let names: Vec<_> = MAIN_TABS.iter().map(|t| p.layout_no_wrap(tab_name(*t).to_owned(), bold(11.0), Color32::WHITE)).collect();
        let speed = if self.reduce_motion { 0.0 } else { 0.18 };
        let chosen_group = group_of(self.tab);
        let group_ids: Vec<usize> = MAIN_TABS.iter().map(|t| group_of(*t).unwrap_or(0)).collect();
        // each tab eases between hidden, icon and icon with name; a linear slide looks mechanical
        let ease_out = egui::emath::easing::cubic_out;
        let widths: Vec<f32> = MAIN_TABS
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let g = group_ids[i];
                let visible = Some(g) == chosen_group || GROUPS[g].1[0] == *t;
                let id = ui.scope_id().with(("tab", i));
                let shown = ui.ctx().animate_bool_with_time_and_easing(id.with("shown"), visible, speed, ease_out);
                let named = ui.ctx().animate_bool_with_time_and_easing(id.with("named"), self.tab == *t, speed, ease_out);
                shown * (TAB_W + named * (tab_open_w(names[i].size().x) - TAB_W))
            })
            .collect();
        let offsets = tab_offsets(&widths, &group_ids);
        let last = MAIN_TABS.len() - 1;
        let track_h = TAB_PILL_H + 2.0 * TAB_INSET;
        let track = Rect::from_min_size(o + vec2(12.0, 16.0 - track_h / 2.0), vec2(offsets[last] + widths[last] + 2.0 * TAB_INSET, track_h));
        p.rect_filled(track, track_h / 2.0, fade(fill(14), a));
        let tab_rect = |i: usize| Rect::from_min_size(track.min + vec2(TAB_INSET + offsets[i], TAB_INSET), vec2(widths[i], TAB_PILL_H));
        if let Some(g) = chosen_group {
            let members: Vec<usize> = (0..MAIN_TABS.len()).filter(|i| group_ids[*i] == g).collect();
            let (first, end) = (tab_rect(members[0]), tab_rect(*members.last().unwrap_or(&0)));
            p.rect_filled(Rect::from_min_max(first.min, end.max).expand2(vec2(1.0, 0.0)), TAB_PILL_H / 2.0, fade(fill(22), a));
        }
        for (_, pages) in GROUPS.iter().skip(1) {
            let first = MAIN_TABS.iter().position(|t| *t == pages[0]).unwrap_or(0);
            let x = tab_rect(first).left() - GROUP_GAP / 2.0;
            p.line_segment([pos2(x, track.top() + 8.0), pos2(x, track.bottom() - 8.0)], Stroke::new(1.0, fade(fill(30), a)));
        }
        for (i, tab) in MAIN_TABS.iter().enumerate() {
            if widths[i] < 2.0 {
                continue;
            }
            let r = tab_rect(i);
            let g = group_ids[i];
            let in_open_group = Some(g) == chosen_group;
            let tip = if in_open_group { tab_label(*tab).to_owned() } else { format!("{}: {}", GROUPS[g].0, tab_label(self.group_last[g])) };
            let resp = hit(ui, &format!("tab{i}"), r).on_hover_text(tip);
            let chosen = self.tab == *tab;
            if chosen {
                p.rect_filled(r, TAB_PILL_H / 2.0, fade(accent_color().gamma_multiply(0.30), a));
            } else if resp.hovered() {
                p.rect_filled(r, TAB_PILL_H / 2.0, fade(fill(20), a));
            }
            let col = if chosen {
                accent_color()
            } else if resp.hovered() {
                Color32::WHITE
            } else {
                GRAY
            };
            let icon_at = pos2(r.left() + TAB_W / 2.0, r.center().y);
            ui::scaled(&p, icon_at, ui::icon_fit(TAB_PILL_H), || tab_icon(*tab)(&p, icon_at, fade(col, a)));
            let open = ((widths[i] - TAB_W) / (tab_open_w(names[i].size().x) - TAB_W)).clamp(0.0, 1.0);
            if open > 0.05 {
                let text_at = pos2(r.left() + TAB_W - GAP_S + 2.0, r.center().y - names[i].size().y / 2.0);
                p.with_clip_rect(r).galley(text_at, names[i].clone(), fade(accent_color(), a * open * open));
            }
            if resp.clicked() {
                // a closed group returns to the page you last had open in it
                self.tab = if in_open_group { *tab } else { self.group_last[g] };
            }
        }
        let right = o.x + OPEN_W - 14.0;
        let gear = Rect::from_center_size(pos2(right - 2.0, o.y + 16.0), vec2(24.0, 22.0));
        let g = hit(ui, "gear", gear);
        let on = self.tab == Tab::Settings;
        if on || g.hovered() {
            p.rect_filled(gear, 12.0, if on { fade(accent_color().gamma_multiply(0.30), a) } else { fade(fill(24), a) });
        }
        ui::scaled(&p, gear.center(), ui::icon_fit(gear.height()), || {
            ui::icon_gear(
                &p,
                gear.center(),
                fade(
                    if on {
                        accent_color()
                    } else if g.hovered() {
                        Color32::WHITE
                    } else {
                        GRAY
                    },
                    a,
                ),
            )
        });
        if g.clicked() {
            self.tab = if on { Tab::Media } else { Tab::Settings };
        }

        if on {
            let q = Rect::from_center_size(pos2(right - 44.0, o.y + 16.0), vec2(46.0, 18.0));
            let r = hit(ui, "quit", q);
            p.rect_filled(q, 9.0, fade(RED.gamma_multiply(if r.hovered() { 0.38 } else { 0.24 }), a));
            p.text(q.center(), Align2::CENTER_CENTER, "Quit", bold(11.0), fade(RED, a));
            if r.clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            self.draw_version(ui, pos2(q.left() - GAP, q.center().y), a);
        } else {
            let s = &self.monitor.stats;
            let dots = self.settings.privacy_dots && (s.mic || s.cam);
            let mut x = right - 28.0;
            if let Some(b) = s.battery {
                ui::battery_gauge(&p, pos2(x - 24.0, o.y + 16.0), b, s.charging, a);
                p.text(pos2(x - 31.0, o.y + 16.0), Align2::RIGHT_CENTER, format!("{b}%"), bold(12.0), fade(Color32::WHITE, a));
                x -= 76.0;
            } else if !dots {
                p.text(pos2(x, o.y + 10.0), Align2::RIGHT_CENTER, format!("CPU {:.0}%", s.cpu), font(9.5), fade(GRAY, a));
                p.text(pos2(x, o.y + 22.0), Align2::RIGHT_CENTER, format!("RAM {:.0}%", s.ram), font(9.5), fade(GRAY, a));
            }
            for (on, col, is_mic) in [(s.mic, GREEN, true), (s.cam, ORANGE, false)] {
                if dots && on {
                    if is_mic {
                        ui::icon_mic(&p, pos2(x, o.y + 16.0), fade(col, a));
                    } else {
                        p.circle_filled(pos2(x, o.y + 16.0), 4.0, fade(col, a));
                    }
                    x -= 20.0;
                }
            }
        }

        // page content fades in after a tab switch, starting in the frame of the click
        self.sync_tab();
        let ease = (self.tab_at.elapsed().as_secs_f32() / 0.18).clamp(0.0, 1.0);
        let content = a * (0.3 + 0.7 * ease * (2.0 - ease));

        match self.tab {
            Tab::Media => self.tab_media(ui, o, m, content, time),
            Tab::Shelf => self.tab_shelf(ui, o, content),
            Tab::Clipboard => self.tab_clipboard(ui, o, content),
            Tab::Timer => self.tab_timer(ui, o, content),
            Tab::Apps => self.tab_apps(ui, o, content),
            Tab::Agents => self.tab_agents(ui, o, content),
            Tab::Plugins => self.tab_plugins(ui, o, content),
            Tab::Tasks => self.tab_tasks(ui, o, content),
            Tab::Controls => self.tab_controls(ui, o, content),
            Tab::Stats => self.tab_stats(ui, o, content),
            Tab::Clock => super::pages::clock::tab_clock(&p, o, content, self.h24),
            Tab::Mixer => self.tab_mixer(ui, o, content),
            Tab::Settings => self.tab_settings(ui, o, content),
        }
    }
}

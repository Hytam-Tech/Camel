use crate::app::Notch;
use crate::prelude::*;

/// The Settings page: four groups, one shown at a time, each a short list of switches in two columns.
const PAGES: [&str; 4] = ["General", "Media and data", "Alerts", "Dock"];
const ROW: f32 = SETTINGS_ROW;

impl Notch {
    pub(crate) fn tab_settings(&mut self, ui: &mut egui::Ui, o: egui::Pos2, a: f32) {
        let p = ui.painter().clone();

        let mut x = o.x + MARGIN;
        for (i, name) in PAGES.iter().enumerate() {
            let galley = p.layout_no_wrap((*name).to_owned(), bold(11.0), Color32::WHITE);
            let chip = Rect::from_min_size(pos2(x, o.y + TOP), vec2(galley.size().x + 2.0 * GAP_L, 20.0));
            let resp = hit(ui, &format!("settings-page{i}"), chip);
            let chosen = self.settings_page == i;
            p.rect_filled(
                chip,
                10.0,
                fade(
                    if chosen {
                        fill(36)
                    } else if resp.hovered() {
                        fill(20)
                    } else {
                        fill(14)
                    },
                    a,
                ),
            );
            p.text(chip.center(), Align2::CENTER_CENTER, name, bold(11.0), fade(if chosen || resp.hovered() { Color32::WHITE } else { GRAY }, a));
            if resp.clicked() {
                self.settings_page = i;
            }
            x = chip.right() + GAP_S;
        }

        let before = self.settings.clone();
        let s = &mut self.settings;
        let items: Vec<(&str, &mut bool)> = match self.settings_page {
            0 => vec![
                ("Start with Windows", &mut s.autostart),
                ("Hover to expand", &mut s.hover_expand),
                ("Always on top", &mut s.always_on_top),
                ("Hide on fullscreen", &mut s.hide_fullscreen),
                ("Spotlight (Alt+Space)", &mut s.spotlight),
                ("Check for updates", &mut s.auto_update),
                ("Replace the taskbar", &mut s.dock),
            ],
            1 => vec![
                ("Synced lyrics", &mut s.lyrics),
                ("Weather", &mut s.weather),
                ("Clipboard history", &mut s.clipboard_toast),
                ("Claude Code sessions", &mut s.agents),
            ],
            3 => vec![
                ("Dock on", &mut s.dock),
                ("Auto-hide the dock", &mut s.dock_autohide),
                ("Volume", &mut s.dock_volume),
                ("Battery", &mut s.dock_battery),
                ("Network", &mut s.dock_network),
                ("Tray icons", &mut s.dock_tray),
                ("Now playing", &mut s.dock_media),
                ("Weather", &mut s.dock_weather),
                ("CPU and RAM", &mut s.dock_readings),
            ],
            _ => vec![
                ("Privacy indicators", &mut s.privacy_dots),
                ("Volume HUD", &mut s.volume_hud),
                ("Caps Lock and language", &mut s.key_toasts),
                ("Network and audio alerts", &mut s.device_toasts),
                ("CPU and RAM in the notch", &mut s.readings),
            ],
        };

        let gw = (OPEN_W - 2.0 * MARGIN - GAP) / 2.0;
        let per_column = items.len().div_ceil(2);
        let mut columns: [Vec<(&str, &mut bool)>; 2] = [Vec::new(), Vec::new()];
        for (i, item) in items.into_iter().enumerate() {
            columns[usize::from(i >= per_column)].push(item);
        }
        for (col, rows) in columns.into_iter().enumerate() {
            if rows.is_empty() {
                continue;
            }
            let left = o.x + MARGIN + col as f32 * (gw + GAP);
            let group = Rect::from_min_size(pos2(left, o.y + APPS_TOP), vec2(gw, ROW * rows.len() as f32));
            p.rect_filled(group, 9.0, fade(fill(15), a));
            for (row, (label, value)) in rows.into_iter().enumerate() {
                let y = group.top() + (row as f32 + 0.5) * ROW;
                if row > 0 {
                    p.hline(group.left() + ROW_PAD..=group.right(), group.top() + row as f32 * ROW, Stroke::new(1.0, fade(fill(16), a)));
                }
                p.text(pos2(left + ROW_PAD, y), Align2::LEFT_CENTER, label, font(12.0), fade(Color32::WHITE, a));
                if ui::toggle(ui, ui.scope_id().with(("set", col, row)), pos2(left + gw - ROW_PAD - 14.0, y), *value, a) {
                    *value = !*value;
                }
            }
        }
        if self.settings_page == 0 {
            // under both columns: the accent colour, as a row of swatches
            let row = Rect::from_min_size(pos2(o.x + MARGIN, o.y + APPS_TOP + 4.0 * ROW + GAP_S), vec2(OPEN_W - 2.0 * MARGIN, ROW));
            p.rect_filled(row, 9.0, fade(fill(15), a));
            p.text(pos2(row.left() + ROW_PAD, row.center().y), Align2::LEFT_CENTER, "Accent colour", font(12.0), fade(Color32::WHITE, a));
            let (r, step) = (6.0, 22.0);
            let first = row.right() - ROW_PAD - r - step * (ui::ACCENTS.len() - 1) as f32;
            for (i, (name, color)) in ui::ACCENTS.iter().enumerate() {
                let c = pos2(first + step * i as f32, row.center().y);
                let resp = hit(ui, &format!("accent{i}"), Rect::from_center_size(c, Vec2::splat(2.0 * r + 6.0))).on_hover_text(*name);
                p.circle_filled(c, r, fade(*color, a));
                if self.settings.accent == i {
                    p.circle_stroke(c, r + 3.0, Stroke::new(1.5, fade(Color32::WHITE, a)));
                } else if resp.hovered() {
                    p.circle_stroke(c, r + 2.0, Stroke::new(1.0, fade(fill(120), a)));
                }
                if resp.clicked() {
                    self.settings.accent = i;
                }
            }
        }
        if self.settings_page == 3 {
            // under both columns, the first of which has five rows: the icon size, as three chips
            let row = Rect::from_min_size(pos2(o.x + MARGIN, o.y + APPS_TOP + 5.0 * ROW + GAP_S), vec2(OPEN_W - 2.0 * MARGIN, ROW));
            p.rect_filled(row, 9.0, fade(fill(15), a));
            p.text(pos2(row.left() + ROW_PAD, row.center().y), Align2::LEFT_CENTER, "Icon size", font(12.0), fade(Color32::WHITE, a));
            let mut right = row.right() - ROW_PAD;
            for (i, name) in ["Large", "Medium", "Small"].iter().enumerate() {
                let size = 2 - i as u8;
                let galley = p.layout_no_wrap((*name).to_owned(), font(11.0), Color32::WHITE);
                let chip = Rect::from_min_max(pos2(right - galley.size().x - 2.0 * GAP, row.top() + 3.0), pos2(right, row.bottom() - 3.0));
                let resp = hit(ui, &format!("dock-size{size}"), chip);
                let chosen = self.settings.dock_size == size;
                p.rect_filled(
                    chip,
                    7.0,
                    fade(
                        if chosen {
                            fill(36)
                        } else if resp.hovered() {
                            fill(22)
                        } else {
                            fill(15)
                        },
                        a,
                    ),
                );
                p.text(chip.center(), Align2::CENTER_CENTER, *name, font(11.0), fade(if chosen { Color32::WHITE } else { GRAY }, a));
                if resp.clicked() {
                    self.settings.dock_size = size;
                }
                right = chip.left() - GAP_S;
            }
        }
        if self.settings_page == 1 {
            // under the second column's two switches: where the sound of all apps is played
            let left = o.x + MARGIN + gw + GAP;
            let row = Rect::from_min_size(pos2(left, o.y + APPS_TOP + 2.0 * ROW), vec2(gw, ROW));
            p.rect_filled(row, 9.0, fade(fill(15), a));
            p.hline(row.left() + ROW_PAD..=row.right(), row.top(), Stroke::new(1.0, fade(fill(16), a)));
            let resp = hit(ui, "route", row);
            let (shown, dot) = match (self.settings.route_to.as_str(), self.router.as_ref().map(crate::router::Router::status)) {
                ("", _) => ("Off".to_owned(), None),
                (id, status) => {
                    let name = self.route_devices.iter().find(|(d, _)| d == id).map_or("Not connected", |(_, n)| n.as_str());
                    let dot = match status {
                        Some(crate::router::Status::Running(_)) => GREEN,
                        Some(crate::router::Status::SameDevice) => ORANGE,
                        Some(crate::router::Status::Failed(_)) => RED,
                        _ => GRAY,
                    };
                    (shorten(name, 14), Some(dot))
                }
            };
            p.text(pos2(row.left() + ROW_PAD, row.center().y), Align2::LEFT_CENTER, "Mix to", font(12.0), fade(Color32::WHITE, a));
            let color = if resp.hovered() { Color32::WHITE } else { GRAY };
            let end = pos2(row.right() - ROW_PAD, row.center().y);
            let text = p.text(end, Align2::RIGHT_CENTER, shown, font(11.0), fade(color, a));
            if let Some(dot) = dot {
                p.circle_filled(pos2(text.left() - 8.0, end.y), 3.0, fade(dot, a));
            }
            let tip = match self.router.as_ref().map(crate::router::Router::status) {
                Some(crate::router::Status::Running(n)) => format!("Playing {n} app(s) through this output. Click for the next output."),
                Some(crate::router::Status::SameDevice) => {
                    "This is also your default output, so nothing is routed. Make another output the default in Windows.".to_owned()
                }
                Some(crate::router::Status::Failed(e)) => e,
                _ => {
                    "Plays everything through another output. Set an output nobody listens to as the Windows default, and pick your headphones here.".to_owned()
                }
            };
            let resp = resp.on_hover_text(tip);
            if resp.clicked() {
                let at = self.route_devices.iter().position(|(d, _)| *d == self.settings.route_to);
                let next = match (self.settings.route_to.is_empty(), at) {
                    (true, _) => 0,
                    (false, Some(i)) => i + 1,
                    (false, None) => 0,
                };
                self.settings.route_to = self.route_devices.get(next).map(|(d, _)| d.clone()).unwrap_or_default();
            }
        }
        if self.settings != before {
            let ctx = ui.ctx().clone();
            self.apply_settings(&ctx, &before);
        }
    }
}

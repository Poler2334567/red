//! Charts for the Usage page.
use crate::data::Usage;
use crate::glass::{self, MUTED, TEXT};
use eframe::egui::{self, Color32, CornerRadius, Rect, RichText, Sense, Shape, Stroke, pos2, vec2};
use std::f32::consts::TAU;

/// Checked for colour-blind separation and contrast on this app's black. The order matters.
const SLICES: [Color32; 5] = [
    Color32::from_rgb(0xC9, 0x4A, 0x4A),
    Color32::from_rgb(0x4E, 0x86, 0xD6),
    Color32::from_rgb(0xB8, 0x86, 0x2B),
    Color32::from_rgb(0x8F, 0x6B, 0xD1),
    Color32::from_rgb(0x2F, 0x9A, 0x78),
];

pub fn short(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}K", n as f64 / 1e3),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

/// One bar per day. Hovering a day shows its full breakdown.
pub fn bars(ui: &mut egui::Ui, title: &str, days: &[(String, Usage)], value: impl Fn(&Usage) -> u64) {
    glass::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let most = days.iter().map(|(_, u)| value(u)).max().unwrap_or(0).max(1);
        ui.label(RichText::new(title).size(16.0));
        ui.label(RichText::new(format!("Busiest day: {}", short(most))).color(MUTED));
        let (area, response) = ui.allocate_exact_size(vec2(ui.available_width(), 130.0), Sense::hover());
        let plot = Rect::from_min_max(area.min, pos2(area.right(), area.bottom() - 18.0));
        let painter = ui.painter();
        for part in [0.0, 0.5, 1.0] {
            let y = egui::lerp(plot.bottom()..=plot.top() + 1.0, part);
            painter.hline(plot.x_range(), y, Stroke::new(1.0, glass::RAISED));
        }
        let step = plot.width() / days.len().max(1) as f32;
        let hovered = response.hover_pos().map(|p| ((p.x - plot.left()) / step) as usize).filter(|i| *i < days.len());
        for (i, (_, usage)) in days.iter().enumerate() {
            let n = value(usage);
            if n == 0 {
                continue;
            }
            let height = (n as f32 / most as f32 * (plot.height() - 1.0)).max(2.0);
            let width = (step - 2.0).clamp(1.0, 22.0);
            let x = plot.left() + step * (i as f32 + 0.5);
            let bar = Rect::from_min_max(pos2(x - width / 2.0, plot.bottom() - height), pos2(x + width / 2.0, plot.bottom()));
            let color = if hovered == Some(i) { TEXT } else { SLICES[0] };
            painter.rect_filled(bar, CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 }, color);
        }
        let font = egui::FontId::proportional(12.0);
        if let (Some((first, _)), Some((last, _))) = (days.first(), days.last()) {
            painter.text(area.left_bottom(), egui::Align2::LEFT_BOTTOM, first, font.clone(), MUTED);
            painter.text(area.right_bottom(), egui::Align2::RIGHT_BOTTOM, last, font, MUTED);
        }
        if let Some((day, u)) = hovered.map(|i| &days[i]) {
            response.on_hover_text_at_pointer(format!(
                "{day}\nTotal {}\nInput {}\nOutput {}\nCache write {}\nCache read {}",
                short(u.total()),
                short(u.input),
                short(u.output),
                short(u.cache_write),
                short(u.cache_read)
            ));
        }
    });
}

/// Keeps the four biggest and folds the rest into "Other", so slices stay readable.
pub fn top_parts(mut parts: Vec<(String, u64)>) -> Vec<(String, u64)> {
    parts.retain(|(_, n)| *n > 0);
    parts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    if parts.len() > 5 {
        let rest = parts.split_off(4).iter().map(|(_, n)| n).sum();
        parts.push(("Other".into(), rest));
    }
    parts
}

/// A ring-shaped pie chart with a legend that also carries every value.
pub fn pie(ui: &mut egui::Ui, title: &str, parts: &[(String, u64)]) {
    let total: u64 = parts.iter().map(|(_, n)| n).sum();
    glass::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).size(16.0));
        ui.add_space(6.0);
        if total == 0 {
            ui.label(RichText::new("Nothing to show yet.").color(MUTED));
            return;
        }
        ui.horizontal(|ui| {
            const THICK: f32 = 20.0;
            let (area, response) = ui.allocate_exact_size(vec2(130.0, 130.0), Sense::hover());
            let radius = area.width() / 2.0 - THICK / 2.0 - 1.0;
            let pointer = response.hover_pos().map(|p| p - area.center()).filter(|v| (v.length() - radius).abs() < THICK);
            // Angles start at the top and run clockwise.
            let pointer = pointer.map(|v| v.x.atan2(-v.y).rem_euclid(TAU));
            let mut start = 0.0;
            let mut hovered = None;
            for (i, (_, n)) in parts.iter().enumerate() {
                let sweep = *n as f32 / total as f32 * TAU;
                if pointer.is_some_and(|a| a >= start && a < start + sweep) {
                    hovered = Some(i);
                }
                let gap = if parts.len() > 1 { (1.0 / radius).min(sweep / 3.0) } else { 0.0 };
                let steps = (sweep * 24.0).ceil().max(2.0) as usize;
                let points = (0..=steps).map(|s| {
                    let a = egui::lerp(start + gap..=start + sweep - gap, s as f32 / steps as f32);
                    area.center() + vec2(a.sin(), -a.cos()) * radius
                });
                let thick = if hovered == Some(i) { THICK } else { THICK - 4.0 };
                ui.painter().add(Shape::line(points.collect(), Stroke::new(thick, SLICES[i])));
                start += sweep;
            }
            let shown = hovered.map_or(total, |i| parts[i].1);
            let font = egui::FontId::proportional(17.0);
            ui.painter().text(area.center(), egui::Align2::CENTER_CENTER, short(shown), font, TEXT);
            ui.add_space(10.0);
            ui.vertical(|ui| {
                for (i, (name, n)) in parts.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                        ui.painter().circle_filled(dot.center(), 5.0, SLICES[i]);
                        let share = *n as f64 / total as f64 * 100.0;
                        let share = if share < 0.1 { "under 0.1%".into() } else { format!("{share:.1}%") };
                        ui.add(egui::Label::new(format!("{name}  {share}  ({})", short(*n))).truncate());
                    });
                }
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_parts_fold_into_other() {
        let parts = (0..7).map(|n| (n.to_string(), n)).collect();
        let top = top_parts(parts);
        assert_eq!(top.len(), 5);
        assert_eq!(top[0], ("6".into(), 6));
        assert_eq!(top[4], ("Other".into(), 1 + 2));
    }
}

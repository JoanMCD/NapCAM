//! Multiview layouts: plain grids and layouts with one or more big tiles plus small ones.
//! A layout is a grid of `cols × rows` cells; `big` lists merged areas. Every cell not
//! covered by a big area is one small tile. Slot order: big areas first (in list order),
//! then the small tiles row by row.

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Stroke, Vec2};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Cell {
    pub x: u8,
    pub y: u8,
    pub w: u8,
    pub h: u8,
}

impl Cell {
    pub fn new(x: u8, y: u8, w: u8, h: u8) -> Self {
        Self { x, y, w, h }
    }
    fn contains(&self, x: u8, y: u8) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    pub fn overlaps(&self, o: &Cell) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LayoutDef {
    pub id: String,
    pub name: String,
    pub cols: u8,
    pub rows: u8,
    pub big: Vec<Cell>,
}

impl Default for LayoutDef {
    fn default() -> Self {
        Self { id: "eigene1".into(), name: "Eigene Ansicht".into(), cols: 3, rows: 3, big: vec![] }
    }
}

impl LayoutDef {
    fn grid(id: &str, name: &str, cols: u8, rows: u8) -> Self {
        Self { id: id.into(), name: name.into(), cols, rows, big: vec![] }
    }
    fn with_big(id: &str, name: &str, cols: u8, rows: u8, big: &[Cell]) -> Self {
        Self { id: id.into(), name: name.into(), cols, rows, big: big.to_vec() }
    }

    /// All tiles in slot order.
    pub fn cells(&self) -> Vec<Cell> {
        let (cols, rows) = (self.cols.max(1), self.rows.max(1));
        let mut out: Vec<Cell> = self
            .big
            .iter()
            .filter(|b| b.w > 0 && b.h > 0 && b.x + b.w <= cols && b.y + b.h <= rows)
            .copied()
            .collect();
        let bigs = out.clone();
        for y in 0..rows {
            for x in 0..cols {
                if !bigs.iter().any(|b| b.contains(x, y)) {
                    out.push(Cell::new(x, y, 1, 1));
                }
            }
        }
        out
    }

    pub fn slots(&self) -> usize {
        self.cells().len()
    }

    pub fn big_count(&self) -> usize {
        self.cells().iter().filter(|c| c.w > 1 || c.h > 1).count()
    }

    /// Screen rectangles of the tiles.
    pub fn rects(&self, area: Rect, gap: f32) -> Vec<Rect> {
        let (cols, rows) = (self.cols.max(1) as f32, self.rows.max(1) as f32);
        let cw = (area.width() - gap * (cols - 1.0)) / cols;
        let rh = (area.height() - gap * (rows - 1.0)) / rows;
        self.cells()
            .iter()
            .map(|c| {
                let min = Pos2::new(area.min.x + c.x as f32 * (cw + gap), area.min.y + c.y as f32 * (rh + gap));
                let size = Vec2::new(c.w as f32 * cw + (c.w as f32 - 1.0) * gap, c.h as f32 * rh + (c.h as f32 - 1.0) * gap);
                Rect::from_min_size(min, size)
            })
            .collect()
    }
}

pub const AUTO: &str = "auto";

/// Built-in layouts (besides "auto").
pub fn presets() -> Vec<LayoutDef> {
    let c = Cell::new;
    vec![
        LayoutDef::grid("l1x1", "1 Kamera", 1, 1),
        LayoutDef::grid("l2x1", "2 nebeneinander", 2, 1),
        LayoutDef::grid("l2x2", "4  (2 × 2)", 2, 2),
        LayoutDef::grid("l3x2", "6  (3 × 2)", 3, 2),
        LayoutDef::grid("l3x3", "9  (3 × 3)", 3, 3),
        LayoutDef::grid("l4x3", "12  (4 × 3)", 4, 3),
        LayoutDef::grid("l4x4", "16  (4 × 4)", 4, 4),
        LayoutDef::grid("l5x4", "20  (5 × 4)", 5, 4),
        LayoutDef::grid("l6x4", "24  (6 × 4)", 6, 4),
        LayoutDef::with_big("g1p5", "1 groß + 5", 3, 3, &[c(0, 0, 2, 2)]),
        LayoutDef::with_big("g1p7", "1 groß + 7", 4, 4, &[c(0, 0, 3, 3)]),
        LayoutDef::with_big("g1p12", "1 groß Mitte + 12", 4, 4, &[c(1, 1, 2, 2)]),
        LayoutDef::with_big("g1r3", "1 groß rechts + 3 links", 4, 3, &[c(1, 0, 3, 3)]),
        LayoutDef::with_big("g1l3", "1 groß links + 3 rechts", 4, 3, &[c(0, 0, 3, 3)]),
        LayoutDef::with_big("g2t4", "2 groß oben + 4", 4, 3, &[c(0, 0, 2, 2), c(2, 0, 2, 2)]),
        LayoutDef::with_big("g2t8", "2 groß oben + 8", 4, 4, &[c(0, 0, 2, 2), c(2, 0, 2, 2)]),
        LayoutDef::with_big("g3t6", "3 groß oben + 6", 6, 3, &[c(0, 0, 2, 2), c(2, 0, 2, 2), c(4, 0, 2, 2)]),
        LayoutDef::with_big("g2l4", "2 groß links + 4 rechts", 3, 4, &[c(0, 0, 2, 2), c(0, 2, 2, 2)]),
    ]
}

/// Grid that fits `n` cameras.
pub fn auto_for(n: usize) -> LayoutDef {
    let (c, r) = match n {
        0 | 1 => (1, 1),
        2 => (2, 1),
        3 | 4 => (2, 2),
        5 | 6 => (3, 2),
        7..=9 => (3, 3),
        10..=12 => (4, 3),
        13..=16 => (4, 4),
        17..=20 => (5, 4),
        _ => (6, 4),
    };
    LayoutDef::grid(AUTO, "Automatisch", c, r)
}

/// The layout for an id (preset, own layout or "auto").
pub fn resolve(id: &str, own: &[LayoutDef], n: usize) -> LayoutDef {
    if id == AUTO || id.is_empty() {
        return auto_for(n);
    }
    if let Some(l) = own.iter().find(|l| l.id == id) {
        return l.clone();
    }
    presets().into_iter().find(|l| l.id == id).unwrap_or_else(|| auto_for(n))
}

/// Small picture of a layout (for menus).
pub fn paint_preview(painter: &egui::Painter, rect: Rect, def: &LayoutDef, active: bool) {
    let bg = if active { Color32::from_rgb(40, 90, 140) } else { Color32::from_gray(30) };
    painter.rect_filled(rect, CornerRadius::same(2), bg);
    let fill = if active { Color32::from_rgb(150, 200, 240) } else { Color32::from_gray(150) };
    for (i, r) in def.rects(rect.shrink(2.0), 1.5).iter().enumerate() {
        let big = i < def.big_count();
        painter.rect_filled(*r, CornerRadius::same(1), if big { fill } else { fill.gamma_multiply(0.7) });
    }
    painter.rect_stroke(rect, CornerRadius::same(2), Stroke::new(1.0, Color32::from_gray(70)), egui::StrokeKind::Inside);
}

/// A clickable menu entry with layout picture and name.
pub fn preview_button(ui: &mut egui::Ui, def: &LayoutDef, active: bool) -> egui::Response {
    let h = 26.0;
    let text = format!("{}   ({})", crate::i18n::tr(&def.name), def.slots());
    let galley = ui.painter().layout_no_wrap(text, egui::FontId::proportional(14.0), ui.visuals().text_color());
    let w = 40.0 + 10.0 + galley.size().x + 8.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w.max(ui.available_width()), h), egui::Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(3), ui.visuals().widgets.hovered.bg_fill);
    }
    let pic = Rect::from_min_size(rect.min + Vec2::new(2.0, 2.0), Vec2::new(36.0, h - 4.0));
    paint_preview(ui.painter(), pic, def, active);
    ui.painter().galley(Pos2::new(pic.max.x + 10.0, rect.center().y - galley.size().y / 2.0), galley, ui.visuals().text_color());
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slots() {
        let p = presets();
        let g = |id: &str| p.iter().find(|l| l.id == id).unwrap().clone();
        assert_eq!(g("g1p5").slots(), 6);
        assert_eq!(g("g1p7").slots(), 8);
        assert_eq!(g("g1p12").slots(), 13);
        assert_eq!(g("g2t4").slots(), 6);
        assert_eq!(g("l6x4").slots(), 24);
        assert_eq!(g("g1r3").cells()[0], Cell::new(1, 0, 3, 3));
        assert_eq!(auto_for(24).slots(), 24);
        assert_eq!(auto_for(10).slots(), 12);
    }
}

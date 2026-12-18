//! The software mouse cursor: egui's [`CursorIcon`] as shapes (there is no compositor to draw
//! one). Pure, so it is tested on any host.
//!
//! The runner appends these shapes after the egui pass, with the icon egui picked in that pass, so
//! the cursor matches what is under it without waiting a frame. Shapes are white with a black
//! outline, so they show on light and dark themes. Sizes are in points.

use egui::{Color32, CursorIcon, Pos2, Shape, Stroke, Vec2, pos2, vec2};

const FILL: Color32 = Color32::WHITE;
const OUTLINE: Stroke = Stroke {
    width: 1.0,
    color: Color32::BLACK,
};

/// The shapes of `icon` with its hotspot at `pos`. Empty for [`CursorIcon::None`].
pub(crate) fn shapes(icon: CursorIcon, pos: Pos2) -> Vec<Shape> {
    let diagonal = |x: f32, y: f32| vec2(x, y).normalized();
    match icon {
        CursorIcon::None => Vec::new(),
        CursorIcon::Text => ibeam(pos, false),
        CursorIcon::VerticalText => ibeam(pos, true),
        CursorIcon::PointingHand | CursorIcon::Grab | CursorIcon::Grabbing => hand(pos),
        CursorIcon::ResizeHorizontal
        | CursorIcon::ResizeEast
        | CursorIcon::ResizeWest
        | CursorIcon::ResizeColumn => double_arrows(pos, &[Vec2::X], 10.0),
        CursorIcon::ResizeVertical
        | CursorIcon::ResizeNorth
        | CursorIcon::ResizeSouth
        | CursorIcon::ResizeRow => double_arrows(pos, &[Vec2::Y], 10.0),
        CursorIcon::ResizeNeSw | CursorIcon::ResizeNorthEast | CursorIcon::ResizeSouthWest => {
            double_arrows(pos, &[diagonal(1.0, -1.0)], 10.0)
        }
        CursorIcon::ResizeNwSe | CursorIcon::ResizeNorthWest | CursorIcon::ResizeSouthEast => {
            double_arrows(pos, &[diagonal(1.0, 1.0)], 10.0)
        }
        CursorIcon::Move | CursorIcon::AllScroll => double_arrows(pos, &[Vec2::X, Vec2::Y], 13.0),
        CursorIcon::Crosshair | CursorIcon::Cell => crosshair(pos),
        CursorIcon::NotAllowed | CursorIcon::NoDrop => not_allowed(pos),
        CursorIcon::Wait | CursorIcon::Progress => hourglass(pos),
        _ => arrow(pos),
    }
}

/// Shapes in two layers: all black outlines under everything white, so where lines cross, the
/// white parts join instead of being cut by the other line's outline.
#[derive(Default)]
struct Layers {
    under: Vec<Shape>,
    over: Vec<Shape>,
}

impl Layers {
    /// A white line of `width` with a black outline.
    fn line(&mut self, points: Vec<Pos2>, width: f32) {
        let outline = Stroke::new(width + 2.0, Color32::BLACK);
        self.under.push(Shape::line(points.clone(), outline));
        self.over
            .push(Shape::line(points, Stroke::new(width, FILL)));
    }

    fn into_shapes(mut self) -> Vec<Shape> {
        self.under.append(&mut self.over);
        self.under
    }
}

fn filled(points: Vec<Pos2>) -> Shape {
    Shape::convex_polygon(points, FILL, OUTLINE)
}

/// The classic arrow, hotspot at the tip.
fn arrow(tip: Pos2) -> Vec<Shape> {
    let at = |x: f32, y: f32| tip + vec2(x, y);
    // The arrow is not convex: fill it as head + tail, outline it as one path.
    vec![
        Shape::convex_polygon(
            vec![at(0.0, 0.0), at(0.0, 16.0), at(11.0, 11.0)],
            FILL,
            Stroke::NONE,
        ),
        Shape::convex_polygon(
            vec![at(4.0, 12.0), at(7.0, 19.0), at(9.5, 18.0), at(6.5, 11.0)],
            FILL,
            Stroke::NONE,
        ),
        Shape::closed_line(
            vec![
                at(0.0, 0.0),
                at(0.0, 16.0),
                at(4.0, 12.0),
                at(7.0, 19.0),
                at(9.5, 18.0),
                at(6.5, 11.0),
                at(11.0, 11.0),
            ],
            OUTLINE,
        ),
    ]
}

/// Text cursor, centered; lying on its side for vertical text.
fn ibeam(c: Pos2, vertical: bool) -> Vec<Shape> {
    let at = |along: f32, across: f32| {
        if vertical {
            c + vec2(along, across)
        } else {
            c + vec2(across, along)
        }
    };
    let mut layers = Layers::default();
    layers.line(vec![at(-8.0, 0.0), at(8.0, 0.0)], 1.0);
    layers.line(vec![at(-8.0, -3.0), at(-8.0, 3.0)], 1.0);
    layers.line(vec![at(8.0, -3.0), at(8.0, 3.0)], 1.0);
    layers.into_shapes()
}

/// Pointing hand, hotspot at the fingertip.
fn hand(tip: Pos2) -> Vec<Shape> {
    let rect = |x0: f32, y0: f32, x1: f32, y1: f32| {
        egui::Rect::from_min_max(tip + vec2(x0, y0), tip + vec2(x1, y1))
    };
    let palm = rect(-4.0, 8.0, 8.0, 18.0);
    let finger = rect(-2.0, 0.0, 2.0, 11.0);
    let mut shapes = Vec::new();
    for rect in [palm, finger] {
        shapes.push(Shape::rect_filled(rect, 2.0, FILL));
        shapes.push(Shape::rect_stroke(
            rect,
            2.0,
            OUTLINE,
            egui::StrokeKind::Outside,
        ));
    }
    shapes
}

/// Lines through `c` along each of `dirs`, with a head at both ends, `reach` from `c`.
fn double_arrows(c: Pos2, dirs: &[Vec2], reach: f32) -> Vec<Shape> {
    let mut layers = Layers::default();
    for &dir in dirs {
        layers.line(vec![c - dir * (reach - 4.0), c + dir * (reach - 4.0)], 1.0);
    }
    for &dir in dirs {
        let across = dir.rot90();
        for end in [dir, -dir] {
            let tip = c + end * reach;
            let base = c + end * (reach - 5.0);
            layers
                .over
                .push(filled(vec![tip, base + across * 4.0, base - across * 4.0]));
        }
    }
    layers.into_shapes()
}

fn crosshair(c: Pos2) -> Vec<Shape> {
    let mut layers = Layers::default();
    layers.line(vec![c - vec2(9.0, 0.0), c + vec2(9.0, 0.0)], 1.0);
    layers.line(vec![c - vec2(0.0, 9.0), c + vec2(0.0, 9.0)], 1.0);
    layers.into_shapes()
}

fn not_allowed(c: Pos2) -> Vec<Shape> {
    let slash = vec2(5.0, 5.0);
    let mut layers = Layers::default();
    layers.under.push(Shape::circle_stroke(
        c,
        7.0,
        Stroke::new(4.0, Color32::BLACK),
    ));
    layers
        .over
        .push(Shape::circle_stroke(c, 7.0, Stroke::new(2.0, FILL)));
    layers.line(vec![c - slash, c + slash], 2.0);
    layers.into_shapes()
}

fn hourglass(c: Pos2) -> Vec<Shape> {
    let at = |x: f32, y: f32| pos2(c.x + x, c.y + y);
    vec![
        filled(vec![at(-6.0, -9.0), at(6.0, -9.0), at(0.0, 0.0)]),
        filled(vec![at(0.0, 0.0), at(6.0, 9.0), at(-6.0, 9.0)]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [CursorIcon; 35] = [
        CursorIcon::Default,
        CursorIcon::None,
        CursorIcon::ContextMenu,
        CursorIcon::Help,
        CursorIcon::PointingHand,
        CursorIcon::Progress,
        CursorIcon::Wait,
        CursorIcon::Cell,
        CursorIcon::Crosshair,
        CursorIcon::Text,
        CursorIcon::VerticalText,
        CursorIcon::Alias,
        CursorIcon::Copy,
        CursorIcon::Move,
        CursorIcon::NoDrop,
        CursorIcon::NotAllowed,
        CursorIcon::Grab,
        CursorIcon::Grabbing,
        CursorIcon::AllScroll,
        CursorIcon::ResizeHorizontal,
        CursorIcon::ResizeNeSw,
        CursorIcon::ResizeNwSe,
        CursorIcon::ResizeVertical,
        CursorIcon::ResizeEast,
        CursorIcon::ResizeSouthEast,
        CursorIcon::ResizeSouth,
        CursorIcon::ResizeSouthWest,
        CursorIcon::ResizeWest,
        CursorIcon::ResizeNorthWest,
        CursorIcon::ResizeNorth,
        CursorIcon::ResizeNorthEast,
        CursorIcon::ResizeColumn,
        CursorIcon::ResizeRow,
        CursorIcon::ZoomIn,
        CursorIcon::ZoomOut,
    ];

    fn bounds(shapes: &[Shape]) -> egui::Rect {
        shapes
            .iter()
            .map(Shape::visual_bounding_rect)
            .fold(egui::Rect::NOTHING, |a, b| a.union(b))
    }

    #[test]
    fn every_icon_is_drawn_near_the_pointer() {
        let pos = pos2(100.0, 100.0);
        for icon in ALL {
            let shapes = shapes(icon, pos);
            if icon == CursorIcon::None {
                assert!(shapes.is_empty());
                continue;
            }
            assert!(!shapes.is_empty(), "{icon:?}");
            let rect = bounds(&shapes);
            assert!(
                rect.width() >= 8.0 && rect.height() >= 8.0,
                "{icon:?} {rect:?}"
            );
            assert!(rect.expand(1.0).contains(pos), "{icon:?} {rect:?}");
            assert!(
                egui::Rect::from_center_size(pos, Vec2::splat(50.0)).contains_rect(rect),
                "{icon:?} {rect:?}"
            );
        }
    }

    #[test]
    fn hotspots() {
        let pos = pos2(100.0, 100.0);
        // Arrow and hand point with their top-left tip.
        for icon in [CursorIcon::Default, CursorIcon::PointingHand] {
            let rect = bounds(&shapes(icon, pos));
            assert!(
                rect.top() >= pos.y - 2.0 && rect.top() <= pos.y,
                "{icon:?} {rect:?}"
            );
            assert!(rect.bottom() > pos.y + 10.0, "{icon:?} {rect:?}");
        }
        // The others are centered on the pointer.
        for icon in [
            CursorIcon::Text,
            CursorIcon::VerticalText,
            CursorIcon::ResizeHorizontal,
            CursorIcon::ResizeNwSe,
            CursorIcon::Move,
            CursorIcon::Crosshair,
            CursorIcon::NotAllowed,
            CursorIcon::Wait,
        ] {
            let center = bounds(&shapes(icon, pos)).center();
            assert!((center - pos).length() < 0.5, "{icon:?} {center:?}");
        }
        // Resize arrows point the right way.
        let wide = bounds(&shapes(CursorIcon::ResizeHorizontal, pos));
        assert!(wide.width() > wide.height());
        let tall = bounds(&shapes(CursorIcon::ResizeVertical, pos));
        assert!(tall.height() > tall.width());
    }

    /// Renders every icon, on a dark and a light half, to `target/cursor_snapshot.png` for a
    /// visual check: `cargo test cursor_snapshot -- --ignored`.
    #[cfg(all(feature = "soft", feature = "default_fonts"))]
    #[test]
    #[ignore = "writes a file for manual inspection"]
    fn cursor_snapshot() {
        use crate::render::Renderer as _;
        use crate::render::soft::{SoftRenderer, png};

        let ppp = 2.0;
        let cell = 40.0;
        let columns = ALL.len() as f32;
        let screen = vec2(columns * cell, 2.0 * cell);
        let size_px = [(screen.x * ppp) as u32, (screen.y * ppp) as u32];
        let viewport = egui::Rect::from_min_size(Pos2::ZERO, screen);
        let mut clipped = vec![egui::epaint::ClippedShape::new(
            viewport,
            Shape::rect_filled(
                egui::Rect::from_min_size(pos2(0.0, cell), vec2(screen.x, cell)),
                0.0,
                Color32::from_gray(230),
            ),
        )];
        for (i, icon) in ALL.into_iter().enumerate() {
            for row in [0.0, 1.0] {
                let pos = pos2((i as f32 + 0.5) * cell, (row + 0.5) * cell);
                clipped.push(egui::epaint::ClippedShape::new(
                    viewport,
                    Shape::circle_filled(pos, 1.0, Color32::RED),
                ));
                for shape in shapes(icon, pos) {
                    clipped.push(egui::epaint::ClippedShape::new(viewport, shape));
                }
            }
        }
        let ctx = egui::Context::default();
        let mut output = ctx.run_pass(Default::default(), |_| {});
        let primitives = ctx.tessellate(clipped, ppp);
        let mut renderer = SoftRenderer::new();
        let clear = Color32::from_gray(27).to_normalized_gamma_f32();
        renderer.paint(size_px, ppp, clear, &primitives, &mut output.textures_delta);
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/cursor_snapshot.png");
        std::fs::write(&path, png::encode(renderer.canvas())).unwrap();
        println!("wrote {}", path.display());
    }
}

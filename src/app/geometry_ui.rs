use std::collections::HashSet;

use super::*;
use crate::{
  cad_scene::SourceNodeKind as Kind,
  geometry::{MeasureCurve, Primitive},
};

pub(super) fn paint_alignment(
  painter: &egui::Painter,
  item: &DrawingItem,
  view: ViewTransform,
  anchor: Point,
  target: Option<Pos2>,
  pointer: Pos2,
) {
  let palette = Palette::get(painter.ctx());
  let start = view.world_to_screen(item.world_point(anchor));
  let end = target.unwrap_or(pointer);
  let delta = end - start;
  let color = if target.is_some() {
    palette.success
  } else {
    palette.muted
  };
  let moved = ViewTransform::centered(view.scale, end, item.world_point(anchor));
  let screen = |p| moved.world_to_screen(item.world_point(p));
  if delta.length() > 1.0 {
    painter.line_segment([start, end], Stroke::new(1.2, color));
  }
  // Крупные планы предварительно показываем рамкой, без повторной отрисовки всего файла.
  let corners = item.bounds.corners().map(screen);
  for i in 0..4 {
    painter.line_segment(
      [corners[i], corners[(i + 1) % 4]],
      Stroke::new(1.0, color.gamma_multiply(0.65)),
    );
  }
  if item.primitives.len() > 4000 {
    return;
  }
  let mut remaining = 20_000;
  for (i, primitive) in item.primitives.iter().enumerate() {
    if !item.appearance.primitive_diagnostic(i) {
      continue;
    }
    match primitive {
      Primitive::Point(p) => {
        painter.circle_filled(screen(*p), 2.0, color);
      }
      Primitive::Path { points, closed, .. } => {
        if points.len() > remaining {
          break;
        }
        remaining -= points.len();
        let mut path: Vec<_> = points
          .iter()
          .copied()
          .map(screen)
          .filter(|p| p.is_finite())
          .collect();
        path.dedup();
        if *closed
          && path.first() != path.last()
          && let Some(&first) = path.first()
        {
          path.push(first);
        }
        if path.len() >= 2 {
          painter.add(egui::Shape::line(
            path,
            Stroke::new(1.2, color.gamma_multiply(0.65)),
          ));
        }
      }
    }
  }
}

pub(super) fn seams(item: &DrawingItem) -> impl Iterator<Item = (usize, [Point; 2])> + '_ {
  item
    .appearance
    .source_curves
    .iter()
    .filter(|&(&i, _)| item.appearance.primitive_visible(i))
    .filter_map(|(&i, source)| source.seam().map(|ends| (i, ends)))
}

pub(super) fn paint_seams(painter: &egui::Painter, item: &DrawingItem, view: ViewTransform) {
  let palette = Palette::get(painter.ctx());
  let clip = painter.clip_rect();
  let screen = |p| view.world_to_screen(item.world_point(p));
  let mut occupied = HashSet::new();
  for (_, [start, end]) in seams(item) {
    let a = screen(start);
    let b = screen(end);
    if occupied.len() >= 500 {
      break;
    }
    if a.distance(b) < 0.5 {
      if clip.contains(a) && occupied.insert((cell(a, 16.0), "Н/К")) {
        painter.circle_stroke(a, 7.0, Stroke::new(1.7, palette.warning));
        painter.circle_filled(a, 3.2, palette.success);
        tag(
          painter,
          a + egui::vec2(10.0, -9.0),
          Align2::LEFT_CENTER,
          "Н/К",
          palette.text,
        );
      }
    } else {
      for (p, label, tint, align, dx) in [
        (a, "Н", palette.success, Align2::RIGHT_CENTER, -9.0),
        (b, "К", palette.warning, Align2::LEFT_CENTER, 9.0),
      ] {
        if clip.contains(p) && occupied.insert((cell(p, 16.0), label)) {
          painter.circle_stroke(p, 6.0, Stroke::new(1.7, tint));
          tag(painter, p + egui::vec2(dx, -9.0), align, label, tint);
        }
      }
    }
  }
}

fn cell(p: Pos2, size: f32) -> (i32, i32) {
  ((p.x / size).floor() as i32, (p.y / size).floor() as i32)
}

fn tag(painter: &egui::Painter, p: Pos2, align: Align2, label: &str, tint: Color32) {
  let g = painter.layout_no_wrap(label.to_owned(), FontId::proportional(11.0), tint);
  let r = align.anchor_size(p, g.size());
  painter.rect_filled(
    r.expand2(egui::vec2(3.0, 1.0)),
    2.0,
    Palette::get(painter.ctx()).canvas,
  );
  painter.galley(r.min, g, tint);
}

pub(super) fn paint_source(painter: &egui::Painter, item: &DrawingItem, view: ViewTransform) {
  let clip = painter.clip_rect();
  let palette = Palette::get(painter.ctx());
  let screen = |p| view.world_to_screen(item.world_point(p));
  let arc_color = palette.drawing_color(Color32::from_rgb(146, 57, 175));
  let mut arc_budget = 20_000usize;
  let local = Bounds::from_points(
    [
      clip.left_top(),
      clip.right_top(),
      clip.right_bottom(),
      clip.left_bottom(),
    ]
    .map(|p| item.local_point(view.screen_to_world(p))),
  );
  let index = &item.appearance.render_index;
  let candidates = if let Some(bounds) = local.filter(|_| index.matches(item.primitives.len())) {
    index.query(bounds)
  } else {
    (0..item.primitives.len()).collect()
  };
  let mut occupied = HashSet::new();
  let mut capped = false;
  let mut best = None::<(f32, Pos2, Point, Kind)>;
  let pointer = painter
    .ctx()
    .pointer_hover_pos()
    .filter(|p| clip.contains(*p));
  let mut node = |point: Point, kind| {
    let pos = screen(point);
    if !clip.contains(pos) {
      return;
    }
    if let Some(distance) = pointer.map(|p| p.distance(pos)).filter(|&d| d <= 8.0)
      && best.is_none_or(|(old, ..)| distance < old)
    {
      best = Some((distance, pos, point, kind));
    }
    if occupied.len() >= 1800 {
      capped = true;
      return;
    }
    if !occupied.insert(cell(pos, 7.0)) {
      return;
    }
    match kind {
      Kind::Vertex => {
        painter.circle_filled(pos, 3.0, palette.accent);
      }
      Kind::Center => {
        for axis in [egui::vec2(4.0, 0.0), egui::vec2(0.0, 4.0)] {
          painter.line_segment([pos - axis, pos + axis], Stroke::new(1.6, palette.success));
        }
      }
      Kind::Control | Kind::Fit => {
        let rect = Rect::from_center_size(pos, egui::vec2(6.0, 6.0));
        painter.rect_stroke(
          rect,
          0.0,
          Stroke::new(
            1.4,
            if kind == Kind::Control {
              palette.warning
            } else {
              palette.accent
            },
          ),
          StrokeKind::Inside,
        );
      }
    }
  };
  let mut trace = |points: &[Point]| {
    if points.len() > arc_budget {
      arc_budget = 0;
      return;
    }
    arc_budget -= points.len();
    let mut positions: Vec<_> = points
      .iter()
      .copied()
      .map(screen)
      .filter(|p| p.is_finite())
      .collect();
    positions.dedup();
    if positions.len() >= 2 {
      painter.add(egui::Shape::line(positions, Stroke::new(2.0, arc_color)));
    }
  };
  for i in candidates {
    if !item.appearance.primitive_diagnostic(i) {
      continue;
    }
    let primitive = &item.primitives[i];
    if let Some(source) = item.appearance.source_curves.get(&i) {
      if let Primitive::Path { points, curves, .. } = primitive {
        if source.arc_path {
          trace(points);
        }
        for &segment in &source.arc_segments {
          match curves.get(segment) {
            Some(MeasureCurve::Round(arc)) => {
              let sample = std::array::from_fn::<_, 73, _>(|j| {
                arc.point_at(arc.start + arc.sweep * j as f64 / 72.0)
              });
              trace(&sample);
            }
            Some(MeasureCurve::Polyline { points, .. }) => trace(points),
            _ => {}
          }
        }
      }
    } else {
      match primitive {
        Primitive::Point(point) => node(*point, Kind::Vertex),
        Primitive::Path { curves, .. } => {
          if let [MeasureCurve::Line { start, end }] = curves.as_slice() {
            node(*start, Kind::Vertex);
            node(*end, Kind::Vertex);
          }
        }
      }
    }
  }
  // Управляющая точка может лежать за габаритом самой кривой.
  for (&i, source) in &item.appearance.source_curves {
    if item.appearance.primitive_visible(i) {
      for &(point, kind) in &source.nodes {
        node(point, kind);
      }
    }
  }
  if capped || arc_budget == 0 {
    tag(
      painter,
      clip.left_top() + egui::vec2(8.0, 10.0),
      Align2::LEFT_CENTER,
      "Плотные метки · приблизьте участок",
      palette.muted,
    );
  }
  if let Some((_, pos, p, kind)) = best {
    let label = match kind {
      Kind::Vertex => "Точка",
      Kind::Center => "Центр",
      Kind::Control => "Управляющая точка",
      Kind::Fit => "Точка прохождения",
    };
    tag(
      painter,
      pos + egui::vec2(9.0, 10.0),
      Align2::LEFT_TOP,
      &format!(
        "{label} · {} {}",
        origin::coordinates(p, item.units),
        item.units.label()
      ),
      palette.text,
    );
  }
}

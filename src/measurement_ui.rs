use eframe::egui::{self, Color32, FontId, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2};

use crate::{
  geometry::{DrawingItem, Point, RoundCurve, ViewTransform},
  line_batch::{paint_path, paint_segment},
  measurement::{Dimension, DimensionKind, MeasurementState, Snap, level_label},
  region::RegionElevation,
  theme::Palette,
};

pub fn show_elevation_choice(
  context: &egui::Context,
  items: &[DrawingItem],
  measurements: &mut MeasurementState,
) {
  let Some((index, choices)) = measurements.pending_elevation() else {
    return;
  };
  let Some(item) = items.get(index).filter(|item| item.is_visible()) else {
    measurements.cancel();
    return;
  };
  let mut choice = None;
  let mut next = false;
  let mut cancel = false;
  egui::Modal::new(egui::Id::new("region_elevation")).show(context, |ui| {
    ui.set_max_width(440.0);
    ui.heading("Выбор высоты для измерения");
    ui.label(format!("Файл №{} · {}", index + 1, item.name));
    if choices.varying {
      ui.label("В выбранной области есть объекты с переменной или неизвестной высотой Z. Их можно учесть только в общей проекции.");
    } else {
      ui.label("В выбранной области есть объекты на разных высотах Z. В общей проекции они могут перекрывать друг друга или образовать отверстия.");
    }
    if !choices.levels.is_empty() {
      ui.add_space(6.0);
      ui.strong("Измерить только один уровень");
      egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
          for &level in &choices.levels {
            if ui.button(level_label(item, level)).clicked() {
              choice = Some(RegionElevation::Level(level));
            }
          }
        });
      });
    }
    ui.add_space(6.0);
    ui.separator();
    ui.label("В общей проекции все видимые линии выбранной области совмещаются на плоскости XY.");
    if ui.button("Измерить общую проекцию XY").clicked() {
      choice = Some(RegionElevation::Projection);
    }
    if let Some(message) = &measurements.notice {
      ui.colored_label(Palette::get(context).warning, message);
    }
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
      if measurements.region_target().is_some_and(|(_, count)| count > 1) {
        next = ui.button("Другой файл").clicked();
      }
      cancel = ui.button("Отмена").clicked();
    });
  });
  if cancel {
    measurements.cancel();
  } else if next {
    measurements.next_region_target();
  } else if let Some(choice) = choice {
    measurements.choose_elevation(items, choice);
  }
}

pub fn paint_dimension(
  painter: &Painter,
  dimension: &Dimension,
  item: &DrawingItem,
  transform: ViewTransform,
  font_size: f32,
  preview: bool,
) {
  let color = if preview {
    Palette::get(painter.ctx()).success
  } else {
    Palette::get(painter.ctx()).dimension
  };
  let stroke = Stroke::new(1.3, color);
  let screen = |point: Point| transform.world_to_screen_f64(item.world_point(point));
  let segment = |a, b| paint_segment(painter, [a, b], stroke);
  let label_position = match dimension.kind {
    DimensionKind::Linear { start, end } => {
      let length = (end.x - start.x).hypot(end.y - start.y);
      if length < 1.0e-9 {
        return;
      }
      let normal = Point::new(-(end.y - start.y) / length, (end.x - start.x) / length);
      let offset =
        (dimension.label.x - start.x) * normal.x + (dimension.label.y - start.y) * normal.y;
      let a = screen(start);
      let b = screen(end);
      let da = screen(Point::new(
        start.x + normal.x * offset,
        start.y + normal.y * offset,
      ));
      let db = screen(Point::new(
        end.x + normal.x * offset,
        end.y + normal.y * offset,
      ));
      let direction = direction(da, db);
      let outside = length * transform.local_scale(item) < 65.0;
      for (source, target) in [(a, da), (b, db)] {
        let extension = unit_vector(source, target);
        segment(
          shifted(source, extension * 3.0),
          shifted(target, extension * 6.0),
        );
        painter.circle_filled(source.to_pos2(), 2.0, color);
      }
      let extra = if outside { 14.0 } else { 0.0 };
      segment(
        shifted(da, -direction * extra),
        shifted(db, direction * extra),
      );
      let arrow_sign = if outside { -1.0 } else { 1.0 };
      arrow(painter, da.to_pos2(), direction * arrow_sign, color);
      arrow(painter, db.to_pos2(), -direction * arrow_sign, color);
      let middle = Point::new(
        (start.x + end.x) * 0.5 + normal.x * offset,
        (start.y + end.y) * 0.5 + normal.y * offset,
      );
      screen(middle).to_pos2() + Vec2::new(0.0, -font_size * 0.8 - 4.0)
    }
    DimensionKind::Round { curve, diameter } => {
      let center = screen(curve.center);
      let label = screen(dimension.label);
      center_mark(painter, center.to_pos2(), color);
      if diameter {
        let edge = curve.nearest(dimension.label);
        let a = screen(Point::new(
          2.0 * curve.center.x - edge.x,
          2.0 * curve.center.y - edge.y,
        ));
        let b = screen(edge);
        let direction = direction(a, b);
        let outside = curve.radius * transform.local_scale(item) * 2.0 < 65.0;
        let extra = if outside { 14.0 } else { 0.0 };
        segment(
          shifted(a, -direction * extra),
          shifted(b, direction * extra),
        );
        segment(b, label);
        let sign = if outside { -1.0 } else { 1.0 };
        arrow(painter, a.to_pos2(), direction * sign, color);
        arrow(painter, b.to_pos2(), -direction * sign, color);
      } else {
        let edge = screen(curve.nearest(dimension.label));
        segment(center, edge);
        segment(edge, label);
        let base_direction = if (label.x - center.x).hypot(label.y - center.y)
          > curve.radius * transform.local_scale(item)
        {
          direction(edge, label)
        } else {
          direction(edge, center)
        };
        arrow(painter, edge.to_pos2(), base_direction, color);
      }
      label.to_pos2()
    }
    DimensionKind::Angle {
      first,
      vertex,
      last,
    } => {
      let center = screen(vertex);
      let label = screen(dimension.label);
      let radius = (label.x - center.x).hypot(label.y - center.y).max(24.0);
      let start = (first.y - vertex.y).atan2(first.x - vertex.x) + item.rotation.radians();
      let sweep = crate::measurement::angle_radians(first, vertex, last);
      let points: Vec<_> = (0..=64)
        .map(|i| {
          let angle = start + sweep * i as f64 / 64.0;
          Point::new(
            center.x + angle.cos() * radius,
            center.y - angle.sin() * radius,
          )
        })
        .collect();
      for (source, endpoint) in [(screen(first), points[0]), (screen(last), points[64])] {
        segment(center, source);
        segment(source, endpoint);
      }
      arrow(
        painter,
        points[0].to_pos2(),
        direction(points[0], points[1]),
        color,
      );
      arrow(
        painter,
        points[64].to_pos2(),
        direction(points[64], points[63]),
        color,
      );
      let middle = points[32];
      paint_path(painter, &points, false, &|p| p, stroke);
      center_mark(painter, center.to_pos2(), color);
      middle.to_pos2() + direction(center, middle) * (font_size + 8.0)
    }
    DimensionKind::Region(ref region) => {
      if preview {
        for boundary in region.boundaries.iter().chain(&region.slits) {
          paint_path(painter, boundary, false, &screen, Stroke::new(2.5, color));
        }
      }
      screen(dimension.label).to_pos2()
    }
  };
  paint_label(
    painter,
    label_position,
    dimension.text(item),
    font_size,
    color,
  );
}

fn arrow(painter: &Painter, tip: Pos2, base_direction: Vec2, color: Color32) {
  let perpendicular = Vec2::new(-base_direction.y, base_direction.x);
  painter.add(egui::Shape::convex_polygon(
    vec![
      tip,
      tip + base_direction * 8.0 + perpendicular * 3.0,
      tip + base_direction * 8.0 - perpendicular * 3.0,
    ],
    color,
    Stroke::NONE,
  ));
}

fn shifted(point: Point, delta: Vec2) -> Point {
  Point::new(point.x + delta.x as f64, point.y + delta.y as f64)
}

fn unit_vector(a: Point, b: Point) -> Vec2 {
  let (x, y) = (b.x - a.x, b.y - a.y);
  let length = x.hypot(y);
  if length < 1.0e-6 {
    return Vec2::ZERO;
  }
  Vec2::new((x / length) as f32, (y / length) as f32)
}

fn direction(a: Point, b: Point) -> Vec2 {
  let unit = unit_vector(a, b);
  if unit == Vec2::ZERO { Vec2::X } else { unit }
}

fn paint_label(painter: &Painter, center: Pos2, text: String, font_size: f32, color: Color32) {
  let galley = painter.layout_no_wrap(text, FontId::proportional(font_size), color);
  let position = center - galley.size() * 0.5;
  painter.rect_filled(
    Rect::from_min_size(position, galley.size()).expand2(Vec2::new(5.0, 3.0)),
    3.0,
    Palette::get(painter.ctx()).panel,
  );
  painter.galley(position, galley, color);
}

fn center_mark(painter: &Painter, point: Pos2, color: Color32) {
  let stroke = Stroke::new(1.0, color);
  painter.line_segment(
    [point - Vec2::new(5.0, 0.0), point + Vec2::new(5.0, 0.0)],
    stroke,
  );
  painter.line_segment(
    [point - Vec2::new(0.0, 5.0), point + Vec2::new(0.0, 5.0)],
    stroke,
  );
}

pub fn paint_snap(painter: &Painter, snap: Snap, item: &DrawingItem, transform: ViewTransform) {
  let position = transform.world_to_screen(item.world_point(snap.point));
  let color = Palette::get(painter.ctx()).success;
  painter.rect_stroke(
    Rect::from_center_size(position, Vec2::splat(10.0)),
    1.0,
    Stroke::new(2.0, color),
    StrokeKind::Middle,
  );
  painter.text(
    position + Vec2::new(10.0, 12.0),
    egui::Align2::LEFT_TOP,
    format!(
      "{}{}",
      snap.kind.label(),
      if snap.approximate { " ≈" } else { "" }
    ),
    FontId::proportional(12.0),
    color,
  );
}

pub fn paint_round_highlight(
  painter: &Painter,
  curve: RoundCurve,
  item: &DrawingItem,
  transform: ViewTransform,
) {
  let points = std::array::from_fn::<_, 97, _>(|index| {
    curve.point_at(curve.start + curve.sweep * index as f64 / 96.0)
  });
  paint_path(
    painter,
    &points,
    false,
    &|p| transform.world_to_screen_f64(item.world_point(p)),
    Stroke::new(2.5, Palette::get(painter.ctx()).success),
  );
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::geometry::{Bounds, DrawingItem, LengthUnit, Point, ViewTransform};
  use crate::measurement::Dimension;
  use eframe::egui;

  #[test]
  fn rendered_dimension_keeps_source_value_when_detail_is_enlarged() {
    let item = DrawingItem {
      rotation: Default::default(),
      appearance: Default::default(),
      path: "detail.dxf".into(),
      name: "detail".into(),
      primitives: vec![],
      bounds: Bounds {
        min: Point::default(),
        max: Point::new(100.0, 100.0),
      },
      offset: Point::new(200.0, 0.0),
      scale: 2.0,
      unsupported_entities: 0,
      units: LengthUnit::from_dxf_code(4),
    };
    let dimension = Dimension::linear(
      0,
      Point::default(),
      Point::new(30.0, 40.0),
      Point::new(50.0, 60.0),
    );
    let context = egui::Context::default();
    let mut output = context.run_ui(Default::default(), |ui| {
      paint_dimension(
        ui.painter(),
        &dimension,
        &item,
        ViewTransform::new(2.0, egui::pos2(0.0, 400.0)),
        16.0,
        false,
      );
    });
    output.textures_delta.clear();
    assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
      egui::Shape::Text(text) if text.galley.job.text == "50 мм")));
  }
}

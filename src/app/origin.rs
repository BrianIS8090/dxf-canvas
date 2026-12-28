use super::*;
use crate::geometry::LengthUnit;

struct PositionReport {
  bounds: Bounds,
  objects: Vec<usize>,
  negative: Vec<usize>,
}

impl PositionReport {
  fn new(item: &DrawingItem) -> Self {
    let mut report = Self {
      bounds: Bounds::empty(),
      objects: Vec::new(),
      negative: Vec::new(),
    };
    for (index, object) in item.appearance.elevations.iter().enumerate() {
      if !item.appearance.visible(&object.style) || !object.bounds.is_valid() {
        continue;
      }
      report.objects.push(index);
      report.bounds.include_bounds(object.bounds);
      let min = object.bounds.min;
      if min.x * item.units.factor() < -1e-9 || min.y * item.units.factor() < -1e-9 {
        report.negative.push(index);
      }
    }
    report
  }
}

fn number(value: f64) -> String {
  if value.abs() < 1e-9 {
    return "0.000".to_owned();
  }
  let sign = if value < 0.0 { "−" } else { "" };
  let magnitude = value.abs();
  if magnitude < 0.001 {
    format!("{sign}{magnitude:.3e}")
  } else {
    format!("{sign}{magnitude:.3}")
  }
}

pub(super) fn coordinates(p: Point, units: LengthUnit) -> String {
  format!(
    "X {}   Y {}",
    number(p.x * units.factor()),
    number(p.y * units.factor())
  )
}

fn with_origin(item: &DrawingItem, bounds: Bounds) -> Bounds {
  let mut frame = item.world_bounds(bounds);
  let zero = item.world_point(Point::default());
  frame.include(zero);
  let radius = item.scale;
  frame.include_bounds(crate::spatial::neighborhood(zero, radius));
  frame
}

#[derive(Default)]
pub(super) struct OriginCheck {
  pub enabled: bool,
  report: Option<(usize, PositionReport)>,
  selected: Option<usize>,
  negative_only: bool,
}

impl OriginCheck {
  pub fn invalidate(&mut self) {
    self.report = None;
    self.selected = None;
  }

  pub fn panel(
    &mut self,
    ui: &mut egui::Ui,
    index: usize,
    item: &DrawingItem,
    just_enabled: bool,
  ) -> Option<Bounds> {
    if self
      .report
      .as_ref()
      .is_none_or(|(owner, _)| *owner != index)
    {
      self.invalidate();
      self.report = Some((index, PositionReport::new(item)));
    }
    let (_, report) = self.report.as_ref()?;
    if report.objects.is_empty() {
      ui.label("На видимых слоях нет доступных объектов.");
      return None;
    }
    let mut focus = just_enabled.then(|| with_origin(item, report.bounds));
    ui.label(RichText::new(format!("Габариты видимых объектов, {}", item.units.label())).strong())
      .on_hover_text("Координаты в системе файла с учётом вставок блоков. Для текста и сложных кривых границы оценочные. Графика размеров исключена.");
    let b = report.bounds;
    for (name, p) in [("Мин.", b.min), ("Макс.", b.max), ("Центр", b.center())] {
      ui.label(RichText::new(format!("{name}   {}", coordinates(p, item.units))).small());
    }
    if item.unsupported_entities > 0 {
      ui.colored_label(
        Palette::get(ui.ctx()).warning,
        "Проверены только отображаемые объекты.",
      );
    }
    ui.horizontal_wrapped(|ui| {
      if ui.button("Вписать с нулём").clicked() {
        focus = Some(with_origin(item, b));
        self.selected = None;
      }
      if ui.button("К чертежу").clicked() {
        focus = Some(item.world_bounds(b));
        self.selected = None;
      }
    });
    ui.horizontal_wrapped(|ui| {
      if ui
        .selectable_label(
          !self.negative_only,
          format!("Все ({})", report.objects.len()),
        )
        .clicked()
      {
        self.negative_only = false;
      }
      if ui
        .selectable_label(
          self.negative_only,
          format!("X < 0 или Y < 0 ({})", report.negative.len()),
        )
        .clicked()
      {
        self.negative_only = true;
        self.selected = None;
      }
    });
    let indices = if self.negative_only {
      &report.negative
    } else {
      &report.objects
    };
    if indices.is_empty() {
      ui.label("Все габариты в области X ≥ 0, Y ≥ 0.");
    } else {
      let height =
        ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y;
      egui::ScrollArea::vertical()
        .id_salt(("xy_rows", index, self.negative_only))
        .max_height(128.0)
        .auto_shrink([false, true])
        .show_rows(ui, height, indices.len(), |ui, rows| {
          for row in rows {
            let id = indices[row];
            let object = &item.appearance.elevations[id];
            let layer = &item.appearance.layers[object.style.layer].name;
            let title = object.source.split('/').next().unwrap_or(&object.source);
            let text = format!("{title}  ·  {layer}");
            if ui
              .add_sized(
                [ui.available_width(), height],
                egui::Button::selectable(self.selected == Some(id), text).truncate(),
              )
              .on_hover_text(format!(
                "{}\nСлой «{}»\nЦентр габаритов  {}",
                object.source,
                layer,
                coordinates(object.bounds.center(), item.units)
              ))
              .clicked()
            {
              self.selected = Some(id);
              focus = Some(with_origin(item, object.bounds));
            }
          }
        });
    }
    if let Some(id) = self.selected {
      let object = &item.appearance.elevations[id];
      let b = object.bounds;
      ui.label(RichText::new("Выбранный объект").strong());
      for (label, p) in [("Мин.", b.min), ("Макс.", b.max), ("Центр", b.center())] {
        ui.label(RichText::new(format!("{label}   {}", coordinates(p, item.units))).small());
      }
      if ui.button("Приблизить объект").clicked() {
        let mut frame = b;
        frame.include_bounds(crate::spatial::neighborhood(
          b.center(),
          1.0 / item.units.factor(),
        ));
        focus = Some(item.world_bounds(frame));
      }
    }
    ui.separator();
    focus
  }

  pub fn paint(
    &self,
    painter: &egui::Painter,
    index: usize,
    item: &DrawingItem,
    view: ViewTransform,
  ) {
    if !self.enabled {
      return;
    }
    let screen = |p| view.world_to_screen(item.world_point(p));
    let zero = screen(Point::default());
    if !zero.is_finite() {
      return;
    }
    let clip = painter.clip_rect();
    let palette = Palette::get(painter.ctx());
    let x_color = palette.drawing_color(Color32::from_rgb(207, 68, 64));
    let y_color = palette.success;
    // Проецируем центр окна на оси в исходных координатах. Ноль может быть далеко за экраном.
    let local = item.local_point(view.screen_to_world(clip.center()));
    let (s, c) = item.rotation.radians().sin_cos();
    for (axis, direction, color, label) in [
      (
        Point::new(local.x, 0.0),
        egui::vec2(c as f32, -s as f32),
        x_color,
        "X",
      ),
      (
        Point::new(0.0, local.y),
        egui::vec2(-s as f32, -c as f32),
        y_color,
        "Y",
      ),
    ] {
      let center = screen(axis);
      let extent = direction * clip.size().length();
      if center.is_finite() && center.distance(clip.center()) < clip.size().length() {
        painter.line_segment(
          [center - extent, center + extent],
          Stroke::new(1.0, color.gamma_multiply(0.6)),
        );
      }
      if clip.contains(zero) {
        painter.arrow(zero, direction * 31.0, Stroke::new(1.8, color));
        painter.text(
          zero + direction * 41.0,
          Align2::CENTER_CENTER,
          label,
          FontId::proportional(13.0),
          color,
        );
      }
    }
    if let Some((owner, _)) = &self.report
      && *owner == index
      && let Some(object) = self
        .selected
        .and_then(|id| item.appearance.elevations.get(id))
      && item.appearance.visible(&object.style)
    {
      let project = |p| view.world_to_screen_f64(item.world_point(p));
      let center = project(object.bounds.center());
      if center.to_pos2().is_finite() {
        crate::line_batch::paint_segment(
          painter,
          [project(Point::default()), center],
          Stroke::new(1.2, palette.accent),
        );
        painter.circle_stroke(center.to_pos2(), 5.0, Stroke::new(2.0, palette.accent));
        crate::line_batch::paint_path(
          painter,
          &object.bounds.corners(),
          true,
          &project,
          Stroke::new(2.0, palette.accent),
        );
      }
    }
    if clip.contains(zero) {
      painter.circle(zero, 4.0, palette.canvas, Stroke::new(2.0, palette.text));
      painter.text(
        zero + egui::vec2(7.0, 7.0),
        Align2::LEFT_TOP,
        "(0, 0)",
        FontId::proportional(13.0),
        palette.text,
      );
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use dxf::{
    Drawing,
    entities::{Circle, Entity, EntityType, Insert, Line},
    enums::{AcadVersion, Units},
  };

  #[test]
  fn source_bounds_follow_block_and_layers_but_ignore_canvas_placement() {
    let mut drawing = Drawing::new();
    drawing.header.version = AcadVersion::R2000;
    drawing.header.default_drawing_units = Units::Inches;
    drawing.add_block(dxf::Block {
      name: "A".into(),
      entities: vec![Entity::new(EntityType::Circle(Circle {
        center: dxf::Point::new(2.0, 0.0, 0.0),
        radius: 1.0,
        ..Default::default()
      }))],
      ..Default::default()
    });
    let mut block = Entity::new(EntityType::Insert(Insert {
      name: "A".into(),
      location: dxf::Point::new(-4.0, 5.0, 0.0),
      rotation: 90.0,
      ..Default::default()
    }));
    block.common.layer = "Block".into();
    drawing.add_entity(block);
    drawing.add_entity(Entity::new(EntityType::Line(Line::new(
      dxf::Point::new(0.0, 0.0, 0.0),
      dxf::Point::new(10.0, 3.0, 0.0),
    ))));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("origin.dxf");
    drawing.save_file(&path).unwrap();
    let mut item = crate::dxf_import::load_dxf(&path).unwrap();
    item.offset = Point::new(1500.0, 300.0);
    item.scale = 3.0;
    item.rotation = crate::geometry::Rotation::new(1.1);
    let report = PositionReport::new(&item);
    assert_eq!(report.objects.len(), 2);
    assert_eq!(report.negative.len(), 1);
    assert_eq!(report.bounds.min, Point::new(-5.0, 0.0));
    assert_eq!(report.bounds.max, Point::new(10.0, 8.0));
    assert_eq!(
      coordinates(report.bounds.min, item.units),
      "X −127.000   Y 0.000"
    );
    let frame = with_origin(&item, report.bounds);
    for p in [Point::default(), report.bounds.min, report.bounds.max] {
      let w = item.world_point(p);
      assert!(w.x >= frame.min.x && w.x <= frame.max.x && w.y >= frame.min.y && w.y <= frame.max.y);
    }
    item
      .appearance
      .layers
      .iter_mut()
      .find(|l| l.name == "Block")
      .unwrap()
      .visible = false;
    let visible = PositionReport::new(&item);
    assert_eq!(visible.bounds.min, Point::default());
    assert_eq!(visible.bounds.max, Point::new(10.0, 3.0));
    assert!(visible.negative.is_empty());
  }
}

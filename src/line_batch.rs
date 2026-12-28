use crate::geometry::Point;
use eframe::egui::{
  self,
  epaint::{Mesh, Shape, tessellator::Path},
};

/// За этим пределом округление экранных координат может превысить 0,02 пикселя.
pub fn needs_clipping(p: egui::Pos2) -> bool {
  !p.is_finite() || p.x.abs().max(p.y.abs()) > 262_144.0
}

/// Доли исходной длины в начале и конце видимого участка, в том числе для штриховки.
pub fn clip_line(a: Point, b: Point, rect: egui::Rect) -> Option<(f64, f64)> {
  let mut low = 0.0_f64;
  let mut high = 1.0_f64;
  for (a, b, min, max) in [
    (a.x, b.x, rect.min.x as f64, rect.max.x as f64),
    (a.y, b.y, rect.min.y as f64, rect.max.y as f64),
  ] {
    let delta = b - a;
    if delta.abs() < 1.0e-12 {
      if a < min || a > max {
        return None;
      }
    } else {
      let start = (min - a) / delta;
      let end = (max - a) / delta;
      low = low.max(start.min(end));
      high = high.min(start.max(end));
      if high < low {
        return None;
      }
    }
  }
  Some((low, high))
}

fn visible_segment([a, b]: [Point; 2], clip: egui::Rect) -> Option<[egui::Pos2; 2]> {
  let (start, end) = clip_line(a, b, clip)?;
  let at = |t| Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t).to_pos2();
  let segment = [at(start), at(end)];
  segment.iter().all(|p| p.is_finite()).then_some(segment)
}

pub fn paint_segment(painter: &egui::Painter, points: [Point; 2], stroke: egui::Stroke) {
  let mut screen = points.map(Point::to_pos2);
  if screen.into_iter().any(needs_clipping) {
    let Some(segment) = visible_segment(points, painter.clip_rect().expand(stroke.width + 1.0))
    else {
      return;
    };
    screen = segment;
  }
  painter.line_segment(screen, stroke);
}

/// У обычных контуров сохраняем соединения вершин. Дальние сегменты обрезаем
/// до понижения точности и собираем в общую сетку без линий между разрывами.
pub fn paint_path(
  painter: &egui::Painter,
  points: &[Point],
  closed: bool,
  project: &impl Fn(Point) -> Point,
  stroke: egui::Stroke,
) {
  let close = points
    .first()
    .filter(|_| closed && points.first() != points.last());
  let projected = points.iter().chain(close).copied().map(project);
  let mut path = Vec::with_capacity(points.len() + usize::from(close.is_some()));
  for p in projected.clone() {
    let position = p.to_pos2();
    if needs_clipping(position) {
      let mut lines = LineBatch::new(painter);
      lines.projected_path(projected, stroke);
      lines.finish();
      return;
    }
    if path.last() != Some(&position) {
      path.push(position);
    }
  }
  if path.len() >= 2 {
    painter.add(Shape::line(path, stroke));
  }
}

/// Объединяет соседние прямые; кривые и тексты сохраняют свой порядок отрисовки.
pub struct LineBatch<'a> {
  painter: &'a egui::Painter,
  path: Path,
  mesh: Mesh,
  feathering: f32,
  shapes: Vec<Shape>,
}

impl<'a> LineBatch<'a> {
  pub fn new(painter: &'a egui::Painter) -> Self {
    Self {
      painter,
      path: Path::default(),
      mesh: Mesh::default(),
      feathering: 1.0 / painter.ctx().pixels_per_point(),
      shapes: Vec::new(),
    }
  }

  pub fn projected_path(&mut self, mut points: impl Iterator<Item = Point>, stroke: egui::Stroke) {
    if let Some(mut a) = points.next() {
      for b in points {
        self.projected_line([a, b], stroke);
        a = b;
      }
    }
  }

  pub fn projected_line(&mut self, points: [Point; 2], stroke: egui::Stroke) {
    // Дальние концы могут находиться в миллиардах пикселей от центра вида.
    // Сначала обрезаем отрезок, иначе пропадает даже заметное смещение линии.
    if let Some(screen) =
      visible_segment(points, self.clip_rect().expand(stroke.width.max(2.0) + 1.0))
    {
      self.line(screen, stroke);
    }
  }

  pub fn line(&mut self, points: [egui::Pos2; 2], stroke: egui::Stroke) {
    if !points.iter().all(|p| p.is_finite()) {
      return;
    }
    if points[0] == points[1] {
      self.push(Shape::circle_filled(
        points[0],
        stroke.width * 0.5,
        stroke.color,
      ));
      return;
    }
    self.path.clear();
    self.path.add_line_segment(points);
    self
      .path
      .stroke_open(self.feathering, &stroke.into(), &mut self.mesh);
    if self.mesh.vertices.len() >= 32_768 {
      self.flush();
    }
  }

  pub fn flush(&mut self) {
    if !self.mesh.is_empty() {
      self
        .shapes
        .push(Shape::mesh(std::mem::take(&mut self.mesh)));
    }
  }

  pub fn push(&mut self, shape: Shape) {
    self.flush();
    self.shapes.push(shape);
  }

  pub fn clip_rect(&self) -> egui::Rect {
    self.painter.clip_rect()
  }

  pub fn finish(&mut self) {
    self.flush();
    // Один доступ к списку интерфейса вместо десятков тысяч отдельных блокировок.
    self.painter.extend(std::mem::take(&mut self.shapes));
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn grouped_lines_match_regular_strokes_including_color_width_and_dpi() {
    for dpi in [1.0, 2.0] {
      let render = |grouped: bool| {
        let context = egui::Context::default();
        context.set_pixels_per_point(dpi);
        let mut output = context.run_ui(Default::default(), |ui| {
          let mut batch = LineBatch::new(ui.painter());
          for (i, width) in [0.7, 1.0, 2.5].into_iter().enumerate() {
            let points = [
              egui::pos2(10.25, 10.5 + i as f32 * 20.0),
              egui::pos2(180.75, 17.25 + i as f32 * 20.0),
            ];
            let stroke = egui::Stroke::new(
              width,
              egui::Color32::from_rgba_unmultiplied(30, 160, 220, 170),
            );
            if grouped {
              batch.line(points, stroke);
            } else {
              ui.painter().add(Shape::line(points.to_vec(), stroke));
            }
          }
          batch.finish();
        });
        output.textures_delta.clear();
        let mut mesh = Mesh::default();
        for primitive in context.tessellate(output.shapes, output.pixels_per_point) {
          if let egui::epaint::Primitive::Mesh(part) = primitive.primitive {
            mesh.append(part);
          }
        }
        mesh
      };
      let regular = render(false);
      let grouped = render(true);
      assert_eq!(regular.vertices, grouped.vertices);
      assert_eq!(regular.indices, grouped.indices);
    }
  }
}

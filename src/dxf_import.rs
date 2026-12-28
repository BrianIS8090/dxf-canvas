use std::path::{Path, PathBuf};

use dxf::{
  Drawing,
  entities::{Entity, EntityType},
};
use thiserror::Error;

use crate::cad_scene::EllipseArc;
use crate::elevation::{Transform3, ellipse_minor_axis, positive_sweep};
use crate::geometry::{
  Bounds, DrawingItem, LengthUnit, MeasureCurve, Point, Primitive, RoundCurve,
};

const CURVE_SEGMENTS: usize = 72;

#[derive(Debug, Error)]
pub enum ImportError {
  #[error("не удалось прочитать данные DXF: {0}")]
  Supplemental(#[from] std::io::Error),
  #[error("не удалось прочитать DXF: {0}")]
  Read(#[from] dxf::DxfError),
  #[error("В файле нет поддерживаемой двумерной геометрии. {0}")]
  NoGeometry(String),
  #[error("не удалось определить имя файла")]
  MissingFileName,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Transform2 {
  a: f64,
  b: f64,
  c: f64,
  d: f64,
  tx: f64,
  ty: f64,
  horizontal: bool,
}

impl Transform2 {
  pub(crate) const IDENTITY: Self = Self {
    a: 1.0,
    b: 0.0,
    c: 0.0,
    d: 1.0,
    tx: 0.0,
    ty: 0.0,
    horizontal: true,
  };

  pub(crate) fn apply(self, point: Point) -> Point {
    Point::new(
      self.a * point.x + self.c * point.y + self.tx,
      self.b * point.x + self.d * point.y + self.ty,
    )
  }

  pub(crate) fn vector(self, point: Point) -> Point {
    Point::new(
      self.a * point.x + self.c * point.y,
      self.b * point.x + self.d * point.y,
    )
  }

  pub(crate) fn inverse(self) -> Option<Self> {
    let determinant = self.a * self.d - self.b * self.c;
    if determinant == 0.0 || !determinant.is_finite() {
      return None;
    }
    let result = Self {
      a: self.d / determinant,
      b: -self.b / determinant,
      c: -self.c / determinant,
      d: self.a / determinant,
      tx: (self.c * self.ty - self.d * self.tx) / determinant,
      ty: (self.b * self.tx - self.a * self.ty) / determinant,
      horizontal: self.horizontal,
    };
    [result.a, result.b, result.c, result.d, result.tx, result.ty]
      .iter()
      .all(|v| v.is_finite())
      .then_some(result)
  }

  pub(crate) fn from_axes(x: Point, y: Point, origin: Point, horizontal: bool) -> Self {
    Self {
      a: x.x,
      b: x.y,
      c: y.x,
      d: y.y,
      tx: origin.x,
      ty: origin.y,
      horizontal,
    }
  }

  fn round(self, curve: RoundCurve) -> Option<RoundCurve> {
    // Растяжение может компенсировать наклон в проекции, но сама окружность не горизонтальна.
    if !self.horizontal {
      return None;
    }
    let sx = self.a.hypot(self.b);
    let sy = self.c.hypot(self.d);
    let dot = self.a * self.c + self.b * self.d;
    if sx < 1.0e-12 || (sx - sy).abs() > sx * 1.0e-9 || dot.abs() > sx * sy * 1.0e-9 {
      return None;
    }
    let center = self.apply(curve.center);
    let start_point = self.apply(curve.point_at(curve.start));
    Some(RoundCurve {
      center,
      radius: curve.radius * sx,
      start: (start_point.y - center.y).atan2(start_point.x - center.x),
      sweep: curve.sweep * (self.a * self.d - self.b * self.c).signum(),
      approximate: curve.approximate,
    })
  }

  fn ellipse_axes(self, curve: RoundCurve) -> Self {
    Self::from_axes(
      self.vector(point(curve.radius, 0.0)),
      self.vector(point(0.0, curve.radius)),
      self.apply(curve.center),
      false,
    )
  }

  fn ellipse_arc(self, curve: usize, start: f64, sweep: f64) -> EllipseArc {
    EllipseArc {
      curve,
      major: point(self.a, self.b),
      minor: point(self.c, self.d),
      start,
      sweep,
    }
  }
}

pub fn load_dxf(path: &Path) -> Result<DrawingItem, ImportError> {
  // Обе части импорта используют одни байты и одну кодировку, выбранную по заголовку.
  let bytes = std::fs::read(path)?;
  let source = crate::source_stamp::SourceStamp::from_bytes(path, &bytes)?;
  let encoding = crate::raw_dxf::text_encoding(&bytes);
  let drawing = Drawing::load_with_encoding(&mut bytes.as_slice(), encoding)?;
  let raw = crate::raw_dxf::RawDxf::from_bytes(&bytes, encoding);
  drop(bytes);
  let mut scenes = crate::dxf_scene::extract_spaces(&drawing, &raw);
  let active = scenes.iter().position(|(_, scene)| scene.bounds.is_valid());
  for (index, (name, scene)) in scenes.iter_mut().enumerate() {
    let warnings = &mut scene.appearance.warnings;
    if !scene.bounds.is_valid() {
      warnings.insert(
        0,
        if index == 0 {
          "Модель не содержит доступной для показа геометрии.".into()
        } else {
          format!("На листе «{name}» нет доступной для показа геометрии.")
        },
      );
    } else {
      scene.bounds = padded_degenerate_bounds(scene.bounds);
    }
    if index != 0 && scene.unsupported_entities > 0 {
      warnings.insert(
        0,
        format!(
          "Лист «{name}» показан не полностью. Не отображено объектов оформления: {}.",
          scene.unsupported_entities
        ),
      );
    }
    if index != 0 && active == Some(index) {
      warnings.insert(
        0,
        format!(
          "В модели нет доступной геометрии. Открыт лист «{name}». Измерения относятся к листу."
        ),
      );
    }
  }
  let active = active.ok_or_else(|| {
    let details = scenes
      .iter()
      .flat_map(|(_, scene)| scene.appearance.warnings.iter())
      .map(String::as_str)
      .collect::<Vec<_>>()
      .join(" ");
    ImportError::NoGeometry(details)
  })?;
  let crate::cad_scene::SpaceContent {
    primitives,
    mut appearance,
    bounds,
    unsupported_entities,
  } = crate::cad_scene::DrawingSpaces::load(scenes, active);
  appearance.spaces.source = Some(source);
  let units = LengthUnit::from_dxf_code(drawing.header.default_drawing_units as i16);
  appearance.spaces.source_units = units;

  let name = path
    .file_stem()
    .and_then(|name| name.to_str())
    .filter(|name| !name.is_empty())
    .ok_or(ImportError::MissingFileName)?
    .to_owned();

  Ok(DrawingItem {
    rotation: Default::default(),
    appearance,
    units,
    path: PathBuf::from(path),
    name,
    primitives,
    bounds,
    offset: Point::default(),
    scale: 1.0,
    unsupported_entities,
  })
}

#[cfg(test)]
fn extract_primitives(drawing: &Drawing) -> (Vec<Primitive>, usize) {
  let (primitives, _, unsupported) = crate::dxf_scene::extract(drawing, &Default::default());
  (primitives, unsupported)
}

pub(crate) fn source_curve(
  entity: &Entity,
  transform: Transform3,
  primitive: &Primitive,
  ellipses: Vec<EllipseArc>,
) -> Option<crate::cad_scene::SourceCurve> {
  use crate::cad_scene::{SourceCurve, SourceNodeKind as Kind};
  let Primitive::Path { points, closed, .. } = primitive else {
    return None;
  };
  let start = *points.first()?;
  let end = *points.last()?;
  let mut source = SourceCurve {
    kind: "",
    handle: entity.common.handle.0,
    nodes: Vec::new(),
    arc_segments: Vec::new(),
    ellipses: ellipses.into_boxed_slice(),
    arc_path: false,
    closed: *closed,
    ends: Some([start, end]),
  };
  let mut polyline = |name, vertices: &[(Point, f64)], combined: Transform2| {
    source.kind = name;
    source.nodes.extend(
      vertices
        .iter()
        .map(|(p, _)| (combined.apply(*p), Kind::Vertex)),
    );
    let segments = vertices.len() - usize::from(!*closed);
    source
      .arc_segments
      .extend(
        vertices
          .iter()
          .take(segments)
          .enumerate()
          .filter_map(|(i, (_, bulge))| {
            bulge_round(vertices[i].0, vertices[(i + 1) % vertices.len()].0, *bulge).map(|_| i)
          }),
      );
    let first = source.nodes[0].0;
    source.ends = Some([
      first,
      if *closed {
        first
      } else {
        source.nodes[vertices.len() - 1].0
      },
    ]);
  };
  match &entity.specific {
    EntityType::LwPolyline(poly) => polyline(
      "Полилиния",
      &poly
        .vertices
        .iter()
        .map(|v| (point(v.x, v.y), v.bulge))
        .collect::<Vec<_>>(),
      transform
        .in_ocs(&poly.extrusion_direction)
        .plane(entity.common.elevation),
    ),
    EntityType::Polyline(poly) => {
      let (vertices, combined) = polyline_vertices(poly, transform);
      polyline("Полилиния", &vertices, combined);
    }
    EntityType::Arc(arc) => {
      source.kind = "Дуга";
      source.arc_path = true;
      source.nodes.extend([
        (start, Kind::Vertex),
        (end, Kind::Vertex),
        (transform.in_ocs(&arc.normal).xy(&arc.center), Kind::Center),
      ]);
      // Начало и конец открытой дуги не становятся стыком из-за одного лишь малого радиуса.
      if !closed {
        source.ends = None;
      }
    }
    EntityType::Circle(circle) => {
      source.kind = "Окружность";
      source.arc_path = true;
      source.ends = None;
      source.nodes.push((
        transform.in_ocs(&circle.normal).xy(&circle.center),
        Kind::Center,
      ));
    }
    EntityType::Ellipse(ellipse) => {
      source.kind = "Эллипс";
      source.arc_path = true;
      source.nodes.extend([
        (start, Kind::Vertex),
        (end, Kind::Vertex),
        (transform.xy(&ellipse.center), Kind::Center),
      ]);
      if !closed {
        source.ends = None;
      }
    }
    EntityType::Spline(spline) => {
      source.kind = "Сплайн";
      source.nodes.extend(
        spline
          .control_points
          .iter()
          .map(|p| (transform.xy(p), Kind::Control)),
      );
      source.nodes.extend(
        spline
          .fit_points
          .iter()
          .map(|p| (transform.xy(p), Kind::Fit)),
      );
    }
    _ => return None,
  }
  Some(source)
}

fn polyline_vertices(
  poly: &dxf::entities::Polyline,
  transform: Transform3,
) -> (Vec<(Point, f64)>, Transform2) {
  if poly.flags & (8 | 16 | 64) == 0 {
    let vertices = poly
      .vertices()
      .map(|v| (point(v.location.x, v.location.y), v.bulge))
      .collect();
    (
      vertices,
      transform.in_ocs(&poly.normal).plane(poly.location.z),
    )
  } else {
    // Пространственная полилиния состоит из прямых, каждая вершина имеет собственную Z.
    let vertices = poly
      .vertices()
      .filter(|v| v.flags & 128 == 0 || v.flags & 64 != 0)
      .map(|v| (transform.xy(&v.location), 0.0))
      .collect();
    (vertices, Transform2::IDENTITY)
  }
}

pub(crate) fn append_entity(
  entity: &Entity,
  transform: Transform3,
  units: LengthUnit,
  output: &mut Vec<Primitive>,
  unsupported: &mut usize,
) -> Vec<EllipseArc> {
  let mut ellipses = Vec::new();
  match &entity.specific {
    EntityType::Line(line) => push_path(
      output,
      vec![transform.xy(&line.p1), transform.xy(&line.p2)],
      false,
    ),
    EntityType::Circle(circle) => {
      push_round(
        output,
        RoundCurve {
          center: point(circle.center.x, circle.center.y),
          radius: circle.radius,
          start: 0.0,
          sweep: std::f64::consts::TAU,
          approximate: false,
        },
        transform.in_ocs(&circle.normal).plane(circle.center.z),
        units,
        &mut ellipses,
      );
    }
    EntityType::Arc(arc) => {
      let (start, sweep) = degree_sweep(arc.start_angle, arc.end_angle);
      push_round(
        output,
        RoundCurve {
          center: point(arc.center.x, arc.center.y),
          radius: arc.radius,
          start,
          sweep,
          approximate: false,
        },
        transform.in_ocs(&arc.normal).plane(arc.center.z),
        units,
        &mut ellipses,
      );
    }
    EntityType::Ellipse(ellipse) => {
      let Some(minor) = ellipse_minor_axis(ellipse) else {
        *unsupported += 1;
        return ellipses;
      };
      let axes = Transform2::from_axes(
        transform.vector_xy(&ellipse.major_axis),
        transform.vector_xy(&minor),
        transform.xy(&ellipse.center),
        false,
      );
      push_ellipse(
        output,
        axes,
        ellipse.start_parameter,
        ellipse.end_parameter,
        units,
        &mut ellipses,
      );
    }
    EntityType::LwPolyline(polyline) => {
      let vertices: Vec<_> = polyline
        .vertices
        .iter()
        .map(|vertex| (Point::new(vertex.x, vertex.y), vertex.bulge))
        .collect();
      let combined = transform
        .in_ocs(&polyline.extrusion_direction)
        .plane(entity.common.elevation);
      push_bulged_polyline(
        output,
        &vertices,
        polyline.is_closed(),
        combined,
        units,
        &mut ellipses,
      );
    }
    EntityType::Polyline(polyline) => {
      let (vertices, combined) = polyline_vertices(polyline, transform);
      push_bulged_polyline(
        output,
        &vertices,
        polyline.is_closed(),
        combined,
        units,
        &mut ellipses,
      );
    }
    EntityType::Spline(spline) => {
      let points = projected_spline(spline, transform);
      let new_index = output.len();
      push_path(output, points, spline.is_closed());
      if let Some(Primitive::Path { points, curves, .. }) = output.get_mut(new_index)
        && let Some(curve) = recognize_circular_spline(points)
      {
        *curves = vec![MeasureCurve::Round(curve)];
      }
    }
    EntityType::Face3D(face) => push_path(
      output,
      vec![
        transform.xy(&face.first_corner),
        transform.xy(&face.second_corner),
        transform.xy(&face.third_corner),
        transform.xy(&face.fourth_corner),
      ],
      true,
    ),
    EntityType::ModelPoint(model_point) => {
      output.push(Primitive::Point(transform.xy(&model_point.location)));
    }
    _ => *unsupported += 1,
  }
  ellipses
}

fn push_bulged_polyline(
  output: &mut Vec<Primitive>,
  vertices: &[(Point, f64)],
  closed: bool,
  transform: Transform2,
  units: LengthUnit,
  ellipses: &mut Vec<EllipseArc>,
) {
  if vertices.len() < 2 {
    if let Some((point, _)) = vertices.first() {
      output.push(Primitive::Point(transform.apply(*point)));
    }
    return;
  }

  let segment_count = if closed {
    vertices.len()
  } else {
    vertices.len() - 1
  };
  let mut points = vec![transform.apply(vertices[0].0)];
  let mut curves = Vec::with_capacity(segment_count);
  for index in 0..segment_count {
    let (start, bulge) = vertices[index];
    let end = vertices[(index + 1) % vertices.len()].0;
    let a = transform.apply(start);
    let b = transform.apply(end);
    let Some(arc) = bulge_round(start, end, bulge) else {
      points.push(b);
      curves.push(MeasureCurve::Line { start: a, end: b });
      continue;
    };
    let round = transform.round(arc);
    let mut segment = if round.is_some() {
      sample_parametric(
        arc.start,
        arc.start + arc.sweep,
        curve_segment_count(arc.sweep),
        |angle| transform.apply(arc.point_at(angle)),
      )
    } else {
      // Знак выпуклости определяет обход. Дуга полилинии может идти по часовой стрелке.
      let axes = transform.ellipse_axes(arc);
      ellipses.push(axes.ellipse_arc(index, arc.start, arc.sweep));
      sample_ellipse(axes, arc.start, arc.sweep, units)
    };
    // Концы берём из исходных вершин, исключая погрешность вычисления синуса и косинуса.
    segment[0] = a;
    *segment.last_mut().unwrap() = b;
    points.extend_from_slice(&segment[1..]);
    curves.push(match round {
      Some(curve) => MeasureCurve::Round(curve),
      None => MeasureCurve::Polyline {
        points: segment,
        closed: false,
      },
    });
  }
  output.push(Primitive::Path {
    points,
    closed,
    curves,
  });
}

pub(crate) fn bulge_round(start: Point, end: Point, bulge: f64) -> Option<RoundCurve> {
  let dx = end.x - start.x;
  let dy = end.y - start.y;
  let chord = dx.hypot(dy);
  if chord < 1.0e-10 || bulge.abs() < 1.0e-10 {
    return None;
  }
  let offset = chord * (1.0 - bulge * bulge) / (4.0 * bulge);
  let center = point(
    (start.x + end.x) * 0.5 - dy / chord * offset,
    (start.y + end.y) * 0.5 + dx / chord * offset,
  );
  Some(RoundCurve {
    center,
    radius: chord * (1.0 + bulge * bulge) / (4.0 * bulge.abs()),
    start: (start.y - center.y).atan2(start.x - center.x),
    sweep: 4.0 * bulge.atan(),
    approximate: false,
  })
}

pub(crate) fn sample_bulge(start: Point, end: Point, bulge: f64) -> Vec<Point> {
  if bulge.abs() < 1.0e-10 {
    return vec![start, end];
  }

  let dx = end.x - start.x;
  let dy = end.y - start.y;
  let chord = dx.hypot(dy);
  if chord < 1.0e-10 {
    return vec![start];
  }

  let center_offset = chord * (1.0 - bulge * bulge) / (4.0 * bulge);
  let midpoint = Point::new((start.x + end.x) * 0.5, (start.y + end.y) * 0.5);
  let center = Point::new(
    midpoint.x - dy / chord * center_offset,
    midpoint.y + dx / chord * center_offset,
  );
  let start_angle = (start.y - center.y).atan2(start.x - center.x);
  let sweep = 4.0 * bulge.atan();
  sample_parametric(
    start_angle,
    start_angle + sweep,
    curve_segment_count(sweep.abs()),
    |angle| {
      let radius = chord * (1.0 + bulge * bulge) / (4.0 * bulge.abs());
      Point::new(
        center.x + radius * angle.cos(),
        center.y + radius * angle.sin(),
      )
    },
  )
}

pub(crate) fn sample_spline(spline: &dxf::entities::Spline) -> Vec<Point> {
  projected_spline(spline, Transform3::IDENTITY)
}

fn projected_spline(spline: &dxf::entities::Spline, transform: Transform3) -> Vec<Point> {
  if spline.control_points.len() >= 2 {
    let degree =
      (spline.degree_of_curve.max(1) as usize).min(spline.control_points.len().saturating_sub(1));
    let point_count = spline.control_points.len();
    if spline.knot_values.len() > point_count + degree {
      let start = spline.knot_values[degree];
      let end = spline.knot_values[point_count];
      if end > start {
        let segments = (point_count * 12).clamp(CURVE_SEGMENTS, 480);
        let projected: Vec<_> = spline
          .control_points
          .iter()
          .map(|p| transform.xy(p))
          .collect();
        return (0..=segments)
          .filter_map(|index| {
            let ratio = index as f64 / segments as f64;
            let parameter = if index == segments {
              end
            } else {
              start + (end - start) * ratio
            };
            evaluate_spline(spline, &projected, degree, parameter)
          })
          .collect();
      }
    }
  }

  let source = if spline.fit_points.len() >= 2 {
    &spline.fit_points
  } else {
    &spline.control_points
  };
  source.iter().map(|p| transform.xy(p)).collect()
}

fn evaluate_spline(
  spline: &dxf::entities::Spline,
  projected: &[Point],
  degree: usize,
  parameter: f64,
) -> Option<Point> {
  let count = spline.control_points.len();
  let knots = &spline.knot_values;
  let last_span = count.saturating_sub(1);
  let span = if (parameter - knots[count]).abs() < 1.0e-10 {
    last_span
  } else {
    (degree..count).find(|index| parameter >= knots[*index] && parameter < knots[*index + 1])?
  };

  let mut working = Vec::with_capacity(degree + 1);
  for local in 0..=degree {
    let index = span - degree + local;
    let source = projected[index];
    let weight = spline.weight_values.get(index).copied().unwrap_or(1.0);
    working.push((source.x * weight, source.y * weight, weight));
  }

  for level in 1..=degree {
    for local in (level..=degree).rev() {
      let index = span - degree + local;
      let denominator = knots[index + degree - level + 1] - knots[index];
      let alpha = if denominator.abs() < 1.0e-12 {
        0.0
      } else {
        (parameter - knots[index]) / denominator
      };
      let previous = working[local - 1];
      let current = working[local];
      working[local] = (
        previous.0 * (1.0 - alpha) + current.0 * alpha,
        previous.1 * (1.0 - alpha) + current.1 * alpha,
        previous.2 * (1.0 - alpha) + current.2 * alpha,
      );
    }
  }

  let result = working[degree];
  (result.2.abs() > 1.0e-12).then(|| Point::new(result.0 / result.2, result.1 / result.2))
}

fn push_path(output: &mut Vec<Primitive>, points: Vec<Point>, closed: bool) {
  if points.len() >= 2 {
    let curves = if points.len() == 2 {
      vec![MeasureCurve::Line {
        start: points[0],
        end: points[1],
      }]
    } else {
      vec![MeasureCurve::Polyline {
        points: points.clone(),
        closed,
      }]
    };
    output.push(Primitive::Path {
      points,
      closed,
      curves,
    });
  } else if let Some(point) = points.first() {
    output.push(Primitive::Point(*point));
  }
}

fn push_ellipse(
  output: &mut Vec<Primitive>,
  axes: Transform2,
  start: f64,
  end: f64,
  units: LengthUnit,
  ellipses: &mut Vec<EllipseArc>,
) {
  use std::f64::consts::TAU;
  let sweep = positive_sweep(start, end);
  let tolerance = crate::diagnostics::JOIN_TOLERANCE / units.factor();
  // Неполный оборот сохраняет оба конца. Стыковку в пределах допуска проверяет граф детали.
  let at = |angle: f64| axes.apply(point(angle.cos(), angle.sin()));
  // Только численно совпадающие точки заменяем одной. Реальный зазор даже
  // в пределах текущего допуска может стать значимым при выборе других единиц.
  let closed = (end - start).abs() == TAU
    || ((TAU - sweep).abs() <= 1e-12
      && crate::planar::distance(at(start), at(end)) <= tolerance.min(1e-9));
  ellipses.push(axes.ellipse_arc(0, start, sweep));
  let mut points = sample_ellipse(axes, start, sweep, units);
  *points.last_mut().unwrap() = if closed { points[0] } else { at(end) };
  push_path(output, points, closed);
}

fn sample_ellipse(axes: Transform2, start: f64, sweep: f64, units: LengthUnit) -> Vec<Point> {
  use std::f64::consts::TAU;
  let tolerance = crate::diagnostics::JOIN_TOLERANCE / units.factor();
  // Верхняя оценка отклонения хорды от кривой — max|p''| * шаг² / 8.
  // Норма обеих осей учитывает сдвиг угла между ними при неравномерном масштабе.
  let radius = axes.a.hypot(axes.b).hypot(axes.c.hypot(axes.d));
  let full = ((TAU * (radius / (8.0 * tolerance)).sqrt()).ceil() as usize)
    .clamp(24, 2048)
    .next_multiple_of(4);
  let segments = ((full as f64 * sweep.abs() / TAU).ceil() as usize).clamp(4, full);
  sample_parametric(start, start + sweep, segments, |angle| {
    axes.apply(point(angle.cos(), angle.sin()))
  })
}

fn push_round(
  output: &mut Vec<Primitive>,
  curve: RoundCurve,
  transform: Transform2,
  units: LengthUnit,
  ellipses: &mut Vec<EllipseArc>,
) {
  let Some(round) = transform.round(curve) else {
    let axes = transform.ellipse_axes(curve);
    push_ellipse(
      output,
      axes,
      curve.start,
      curve.start + curve.sweep,
      units,
      ellipses,
    );
    return;
  };
  let points = sample_parametric(
    curve.start,
    curve.start + curve.sweep,
    curve_segment_count(curve.sweep),
    |angle| transform.apply(curve.point_at(angle)),
  );
  output.push(Primitive::Path {
    points,
    closed: round.is_full(),
    curves: vec![MeasureCurve::Round(round)],
  });
}

fn recognize_circular_spline(points: &[Point]) -> Option<RoundCurve> {
  if points.len() < 9 {
    return None;
  }
  let origin = points[0];
  let distance = |a: Point, b: Point| (a.x - b.x).hypot(a.y - b.y);
  let farthest = *points
    .iter()
    .max_by(|a, b| distance(**a, origin).total_cmp(&distance(**b, origin)))?;
  let v = point(farthest.x - origin.x, farthest.y - origin.y);
  let cross = |p: Point| v.x * (p.y - origin.y) - v.y * (p.x - origin.x);
  let third = *points
    .iter()
    .max_by(|a, b| cross(**a).abs().total_cmp(&cross(**b).abs()))?;
  let w = point(third.x - origin.x, third.y - origin.y);
  let determinant = 2.0 * (v.x * w.y - v.y * w.x);
  if determinant.abs() < 1.0e-10 {
    return None;
  }
  let vv = v.x * v.x + v.y * v.y;
  let ww = w.x * w.x + w.y * w.y;
  let center = point(
    origin.x + (vv * w.y - ww * v.y) / determinant,
    origin.y + (v.x * ww - w.x * vv) / determinant,
  );
  let radius = distance(origin, center);
  if !radius.is_finite() || radius < 1.0e-9 {
    return None;
  }
  let tolerance = (radius * 1.0e-4).max(1.0e-6);
  if points
    .iter()
    .any(|p| (distance(*p, center) - radius).abs() > tolerance)
  {
    return None;
  }
  let angle = |p: Point| (p.y - center.y).atan2(p.x - center.x);
  let mut sweep: f64 = 0.0;
  for pair in points.windows(2) {
    let delta = (angle(pair[1]) - angle(pair[0]) + std::f64::consts::PI)
      .rem_euclid(std::f64::consts::TAU)
      - std::f64::consts::PI;
    if delta.abs() > 1.0e-9 && sweep.abs() > 1.0e-9 && delta.signum() != sweep.signum() {
      return None;
    }
    sweep += delta;
  }
  if sweep.abs() < 0.05 || sweep.abs() > std::f64::consts::TAU + 1.0e-6 {
    return None;
  }
  if distance(origin, *points.last()?) <= tolerance && sweep.abs() > 6.2 {
    sweep = std::f64::consts::TAU.copysign(sweep);
  }
  Some(RoundCurve {
    center,
    radius,
    start: angle(origin),
    sweep,
    approximate: true,
  })
}

fn sample_parametric(
  start: f64,
  end: f64,
  segments: usize,
  sample: impl Fn(f64) -> Point,
) -> Vec<Point> {
  let segments = segments.max(1);
  (0..=segments)
    .map(|index| {
      let ratio = index as f64 / segments as f64;
      sample(start + (end - start) * ratio)
    })
    .collect()
}

fn curve_segment_count(sweep: f64) -> usize {
  // Погрешность последнего разряда после DWG → DXF не должна менять число точек полукруга.
  ((sweep.abs() / std::f64::consts::TAU * CURVE_SEGMENTS as f64 - 1.0e-10).ceil() as usize)
    .clamp(4, CURVE_SEGMENTS * 4)
}

fn degree_sweep(start_degrees: f64, end_degrees: f64) -> (f64, f64) {
  let start = start_degrees.to_radians();
  let end = end_degrees.to_radians();
  (start, positive_sweep(start, end))
}

fn padded_degenerate_bounds(mut bounds: Bounds) -> Bounds {
  if bounds.width() < 1.0e-9 {
    bounds.min.x -= 0.5;
    bounds.max.x += 0.5;
  }
  if bounds.height() < 1.0e-9 {
    bounds.min.y -= 0.5;
    bounds.max.y += 0.5;
  }
  bounds
}

const fn point(x: f64, y: f64) -> Point {
  Point::new(x, y)
}

#[cfg(test)]
#[path = "dxf_import/projection_tests.rs"]
mod projection_tests;

#[cfg(test)]
mod tests {
  use std::time::{SystemTime, UNIX_EPOCH};

  use dxf::{
    Block, LwPolylineVertex, Point as DxfPoint, Vector,
    entities::{Arc, Circle, Entity, Insert, Line, LwPolyline, Polyline, Vertex},
  };

  use super::*;

  const SQUARE: &str = concat!(
    "0\nLWPOLYLINE\n90\n4\n70\n1\n",
    "10\n0\n20\n0\n10\n100\n20\n0\n10\n100\n20\n100\n10\n0\n20\n100\n",
  );
  const HOLE: &str = "10\n50\n20\n50\n40\n10\n";

  fn sample(definitions: &str, entities: &str, objects: &str) -> Result<DrawingItem, ImportError> {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("контроль.dxf");
    std::fs::write(
      &path,
      format!(
        "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1027\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n{definitions}0\nSECTION\n2\nENTITIES\n{entities}0\nENDSEC\n{objects}0\nEOF\n"
      ),
    )
    .unwrap();
    load_dxf(&path)
  }

  fn check_square(item: &DrawingItem, radius: f64) {
    assert!(item.units.is_known());
    assert_eq!(item.units.factor(), 1.0);
    let region = crate::region::measure_region(item, Point::new(15.0, 25.0)).unwrap();
    assert_eq!(region.holes, usize::from(radius > 0.0));
    let pi = std::f64::consts::PI;
    assert!((region.area - (10_000.0 - radius * radius * pi)).abs() < 1e-6);
    assert!((region.perimeter - (400.0 + 2.0 * radius * pi)).abs() < 1e-6);
  }

  #[test]
  #[ignore = "Нужен DXF_ARCHIVE_FILES с путями к сохранённым DXF после преобразования DWG"]
  fn archived_dxf_space_totals() {
    let files: Vec<PathBuf> =
      serde_json::from_str(&std::env::var("DXF_ARCHIVE_FILES").unwrap()).unwrap();
    assert!(!files.is_empty());
    for (number, file) in files.iter().enumerate() {
      let mut item = load_dxf(file).unwrap();
      let mut total = [0; 6];
      for index in 0..item.appearance.spaces.items.len() {
        let tab = &item.appearance.spaces.items[index];
        let mut values = [0, 0, 0, 0, 0, tab.unsupported_entities];
        for warning in &tab.warnings {
          if warning.contains("Не отображается")
            || warning.contains("блок")
            || warning.contains("противоречия")
          {
            println!("Файл {} вкладка {index} — {warning}", number + 1);
          }
        }
        if tab.available {
          crate::cad_scene::select_space(&mut item, index).unwrap();
          assert_eq!(item.unsupported_entities, values[5]);
          assert_eq!(item.appearance.styles.len(), item.primitives.len());
          values[..5].copy_from_slice(&[
            item.primitives.len(),
            item.appearance.texts.len(),
            item.appearance.fills.len(),
            item.appearance.masks.len(),
            item.appearance.pattern_hatches.len(),
          ]);
        }
        for (sum, value) in total.iter_mut().zip(values) {
          *sum += value;
        }
        println!("Файл {} вкладка {index} — {values:?}", number + 1);
      }
      println!("Файл {} всего — {total:?}", number + 1);
    }
  }

  #[test]
  #[ignore = "Нужна локальная папка примеров DXF_AUDIT_FIXTURES"]
  fn audit_model_and_layer_pairs() {
    let base = PathBuf::from(std::env::var_os("DXF_AUDIT_FIXTURES").unwrap());
    let load = |file: &str| load_dxf(&base.join(file)).unwrap();
    for (name, radius) in [
      ("11-sheet.dxf", 5.0),
      ("12-paper.dxf", 0.0),
      ("35-hole-control.dxf", 10.0),
      ("36-solid-control.dxf", 0.0),
      ("39-layer-case.dxf", 0.0),
      ("39-layer-hidden.dxf", 0.0),
    ] {
      let item = load(name);
      assert_eq!(item.appearance.spaces.active, 0, "{name}");
      assert_eq!(item.appearance.spaces.items[1].name, "Layout1");
      check_square(&item, radius);
    }
    for (prefix, visible) in [("29-layer", 1), ("30-block", 2)] {
      for case in ["upper", "lower"] {
        let item = load(&format!("{prefix}-{case}.dxf"));
        assert_eq!(item.unsupported_entities, 0);
        assert_eq!(item.primitives.len(), 2);
        assert_eq!(
          (0..2)
            .filter(|i| item.appearance.primitive_visible(*i))
            .count(),
          visible
        );
      }
    }
  }

  #[test]
  fn model_measurements_ignore_paper_circles_and_viewports() {
    check_square(&sample("", SQUARE, "").unwrap(), 0.0);
    let hole = format!("{SQUARE}0\nCIRCLE\n{HOLE}");
    check_square(&sample("", &hole, "").unwrap(), 10.0);
    let viewport = format!("{hole}0\nVIEWPORT\n67\n1\n410\nПлан\n");
    check_square(&sample("", &viewport, "").unwrap(), 10.0);
    for paper in ["67\n1\n", "410\nПлан\n", "67\n1\n410\nПлан\n"] {
      let source = format!("{SQUARE}0\nCIRCLE\n{paper}{HOLE}");
      check_square(&sample("", &source, "").unwrap(), 0.0);
    }
  }

  #[test]
  fn model_names_resolve_hidden_layer_and_nested_block_ignoring_case() {
    let definitions = concat!(
      "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nLAYER\n70\n1\n0\nLAYER\n2\nCUT\n70\n0\n62\n-3\n6\nCONTINUOUS\n0\nENDTAB\n0\nENDSEC\n",
      "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nPLATE\n70\n0\n10\n0\n20\n0\n",
      "0\nCIRCLE\n8\ncut\n10\n50\n20\n50\n40\n10\n0\nENDBLK\n",
      "0\nBLOCK\n2\nСборка\n70\n0\n10\n0\n20\n0\n0\nINSERT\n2\nplate\n0\nENDBLK\n0\nENDSEC\n",
    );
    for entity in [
      format!("0\nCIRCLE\n8\ncut\n{HOLE}"),
      "0\nINSERT\n2\nсБОРКА\n".into(),
    ] {
      let mut item = sample(definitions, &format!("{SQUARE}{entity}"), "").unwrap();
      assert_eq!(item.unsupported_entities, 0);
      assert_eq!(item.primitives.len(), 2);
      let layer = item.appearance.styles[1].layer;
      assert_eq!(item.appearance.layers[layer].name, "CUT");
      assert_eq!(
        item
          .appearance
          .layers
          .iter()
          .filter(|l| l.name.eq_ignore_ascii_case("CUT"))
          .count(),
        1
      );
      assert!(!item.appearance.primitive_visible(1));
      check_square(&item, 0.0);
      item.appearance.layers[layer].visible = true;
      check_square(&item, 10.0);
    }
  }

  #[test]
  fn model_counts_only_missing_geometry_of_inserted_blocks() {
    let definitions = "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nDetail\n70\n0\n10\n0\n20\n0\n0\nMULTILEADER\n0\nENDBLK\n0\nENDSEC\n";
    check_square(&sample(definitions, SQUARE, "").unwrap(), 0.0);
    let copies = format!("{SQUARE}0\nINSERT\n2\nDetail\n0\nINSERT\n2\nDetail\n");
    let item = sample(definitions, &copies, "").unwrap();
    assert_eq!(item.unsupported_entities, 2);
    assert!(crate::region::measure_region(&item, Point::new(10.0, 10.0)).is_err());
    let item = sample("", &format!("{SQUARE}0\nMULTILEADER\n410\nModel\n"), "").unwrap();
    assert_eq!(item.unsupported_entities, 1);
    assert!(crate::region::measure_region(&item, Point::new(10.0, 10.0)).is_err());
    let mixed = format!(
      "{SQUARE}0\nRAY\n10\n0\n20\n0\n11\n1\n21\n0\n0\nVIEWPORT\n410\nModel\n0\nVIEWPORT\n410\nЛист\n0\nMULTILEADER\n410\nЛист\n"
    );
    let item = sample("", &mixed, "").unwrap();
    assert_eq!(item.unsupported_entities, 2);
    assert_eq!(item.appearance.spaces.items[1].unsupported_entities, 2);
    assert!(item.appearance.warnings.iter().any(|w| w.contains("RAY")));
    assert!(
      !item
        .appearance
        .warnings
        .iter()
        .any(|w| w.contains("MULTILEADER"))
    );
    assert!(crate::region::measure_region(&item, Point::new(10.0, 10.0)).is_err());
  }

  const FILL: &str = concat!(
    "70\n1\n91\n1\n92\n2\n72\n0\n73\n1\n93\n4\n",
    "10\n0\n20\n0\n10\n10\n20\n0\n10\n10\n20\n5\n10\n0\n20\n5\n",
    "97\n0\n75\n0\n76\n1\n98\n0\n",
  );

  const DIMENSION_GRAPHICS: &str = concat!(
    "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nTick\n70\n0\n10\n0\n20\n0\n",
    "0\nPOINT\n8\n0\n10\n1\n20\n2\n30\n5\n0\nENDBLK\n",
    "0\nBLOCK\n2\n*D1\n70\n1\n10\n0\n20\n0\n",
    "0\nLINE\n8\n0\n62\n0\n370\n-2\n10\n0\n20\n0\n11\n100\n21\n0\n",
    "0\nCIRCLE\n8\n0\n10\n50\n20\n50\n40\n10\n",
    "0\nARC\n8\n0\n10\n50\n20\n50\n40\n30\n50\n0\n51\n90\n",
    "0\nINSERT\n8\n0\n2\ntick\n10\n15\n20\n20\n",
    "0\nMTEXT\n8\n0\n40\n2.5\n10\n50\n20\n6\n1\n90°\n0\nENDBLK\n",
    "0\nBLOCK\n2\n*D2\n70\n1\n10\n0\n20\n0\n",
    "0\nLINE\n8\n0\n10\n0\n20\n5\n11\n40\n21\n5\n",
    "0\nMTEXT\n8\n0\n40\n2.5\n10\n20\n20\n7\n1\n40\n0\nENDBLK\n",
    "0\nBLOCK\n2\n*D3\n70\n1\n10\n0\n20\n0\n0\nENDBLK\n",
  );
  const ANGULAR: &str =
    "100\nAcDbDimension\n2\n*d1\n10\n700\n20\n500\n70\n34\n100\nAcDb2LineAngularDimension\n";
  const ALIGNED: &str = "100\nAcDbDimension\n2\n*D2\n70\n33\n100\nAcDbAlignedDimension\n";

  #[test]
  fn dimension_saved_block_keeps_angular_geometry_style_and_sheet_once() {
    let blocks = format!("{DIMENSION_GRAPHICS}0\nENDSEC\n");
    let entities = format!(
      "{SQUARE}0\nDIMENSION\n5\nA1\n100\nAcDbEntity\n8\nРазмеры\n420\n16711680\n370\n35\n{ANGULAR}0\nDIMENSION\n5\nA2\n67\n1\n410\nВид\n60\n1\n{ANGULAR}0\nDIMENSION\n5\nA3\n67\n1\n410\nВид\n{ALIGNED}"
    );
    let mut item = sample(&blocks, &entities, "").unwrap();
    assert_eq!(
      item.unsupported_entities, 0,
      "{:?}",
      item.appearance.warnings
    );
    assert_eq!(item.primitives.len(), 5);
    assert_eq!(item.appearance.texts.len(), 1);
    assert_eq!(item.appearance.texts[0].text, "90°");
    assert_eq!(item.appearance.texts[0].origin, Point::new(50.0, 6.0));
    assert_eq!(item.appearance.elevations.len(), 1);
    assert_eq!(item.appearance.source_curves.len(), 1);
    assert!(
      item.appearance.styles[1..]
        .iter()
        .all(|style| !style.diagnostic)
    );
    let line = &item.appearance.styles[1];
    assert_eq!(line.color, eframe::egui::Color32::RED);
    assert_eq!(line.line_weight, 0.35);
    let layer = line.layer;
    assert_eq!(item.appearance.layers[layer].name, "Размеры");
    check_square(&item, 0.0);
    assert!(crate::diagnostics::analyze(&item).findings.is_empty());
    item.appearance.layers[layer].visible = false;
    assert!((1..5).all(|i| !item.appearance.primitive_visible(i)));
    crate::cad_scene::select_space(&mut item, 1).unwrap();
    assert_eq!(item.unsupported_entities, 0);
    assert_eq!(item.primitives.len(), 5);
    assert_eq!(item.appearance.texts.len(), 2);
    assert!((0..4).all(|i| !item.appearance.primitive_visible(i)));
    assert!(item.appearance.primitive_visible(4));
    assert_eq!(item.appearance.texts[1].text, "40");
  }

  #[test]
  fn dimension_saved_block_does_not_consume_following_anonymous_dimension() {
    let blocks = format!(
      "{DIMENSION_GRAPHICS}0\nBLOCK\n2\nGroup\n70\n0\n10\n0\n20\n0\n0\nDIMENSION\n8\nУгол\n{ANGULAR}0\nDIMENSION\n8\nДлина\n{ALIGNED}0\nENDBLK\n0\nENDSEC\n"
    );
    let mut item = sample(
      &blocks,
      concat!(
        "0\nINSERT\n2\nGroup\n10\n200\n20\n100\n41\n2\n42\n3\n50\n90\n",
        "0\nINSERT\n2\nGroup\n8\nНаклон\n210\n0\n220\n0.6\n230\n0.8\n",
      ),
      "",
    )
    .unwrap();
    assert_eq!(
      item.unsupported_entities, 0,
      "{:?}",
      item.appearance.warnings
    );
    assert_eq!(item.primitives.len(), 10);
    assert_eq!(item.appearance.texts.len(), 4);
    for (i, (label, name)) in [("90°", "Угол"), ("40", "Длина")].into_iter().enumerate() {
      let text = &item.appearance.texts[i];
      assert_eq!(text.text, label);
      assert_eq!(item.appearance.layers[text.style.layer].name, name);
    }
    let Primitive::Point(point) = &item.primitives[3] else {
      panic!("Нет точки засечки")
    };
    assert!((point.x - 134.0).abs() < 1e-8 && (point.y - 132.0).abs() < 1e-8);
    let Primitive::Point(projected) = &item.primitives[8] else {
      panic!("Нет наклонной засечки")
    };
    // Точка (16, 22, 5) после наклона имеет Y = −0,8 × 22 + 0,6 × 5.
    assert!((projected.x + 16.0).abs() < 1e-8 && (projected.y + 14.6).abs() < 1e-8);
    let layer = item
      .appearance
      .layers
      .iter_mut()
      .find(|l| l.name == "Наклон")
      .unwrap();
    layer.visible = false;
    assert!((0..5).all(|i| item.appearance.primitive_visible(i)));
    assert!((5..10).all(|i| !item.appearance.primitive_visible(i)));
    assert!(!item.appearance.visible(&item.appearance.texts[2].style));
  }

  #[test]
  fn dimension_saved_block_missing_or_empty_is_not_silently_skipped() {
    let blocks = format!("{DIMENSION_GRAPHICS}0\nENDSEC\n");
    for dim in [
      ANGULAR.replace("*d1", "*D4"),
      ANGULAR.replace("2\n*d1\n", ""),
      ALIGNED.replace("*D2", "*D3"),
    ] {
      let item = sample(&blocks, &format!("{SQUARE}0\nDIMENSION\n{dim}"), "").unwrap();
      assert_eq!(item.unsupported_entities, 1, "{dim}");
      assert!(item.appearance.warnings.iter().any(|w| w.contains("блок")));
      assert!(crate::region::measure_region(&item, Point::new(15.0, 25.0)).is_err());
    }
  }

  #[test]
  fn elevation_hatch_text_and_polyline_share_the_same_inclined_plane() {
    let definitions = format!(
      "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nPlate\n70\n0\n10\n0\n20\n0\n30\n0\n\
       0\nHATCH\n5\nB1\n30\n50\n{FILL}\
       0\nLWPOLYLINE\n5\nB2\n90\n4\n70\n1\n38\n50\n\
       10\n0\n20\n0\n10\n10\n20\n0\n10\n10\n20\n5\n10\n0\n20\n5\n\
       0\nTEXT\n5\nB3\n10\n0\n20\n0\n30\n50\n40\n2\n1\nTest\n\
       0\nENDBLK\n0\nENDSEC\n"
    );
    let item = sample(
      &definitions,
      "0\nINSERT\n2\nPlate\n10\n0\n20\n0\n30\n0\n210\n0\n220\n0.6\n230\n0.8\n",
      "",
    )
    .unwrap();
    assert_eq!(item.unsupported_entities, 0);
    let fill = &item.appearance.fills[0];
    assert_eq!(fill.bounds.min, point(-10.0, 26.0));
    assert_eq!(fill.bounds.max, point(0.0, 30.0));
    assert_eq!(item.primitives[0].bounds(), Some(fill.bounds));
    assert_eq!(item.appearance.texts[0].origin, point(0.0, 30.0));
    let nodes = &item.appearance.source_curves[&0].nodes;
    assert_eq!(nodes.len(), 4);
    assert!(nodes.iter().all(|(p, _)| fill.vertices.contains(p)));
    for object in &item.appearance.elevations[..2] {
      let z = object.range.unwrap();
      assert_eq!((z.min, z.max), (40.0, 43.0));
    }
  }

  #[test]
  fn localized_model_owner_keeps_geometry_and_unknown_entities_without_layout_objects() {
    let definitions = concat!(
      "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nBLOCK_RECORD\n70\n1\n",
      "0\nBLOCK_RECORD\n5\nA\n2\n*Model_Space\n0\nENDTAB\n0\nENDSEC\n",
    );
    let square = SQUARE.replace("90\n4\n", "330\nA\n90\n4\n");
    for title in ["Модель", "Model", "Modell"] {
      let model = format!("330\nA\n67\n0\n410\n{title}\n");
      let entities = format!("{square}0\nCIRCLE\n{model}{HOLE}0\nMULTILEADER\n{model}");
      let item = sample(definitions, &entities, "").unwrap();
      assert_eq!(item.primitives.len(), 2, "{title}");
      assert_eq!(item.unsupported_entities, 1);
      assert_eq!(item.appearance.spaces.items.len(), 1);
      assert!(
        item
          .appearance
          .warnings
          .iter()
          .any(|w| w.contains("MULTILEADER"))
      );
      assert!(crate::region::measure_region(&item, Point::new(15.0, 25.0)).is_err());
      let entities = format!("{square}0\nCIRCLE\n{model}{HOLE}");
      check_square(&sample(definitions, &entities, "").unwrap(), 10.0);
    }
  }

  #[test]
  fn localized_model_owner_does_not_mask_a_real_sheet_or_redirect_a_nested_block() {
    let definitions = concat!(
      "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nBLOCK_RECORD\n70\n3\n",
      "0\nBLOCK_RECORD\n5\nA\n2\n*Model_Space\n0\nBLOCK_RECORD\n5\nB\n2\n*Paper_Space\n",
      "0\nBLOCK_RECORD\n5\nC\n2\nPART\n0\nENDTAB\n0\nENDSEC\n",
      "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nPART\n330\nC\n70\n0\n10\n0\n20\n0\n",
      "0\nCIRCLE\n330\nC\n67\n0\n410\nМодель\n10\n50\n20\n50\n40\n10\n0\nENDBLK\n0\nENDSEC\n",
    );
    let entities = format!(
      "{SQUARE}0\nINSERT\n330\nA\n67\n0\n410\nМодель\n2\npart\n0\nINSERT\n330\nB\n67\n1\n410\nФасад\n2\nPART\n10\n100\n0\nVIEWPORT\n330\nB\n"
    );
    let mut item = sample(definitions, &entities, "").unwrap();
    assert_eq!(item.appearance.spaces.items.len(), 2);
    assert_eq!(item.appearance.spaces.items[1].name, "Фасад");
    assert!(item.appearance.warnings.is_empty());
    check_square(&item, 10.0);
    crate::cad_scene::select_space(&mut item, 1).unwrap();
    assert_eq!(item.primitives.len(), 1);
    assert_eq!(item.bounds.center().x, 150.0);
    assert_eq!(item.unsupported_entities, 1);
    assert!(
      item
        .appearance
        .warnings
        .iter()
        .any(|w| w.contains("VIEWPORT"))
    );
  }

  #[test]
  fn localized_model_owner_uses_the_container_when_space_objects_are_in_blocks() {
    let definitions = format!(
      "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\n*Model_Space\n330\nA\n70\n0\n10\n0\n20\n0\n{SQUARE}0\nCIRCLE\n330\nA\n67\n0\n410\nМодель\n{HOLE}0\nENDBLK\n0\nBLOCK\n2\n*Paper_Space0\n330\nB\n70\n0\n10\n0\n20\n0\n0\nMULTILEADER\n330\nB\n67\n1\n410\nВид\n0\nENDBLK\n0\nENDSEC\n"
    );
    let item = sample(&definitions, "", "").unwrap();
    assert_eq!(item.appearance.spaces.items.len(), 2);
    assert_eq!(item.appearance.spaces.items[1].name, "Вид");
    assert_eq!(item.appearance.spaces.items[1].unsupported_entities, 1);
    assert!(item.appearance.warnings.is_empty());
    check_square(&item, 10.0);
  }

  #[test]
  fn localized_model_owner_warns_when_group_410_names_an_existing_sheet() {
    let definitions = concat!(
      "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nBLOCK_RECORD\n70\n2\n",
      "0\nBLOCK_RECORD\n5\nA\n2\n*Model_Space\n0\nBLOCK_RECORD\n5\nB\n2\n*Paper_Space\n",
      "0\nENDTAB\n0\nENDSEC\n",
    );
    let entities = format!(
      "{SQUARE}0\nCIRCLE\n330\nA\n67\n0\n410\nФасад\n{HOLE}0\nMULTILEADER\n330\nA\n67\n0\n410\nФасад\n0\nLINE\n330\nB\n67\n1\n410\nФасад\n10\n1\n20\n1\n11\n2\n21\n2\n"
    );
    let mut item = sample(definitions, &entities, "").unwrap();
    assert_eq!(item.primitives.len(), 2);
    assert_eq!(item.unsupported_entities, 1);
    assert!(
      item
        .appearance
        .warnings
        .iter()
        .any(|w| w.contains("MULTILEADER"))
    );
    assert!(item.appearance.warnings.iter().any(|w| w.contains("410")));
    crate::cad_scene::select_space(&mut item, 1).unwrap();
    assert_eq!(item.primitives.len(), 1);
    assert_eq!(item.unsupported_entities, 0);
    assert!(item.appearance.warnings.is_empty());
  }

  #[test]
  fn shared_owner_reuses_the_layout_name_even_if_the_first_record_has_no_title() {
    let definitions = concat!(
      "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nBLOCK_RECORD\n70\n1\n",
      "0\nBLOCK_RECORD\n5\nAB\n2\n*Paper_Space\n0\nENDTAB\n0\nENDSEC\n",
    );
    let fill = FILL.replace("97\n0\n", "97\n1\n330\nAB\n");
    let entities = format!(
      "{SQUARE}0\nVIEWPORT\n330\nAB\n0\nCIRCLE\n330\nAB\n410\nСхема\n{HOLE}0\nHATCH\n{fill}"
    );
    let mut item = sample(definitions, &entities, "").unwrap();
    assert_eq!(item.appearance.spaces.items.len(), 2);
    assert_eq!(item.appearance.spaces.items[1].name, "Схема");
    assert_eq!(item.appearance.fills.len(), 1);
    check_square(&item, 0.0);
    crate::cad_scene::select_space(&mut item, 1).unwrap();
    assert_eq!(item.unsupported_entities, 1);
    assert_eq!(item.primitives.len(), 1);
    assert!(item.appearance.fills.is_empty());
  }

  #[test]
  fn two_layouts_use_owners_tab_order_and_per_space_warnings_and_layers() {
    use crate::cad_scene::select_space;
    let definitions = concat!(
      "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nBLOCK_RECORD\n70\n3\n",
      "0\nBLOCK_RECORD\n5\nA\n2\n*Model_Space\n340\nD\n",
      "0\nBLOCK_RECORD\n5\nB\n2\n*Paper_Space\n340\nE\n",
      "0\nBLOCK_RECORD\n5\nC\n2\n*Paper_Space0\n340\nF\n0\nENDTAB\n0\nENDSEC\n",
      "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\n*Paper_Space0\n330\nC\n70\n0\n10\n0\n20\n0\n",
      "0\nMTEXT\n5\nA1\n40\n2.5\n41\n15\n1\nВид сверху\n0\nENDBLK\n0\nENDSEC\n",
    );
    let objects = concat!(
      "0\nSECTION\n2\nOBJECTS\n0\nLAYOUT\n5\nD\n330\n3\n100\nAcDbLayout\n1\nModel\n71\n0\n330\nA\n",
      "0\nLAYOUT\n5\nF\n330\n3\n100\nAcDbPlotSettings\n1\nPlotter\n100\nAcDbLayout\n1\nВерх\n71\n2\n330\nC\n",
      "0\nLAYOUT\n5\nE\n330\n3\n100\nAcDbLayout\n1\nФасад\n71\n1\n330\nB\n0\nENDSEC\n",
    );
    let entities = format!(
      "{SQUARE}0\nCIRCLE\n5\nB1\n102\n{{ACAD_REACTORS\n330\nA\n102\n}}\n330\nB\n{HOLE}0\nVIEWPORT\n330\nB\n0\nHATCH\n330\nC\n{FILL}0\nMTEXT\n410\nверх\n40\n4\n41\n25\n1\nУзел\n"
    );
    let mut item = sample(definitions, &entities, objects).unwrap();
    assert!(!item.path.exists());
    let tabs = &item.appearance.spaces.items;
    assert_eq!(
      tabs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
      ["Модель", "Фасад", "Верх"]
    );
    assert!(tabs.iter().all(|s| s.available));
    assert!(tabs[0].is_model && !tabs[1].is_model && !tabs[2].is_model);
    assert_eq!(tabs[1].unsupported_entities, 1);
    assert!(tabs[1].warnings.iter().any(|w| w.contains("VIEWPORT")));
    assert_eq!(tabs[2].unsupported_entities, 0);
    assert!(item.appearance.warnings.is_empty());
    assert!(item.appearance.texts.is_empty() && item.appearance.fills.is_empty());
    check_square(&item, 0.0);
    let layer = item.appearance.styles[0].layer;
    item.appearance.layers[layer].visible = false;
    item.scale = 2.0;
    item.offset = Point::new(-5.0, 80.0);
    item.rotation = crate::geometry::Rotation::new(1.0);
    select_space(&mut item, 1).unwrap();
    assert_eq!(item.unsupported_entities, 1);
    assert_eq!(item.primitives.len(), 1);
    assert!(item.appearance.primitive_visible(0));
    assert!(
      item
        .appearance
        .warnings
        .iter()
        .any(|w| w.contains("не полностью"))
    );
    assert!(crate::region::measure_region(&item, Point::new(50.0, 50.0)).is_err());
    select_space(&mut item, 2).unwrap();
    assert_eq!(item.unsupported_entities, 0);
    assert!(item.primitives.is_empty());
    assert_eq!(item.appearance.fills.len(), 1);
    assert_eq!(item.appearance.texts.len(), 2);
    assert_eq!(item.appearance.texts[0].width, 15.0);
    assert_eq!(item.appearance.texts[1].width, 25.0);
    assert!(
      !item
        .appearance
        .warnings
        .iter()
        .any(|w| w.contains("VIEWPORT"))
    );
    assert!(select_space(&mut item, 10).is_err());
    assert_eq!(item.appearance.spaces.active, 2);
    select_space(&mut item, 0).unwrap();
    assert_eq!(item.scale, 2.0);
    assert_eq!(item.offset, Point::new(-5.0, 80.0));
    assert_eq!(item.rotation.radians(), 1.0);
    assert!(!item.appearance.layers[layer].visible);
    assert!(item.appearance.warnings.is_empty());
    item.appearance.reset_layers();
    check_square(&item, 0.0);
  }

  #[test]
  fn paper_only_drawing_chooses_first_renderable_text_or_hatch() {
    use crate::cad_scene::select_space;
    let entities = format!(
      "0\nVIEWPORT\n410\nПустой\n0\nHATCH\n410\nЗаливка\n{FILL}0\nMTEXT\n67\n1\n410\nТекст\n40\n2\n1\nПлан\n"
    );
    let mut item = sample("", &entities, "").unwrap();
    assert_eq!(item.appearance.spaces.active, 2);
    assert!(
      item
        .appearance
        .warnings
        .iter()
        .any(|w| w.contains("В модели нет"))
    );
    assert_eq!(item.appearance.fills.len(), 1);
    assert_eq!(item.bounds.width(), 10.0);
    assert_eq!(item.bounds.height(), 5.0);
    assert!(select_space(&mut item, 0).unwrap_err().contains("Модель"));
    assert!(select_space(&mut item, 1).unwrap_err().contains("VIEWPORT"));
    assert_eq!(item.appearance.spaces.active, 2);
    select_space(&mut item, 3).unwrap();
    assert_eq!(item.appearance.texts[0].text, "План");
    assert!(item.appearance.fills.is_empty());
    assert_eq!(item.unsupported_entities, 0);
    let error = sample("", "0\nVIEWPORT\n410\nПустой\n", "")
      .unwrap_err()
      .to_string();
    assert!(error.contains("Модель") && error.contains("Пустой") && error.contains("VIEWPORT"));
  }

  #[test]
  fn anonymous_hatches_dimensions_and_nested_inserts_inherit_their_space() {
    let definitions = format!(
      "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nTile\n70\n0\n10\n0\n20\n0\n0\nHATCH\n8\n0\n{FILL}0\nENDBLK\n0\nBLOCK\n2\nGroup\n70\n0\n10\n0\n20\n0\n0\nINSERT\n2\ntile\n0\nENDBLK\n0\nBLOCK\n2\n*D1\n70\n0\n10\n0\n20\n0\n0\nLINE\n10\n0\n20\n0\n11\n40\n21\n5\n0\nENDBLK\n0\nENDSEC\n"
    );
    let entities = format!(
      "{SQUARE}0\nINSERT\n2\nGROUP\n10\n20\n0\nINSERT\n2\ngroup\n10\n40\n0\nINSERT\n2\nGroup\n10\n60\n410\nВид\n0\nARC_DIMENSION\n2\n*d1\n410\nВид\n0\nHATCH\n410\nВид\n{FILL}0\nHATCH\n410\nВид\n91\n3\n"
    );
    let mut item = sample(&definitions, &entities, "").unwrap();
    check_square(&item, 0.0);
    assert_eq!(item.appearance.fills.len(), 2);
    assert_eq!(item.appearance.fills[0].bounds.min.x, 20.0);
    assert_eq!(item.appearance.fills[1].bounds.min.x, 40.0);
    assert_eq!(item.primitives.len(), 1);
    crate::cad_scene::select_space(&mut item, 1).unwrap();
    assert_eq!(item.appearance.fills.len(), 2);
    assert_eq!(item.appearance.fills[0].bounds.min.x, 60.0);
    assert_eq!(item.appearance.fills[1].bounds.min.x, 0.0);
    assert_eq!(item.primitives.len(), 1);
    assert!(!item.appearance.primitive_diagnostic(0));
    assert_eq!(item.unsupported_entities, 1);
  }

  #[test]
  fn legacy_dxf_keeps_cyrillic_layer_names() {
    let source = concat!(
      "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1018\n9\n$DWGCODEPAGE\n3\nansi_1251\n0\nENDSEC\n",
      "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nLAYER\n70\n1\n0\nLAYER\n2\nНовый_Стены\n70\n0\n62\n3\n6\nCONTINUOUS\n0\nENDTAB\n0\nENDSEC\n",
      "0\nSECTION\n2\nENTITIES\n0\nLINE\n8\nНовый_Стены\n10\n0\n20\n0\n11\n10\n21\n5\n0\nENDSEC\n0\nEOF\n"
    );
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("кириллица.dxf");
    let (bytes, _, errors) = encoding_rs::WINDOWS_1251.encode(source);
    assert!(!errors);
    std::fs::write(&path, bytes.as_ref()).unwrap();
    let item = load_dxf(&path).unwrap();
    let layer = &item.appearance.layers[item.appearance.styles[0].layer];
    assert_eq!(layer.name, "Новый_Стены");
    assert_eq!(std::fs::read(&path).unwrap(), bytes.as_ref());
  }

  #[test]
  fn header_encoding_keeps_layers_blocks_text_and_visibility_in_sync() {
    for (version, page, encoding, name, text) in [
      (
        "AC1018",
        "ansi_1251",
        encoding_rs::WINDOWS_1251,
        "Новый_Стены",
        "План этажа № 1",
      ),
      (
        "AC1018",
        "ANSI_1251",
        encoding_rs::WINDOWS_1251,
        "Новый_Стены",
        "План этажа № 1",
      ),
      (
        "AC1018",
        "ANSI_1252",
        encoding_rs::WINDOWS_1252,
        "Büro_façade",
        "Maß 10 m²",
      ),
      (
        "AC1032",
        "ANSI_1251",
        encoding_rs::UTF_8,
        "Новый_Стены",
        "План этажа № 1",
      ),
    ] {
      let source = format!(
        concat!(
          "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\n{}\n9\n$DWGCODEPAGE\n3\n{}\n0\nENDSEC\n",
          "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nLAYER\n70\n1\n0\nLAYER\n2\n{}\n70\n1\n62\n3\n6\nCONTINUOUS\n0\nENDTAB\n0\nENDSEC\n",
          "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nBlock_{}\n70\n0\n10\n0\n20\n0\n30\n0\n",
          "0\nLINE\n8\n{}\n10\n0\n20\n0\n11\n10\n21\n5\n",
          "0\nMTEXT\n8\n{}\n10\n0\n20\n0\n40\n1\n1\n{}\n0\nENDBLK\n0\nENDSEC\n",
          "0\nSECTION\n2\nENTITIES\n0\nINSERT\n8\n{}\n2\nBlock_{}\n10\n0\n20\n0\n0\nENDSEC\n0\nEOF\n"
        ),
        version, page, name, name, name, name, text, name, name
      );
      let (bytes, _, errors) = encoding.encode(&source);
      assert!(!errors);
      let directory = tempfile::tempdir().unwrap();
      let path = directory.path().join("encoding.dxf");
      std::fs::write(&path, bytes.as_ref()).unwrap();
      let item = load_dxf(&path).unwrap();
      assert_eq!(item.unsupported_entities, 0);
      assert_eq!(item.primitives.len(), 1);
      let style = &item.appearance.styles[0];
      let layer = &item.appearance.layers[style.layer];
      assert_eq!(layer.name, name, "{version}/{page}");
      assert!(
        !layer.initial_visible,
        "Данные заморозки должны относиться к тому же слою"
      );
      assert_eq!(style.color, eframe::egui::Color32::GREEN);
      assert_eq!(item.appearance.texts[0].text, text, "{version}/{page}");
      assert_eq!(item.appearance.texts[0].style.layer, style.layer);
    }
  }

  #[test]
  fn equivalent_half_circles_have_the_same_display_sampling() {
    let semicircle = std::f64::consts::PI;
    assert_eq!(curve_segment_count(semicircle), 36);
    assert_eq!(curve_segment_count(semicircle + 1.0e-15), 36);
    assert_eq!(curve_segment_count(-semicircle - 1.0e-15), 36);
    assert_eq!(curve_segment_count(semicircle + 0.01), 37);
  }

  #[test]
  fn multiline_text_is_not_discarded() {
    let mut drawing = Drawing::new();
    drawing.add_entity(Entity::new(EntityType::MText(dxf::entities::MText {
      text: "Потолок\\PЭтаж 1".to_owned(),
      insertion_point: DxfPoint::new(12.0, 30.0, 0.0),
      initial_text_height: 2.5,
      ..Default::default()
    })));
    let (_, appearance, unsupported) = crate::dxf_scene::extract(&drawing, &Default::default());
    assert_eq!(appearance.texts.len(), 1);
    assert_eq!(appearance.texts[0].origin, Point::new(12.0, 30.0));
    assert_eq!(
      crate::cad_text::plain(&appearance.texts[0].text),
      "Потолок\nЭтаж 1"
    );
    assert_eq!(
      unsupported, 0,
      "MTEXT должен отображаться, а не пропускаться"
    );
  }

  fn reference_fonts(default_font: &str) -> Vec<String> {
    let files = [
      "GOST_Common Italic.ttf",
      "ARIALN.TTF",
      default_font,
      "GOST_Common.ttf",
      default_font,
      default_font,
    ];
    files
      .into_iter()
      .enumerate()
      .map(|(i, file)| crate::dxf_scene::font_warning(file, &format!("СГЕНЕРИР_СТИЛЬ_{}", i + 1)))
      .collect()
  }

  #[test]
  #[ignore = "Нужен локальный эталон DXF_REFERENCE_FIXTURE, чертёж не публикуется"]
  fn reference_drawing_has_no_missing_entities() {
    check_reference("DXF_REFERENCE_FIXTURE", "");
  }

  #[test]
  #[ignore = "Нужен локальный DXF_CONVERTED_REFERENCE_FIXTURE после преобразования DWG"]
  fn converted_plan_keeps_geometry_and_known_font_substitutions() {
    // Конвертер записывает txt в трёх стилях без заданного файла шрифта.
    check_reference("DXF_CONVERTED_REFERENCE_FIXTURE", "txt");
  }

  fn check_reference(variable: &str, default_font: &str) {
    let path = std::env::var_os(variable).unwrap_or_else(|| panic!("Задайте {variable}"));
    let started = std::time::Instant::now();
    let item = load_dxf(Path::new(&path)).unwrap();
    eprintln!(
      "Эталон: {} элементов, {} пропущено, {:?}",
      item.primitives.len(),
      item.unsupported_entities,
      started.elapsed()
    );
    eprintln!(
      "Слои: {}, тексты: {}, заливки: {}, предупреждения: {:?}",
      item.appearance.layers.len(),
      item.appearance.texts.len(),
      item.appearance.fills.len(),
      item.appearance.warnings
    );
    assert_eq!(
      item.unsupported_entities, 0,
      "Часть эталонного чертежа не отображается"
    );
    let mut expected = reference_fonts(default_font);
    let mut actual = item.appearance.warnings.clone();
    expected.sort();
    actual.sort();
    assert_eq!(
      actual, expected,
      "Изменились предупреждения импорта эталона"
    );
    assert!(item.appearance.spaces.items[item.appearance.spaces.active].is_model);
    assert!(item.units.is_known());
    assert_eq!(item.units.factor(), 1.0);
    assert_eq!(item.appearance.layers.len(), 168);
    assert_eq!(item.appearance.source_counts["HATCH"], 566);
    assert_eq!(item.appearance.source_counts["ARC_DIMENSION"], 7);
    assert_eq!(item.appearance.texts.len(), 337);
    assert_eq!(item.appearance.fills.len(), 735);
    assert_eq!(item.primitives.len(), 113_151);
    assert_eq!(item.appearance.styles.len(), item.primitives.len());
    assert!(item.appearance.fills.iter().all(|fill| {
      !fill.indices.is_empty()
        && fill
          .indices
          .iter()
          .all(|index| (*index as usize) < fill.vertices.len())
    }));
  }

  #[test]
  fn semicircle_bulge_passes_through_expected_height() {
    let points = sample_bulge(Point::new(0.0, 0.0), Point::new(10.0, 0.0), 1.0);
    let bounds = Bounds::from_points(points).unwrap();
    assert!((bounds.width() - 10.0).abs() < 0.001);
    assert!((bounds.height() - 5.0).abs() < 0.01);
  }

  #[test]
  fn insert_transform_respects_base_point_rotation_and_scale() {
    let base = DxfPoint::new(10.0, 0.0, 0.0);
    let transform = Transform3::insert(
      &Insert {
        location: DxfPoint::new(100.0, 50.0, 0.0),
        x_scale_factor: 2.0,
        y_scale_factor: 3.0,
        rotation: 90.0,
        ..Default::default()
      },
      &base,
      0,
      0,
    );
    let result = transform.xy(&base);
    assert!((result.x - 100.0).abs() < 0.001);
    assert!((result.y - 50.0).abs() < 0.001);
  }

  #[test]
  fn saved_dxf_is_loaded_with_real_bounds_and_file_name() {
    let unique = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .unwrap()
      .as_nanos();
    let path = std::env::temp_dir().join(format!("dxf_canvas_{unique}.dxf"));
    let mut drawing = Drawing::new();
    drawing.add_entity(Entity::new(EntityType::Line(Line::new(
      DxfPoint::new(-20.0, 10.0, 0.0),
      DxfPoint::new(80.0, 60.0, 0.0),
    ))));
    drawing.save_file(&path).unwrap();

    let item = load_dxf(&path).unwrap();
    std::fs::remove_file(&path).unwrap();

    assert_eq!(item.path, path);
    assert!(item.name.starts_with("dxf_canvas_"));
    assert!((item.bounds.width() - 100.0).abs() < 0.001);
    assert!((item.bounds.height() - 50.0).abs() < 0.001);
    assert_eq!(item.primitives.len(), 1);
  }

  #[test]
  fn circle_with_reversed_normal_is_converted_from_ocs() {
    let mut drawing = Drawing::new();
    drawing.add_entity(Entity::new(EntityType::Circle(Circle {
      center: DxfPoint::new(40.0, 20.0, 0.0),
      radius: 5.0,
      normal: Vector::new(0.0, 0.0, -1.0),
      ..Default::default()
    })));

    let (primitives, unsupported) = extract_primitives(&drawing);
    let bounds = primitives[0].bounds().unwrap();

    assert_eq!(unsupported, 0);
    assert!((bounds.min.x + 45.0).abs() < 0.001);
    assert!((bounds.max.x + 35.0).abs() < 0.001);
    assert!((bounds.min.y - 15.0).abs() < 0.001);
    assert!((bounds.max.y - 25.0).abs() < 0.001);
  }

  #[test]
  fn arc_with_reversed_normal_preserves_ocs_angles() {
    let mut drawing = Drawing::new();
    drawing.add_entity(Entity::new(EntityType::Arc(Arc {
      center: DxfPoint::new(10.0, 20.0, 0.0),
      radius: 5.0,
      normal: Vector::new(0.0, 0.0, -1.0),
      start_angle: 0.0,
      end_angle: 90.0,
      ..Default::default()
    })));
    let (primitives, _) = extract_primitives(&drawing);
    let Primitive::Path { points, .. } = &primitives[0] else {
      panic!()
    };
    assert_eq!(points.first().copied(), Some(Point::new(-15.0, 20.0)));
    assert_eq!(points.last().copied(), Some(Point::new(-10.0, 25.0)));
  }

  #[test]
  fn lwpolyline_bulges_are_transformed_after_sampling() {
    let mut drawing = Drawing::new();
    drawing.add_entity(Entity::new(EntityType::LwPolyline(LwPolyline {
      extrusion_direction: Vector::new(0.0, 0.0, -1.0),
      vertices: vec![
        LwPolylineVertex {
          x: 0.0,
          y: 0.0,
          bulge: 1.0,
          ..Default::default()
        },
        LwPolylineVertex {
          x: 10.0,
          y: 0.0,
          ..Default::default()
        },
      ],
      ..Default::default()
    })));
    let (primitives, _) = extract_primitives(&drawing);
    let bounds = primitives[0].bounds().unwrap();
    assert!((bounds.min.x + 10.0).abs() < 0.001);
    assert!(bounds.max.x.abs() < 0.001);
    assert!((bounds.min.y + 5.0).abs() < 0.001);
  }

  #[test]
  fn polyline_2d_uses_ocs_but_polyline_3d_keeps_world_coordinates() {
    for is_3d in [false, true] {
      let mut drawing = Drawing::new();
      let mut polyline = Polyline {
        normal: Vector::new(0.0, 0.0, -1.0),
        ..Default::default()
      };
      polyline.set_is_3d_polyline(is_3d);
      for x in [10.0, 20.0] {
        polyline.add_vertex(
          &mut drawing,
          Vertex {
            location: DxfPoint::new(x, 5.0, 0.0),
            ..Default::default()
          },
        );
      }
      drawing.add_entity(Entity::new(EntityType::Polyline(polyline)));
      let (primitives, _) = extract_primitives(&drawing);
      let bounds = primitives[0].bounds().unwrap();
      assert_eq!(bounds.min.x, if is_3d { 10.0 } else { -20.0 });
      assert_eq!(bounds.max.x, if is_3d { 20.0 } else { -10.0 });
    }
  }

  #[test]
  fn ocs_accounts_for_elevation_and_normalizes_normal() {
    let projected = Transform3::ocs(&Vector::new(0.0, 2.0, 0.0))
      .plane(7.0)
      .apply(Point::new(10.0, 20.0));
    assert_eq!(projected, Point::new(-10.0, 7.0));
  }

  #[test]
  fn inspection_uses_dxf_vertices_and_distinguishes_closed_curves_from_circles() {
    let source = concat!(
      "0\nSECTION\n2\nENTITIES\n",
      "0\nLWPOLYLINE\n5\nA1\n90\n3\n70\n1\n10\n0\n20\n0\n42\n1\n10\n10\n20\n0\n10\n10\n20\n10\n",
      "0\nCIRCLE\n5\nA2\n10\n30\n20\n30\n40\n5\n",
      "0\nARC\n5\nA3\n10\n40\n20\n40\n40\n5\n50\n0\n51\n90\n",
      "0\nENDSEC\n0\nEOF\n"
    );
    let drawing = Drawing::load(&mut std::io::Cursor::new(source.as_bytes())).unwrap();
    let (primitives, scene, _) =
      crate::dxf_scene::extract(&drawing, &crate::raw_dxf::RawDxf::parse(source));
    let polyline = &scene.source_curves[&0];
    assert_eq!(polyline.nodes.len(), 3);
    assert_eq!(polyline.nodes[2].0, Point::new(10.0, 10.0));
    assert_eq!(polyline.arc_segments, [0]);
    assert!(matches!(&primitives[0], Primitive::Path { points, .. } if points.len() > 3));
    assert_eq!(polyline.seam(), Some([Point::default(); 2]));
    assert_eq!(scene.source_curves[&1].seam(), None);
    assert_eq!(scene.source_curves[&2].seam(), None);
    assert_eq!(scene.source_curves[&2].nodes[0].0, Point::new(45.0, 40.0));
  }

  #[test]
  fn ellipse_projection_preserves_normal_and_major_axis_z() {
    for (major, normal, expected) in [
      (
        Vector::new(4.0, 0.0, 0.0),
        Vector::new(0.0, 0.0, -2.0),
        Point::new(0.0, -2.0),
      ),
      (
        Vector::new(4.0, 0.0, 0.0),
        Vector::new(0.0, 1.0, 1.0),
        Point::new(0.0, 2.0_f64.sqrt()),
      ),
      (
        Vector::new(0.0, 0.0, 4.0),
        Vector::new(0.0, 1.0, 0.0),
        Point::new(2.0, 0.0),
      ),
    ] {
      let mut drawing = Drawing::new();
      drawing.add_entity(Entity::new(EntityType::Ellipse(dxf::entities::Ellipse {
        major_axis: major,
        normal,
        minor_axis_ratio: 0.5,
        start_parameter: 0.0,
        end_parameter: std::f64::consts::PI,
        ..Default::default()
      })));
      let (primitives, unsupported) = extract_primitives(&drawing);
      assert_eq!(unsupported, 0);
      let Primitive::Path { points, .. } = &primitives[0] else {
        panic!("Ожидалась дуга эллипса");
      };
      assert!(
        points
          .iter()
          .any(|p| (p.x - expected.x).hypot(p.y - expected.y) < 1e-6),
        "Неверная проекция: {points:?}, ожидается {expected:?}"
      );
    }
  }

  #[test]
  fn insert_and_child_ocs_are_composed_in_the_correct_order() {
    let mut drawing = Drawing::new();
    drawing.add_block(Block {
      name: "holes".to_owned(),
      entities: vec![Entity::new(EntityType::Circle(Circle {
        center: DxfPoint::new(40.0, 20.0, 0.0),
        radius: 5.0,
        normal: Vector::new(0.0, 0.0, -1.0),
        ..Default::default()
      }))],
      ..Default::default()
    });
    drawing.add_entity(Entity::new(EntityType::Insert(Insert {
      name: "holes".to_owned(),
      location: DxfPoint::new(100.0, 50.0, 0.0),
      x_scale_factor: 2.0,
      y_scale_factor: 2.0,
      extrusion_direction: Vector::new(0.0, 0.0, -1.0),
      ..Default::default()
    })));
    let (primitives, unsupported) = extract_primitives(&drawing);
    let bounds = primitives[0].bounds().unwrap();
    assert_eq!(unsupported, 0);
    assert_eq!(bounds.center(), Point::new(-20.0, 90.0));
    assert!((bounds.width() - 20.0).abs() < 0.001);
  }
}

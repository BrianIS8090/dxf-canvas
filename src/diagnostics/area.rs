use super::{JOIN_TOLERANCE, Marker};
use crate::{
  geometry::{Bounds, DrawingItem, MeasureCurve, Point, Primitive},
  planar::{EdgeShape, expanded, pair_contacts},
  spatial::intersects,
};

/// Граница текущего вида в координатах файла. После поворота чертежа это
/// четырёхугольник, поэтому одного совпадения габаритов для отбора недостаточно.
pub(super) struct CheckArea {
  world: Bounds,
  sides: [EdgeShape; 4],
  tolerance: f64,
}

impl CheckArea {
  pub(super) fn new(item: &DrawingItem, world: Bounds) -> Self {
    let corners = world.corners().map(|p| item.local_point(p));
    Self {
      world,
      sides: std::array::from_fn(|i| EdgeShape::Line(corners[i], corners[(i + 1) % 4])),
      tolerance: 1e-9 / item.units.factor(),
    }
  }

  fn point(&self, item: &DrawingItem, p: Point) -> bool {
    let point = item.world_point(p);
    intersects(
      self.world,
      Bounds {
        min: point,
        max: point,
      },
    )
  }

  fn edge(&self, item: &DrawingItem, edge: EdgeShape) -> bool {
    let (a, b) = edge.ends();
    self.point(item, a)
      || self.point(item, b)
      || (edge.length() > 0.
        && intersects(self.world, item.world_bounds(edge.bounds()))
        && self
          .sides
          .iter()
          .any(|side| !pair_contacts(edge, *side, self.tolerance).is_empty()))
  }

  fn curve(&self, item: &DrawingItem, curve: &MeasureCurve) -> bool {
    match curve {
      MeasureCurve::Line { start, end } => self.edge(item, EdgeShape::Line(*start, *end)),
      MeasureCurve::Round(round) => self.edge(item, EdgeShape::Arc(*round)),
      MeasureCurve::Polyline { points, closed } => {
        points
          .windows(2)
          .any(|pair| self.edge(item, EdgeShape::Line(pair[0], pair[1])))
          || (*closed
            && points.len() > 1
            && self.edge(item, EdgeShape::Line(points[points.len() - 1], points[0])))
      }
    }
  }

  fn primitive(&self, item: &DrawingItem, index: usize) -> bool {
    match item.primitives.get(index) {
      Some(Primitive::Point(p)) => self.point(item, *p),
      Some(p @ Primitive::Path { curves, .. }) if curves.is_empty() => p
        .bounds()
        .is_some_and(|bounds| intersects(self.world, item.world_bounds(bounds))),
      Some(Primitive::Path { curves, .. }) => curves.iter().any(|curve| self.curve(item, curve)),
      None => false,
    }
  }

  pub(super) fn contains_marker(&self, item: &DrawingItem, marker: &Marker) -> bool {
    match *marker {
      Marker::File => true,
      Marker::Point(p) => self.point(item, p),
      Marker::Bounds(bounds) => intersects(self.world, item.world_bounds(bounds)),
      Marker::Span(edge) => self.edge(item, edge),
      Marker::Primitive(index) => self.primitive(item, index),
      Marker::Contour(ref indices) => indices.iter().any(|i| self.primitive(item, *i)),
      Marker::Curve { primitive, curve } => {
        let Some(Primitive::Path { curves, .. }) = item.primitives.get(primitive) else {
          return false;
        };
        curves
          .get(curve)
          .is_some_and(|curve| self.curve(item, curve))
      }
    }
  }
}

/// Меняем только видимость в копии для фоновой задачи. Сохраняем номера
/// объектов и целые исходные кривые, в том числе стыки чуть за границей.
pub(crate) fn restrict_area(item: &mut DrawingItem, area: Bounds) -> Vec<usize> {
  let padding = JOIN_TOLERANCE * item.world_scale().abs() / item.units.factor();
  let adjacent = CheckArea::new(item, expanded(area, padding));
  let exact = CheckArea::new(item, area);
  let mut outside = Vec::new();
  item
    .appearance
    .styles
    .resize_with(item.primitives.len(), Default::default);
  for index in 0..item.primitives.len() {
    if item.appearance.primitive_diagnostic(index) && !adjacent.primitive(item, index) {
      outside.push(index);
      item.appearance.styles[index].visible = false;
    }
  }
  for index in 0..item.appearance.elevations.len() {
    let object = &item.appearance.elevations[index];
    let in_area = if object.primitives.is_empty() {
      intersects(area, item.world_bounds(object.bounds))
    } else {
      object.primitives.clone().any(|i| exact.primitive(item, i))
    };
    if !in_area {
      item.appearance.elevations[index].style.visible = false;
    }
  }
  outside
}

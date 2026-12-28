use crate::geometry::{DrawingItem, MeasureCurve, Point, Primitive, RoundCurve, ViewTransform};
use crate::region::{ElevationChoices, RegionElevation, RegionHit, pick_region};
use eframe::egui::Pos2;

const SNAP_RADIUS: f32 = 10.0;
const SEAM_PRIORITY: f32 = 1.0;
// При различимых линиях выигрывает ближайшая. При совпадении — выбранный файл.
const SELECTED_PRIORITY: f32 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapKind {
  Endpoint,
  CurveStart,
  CurveEnd,
  CurveSeam,
  Midpoint,
  Center,
  Quadrant,
  Perpendicular,
  Contour,
}

impl SnapKind {
  pub fn label(self) -> &'static str {
    match self {
      Self::Endpoint => "Конец",
      Self::CurveStart => "Начало кривой",
      Self::CurveEnd => "Конец кривой",
      Self::CurveSeam => "Начало и конец кривой",
      Self::Midpoint => "Середина",
      Self::Center => "Центр",
      Self::Quadrant => "Квадрант",
      Self::Perpendicular => "Перпендикуляр",
      Self::Contour => "На контуре",
    }
  }
}

#[derive(Clone, Copy, Debug)]
pub struct Snap {
  pub item: usize,
  pub point: Point,
  pub kind: SnapKind,
  pub approximate: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct RoundPick {
  pub item: usize,
  pub curve: RoundCurve,
}

#[cfg(test)]
pub fn pick_round(
  items: &[DrawingItem],
  transform: ViewTransform,
  pointer: Pos2,
  diameter: bool,
) -> Option<RoundPick> {
  pick_round_selected(items, transform, pointer, diameter, None)
}

fn drawing_order(len: usize, selected: Option<usize>) -> impl Iterator<Item = usize> {
  selected
    .filter(|&index| index < len)
    .into_iter()
    .chain((0..len).rev().filter(move |&index| Some(index) != selected))
}

fn pick_round_selected(
  items: &[DrawingItem],
  transform: ViewTransform,
  pointer: Pos2,
  diameter: bool,
  selected: Option<usize>,
) -> Option<RoundPick> {
  let mut best = None;
  let mut best_score = SNAP_RADIUS;
  for index in drawing_order(items.len(), selected) {
    let item = &items[index];
    if !item.is_visible() {
      continue;
    }
    let local = item.local_point(transform.screen_to_world(pointer));
    for primitive_index in nearby_primitives(item, transform, local) {
      let primitive = &item.primitives[primitive_index];
      if !item.appearance.primitive_visible(primitive_index) {
        continue;
      }
      if let Primitive::Path { curves, .. } = primitive {
        for curve in curves {
          if let MeasureCurve::Round(curve) = curve {
            if diameter && !curve.is_full() {
              continue;
            }
            let nearest = curve.nearest(local);
            let distance = transform
              .world_to_screen(item.world_point(nearest))
              .distance(pointer);
            let score = distance
              - if selected == Some(index) {
                SELECTED_PRIORITY
              } else {
                0.0
              };
            if distance < SNAP_RADIUS && score < best_score {
              best_score = score;
              best = Some(RoundPick {
                item: index,
                curve: *curve,
              });
            }
          }
        }
      }
    }
  }
  best
}

pub fn snap_point(
  items: &[DrawingItem],
  transform: ViewTransform,
  pointer: Pos2,
  owner: Option<usize>,
) -> Option<Snap> {
  snap_point_from(items, transform, pointer, owner, None)
}

fn snap_point_from(
  items: &[DrawingItem],
  transform: ViewTransform,
  pointer: Pos2,
  owner: Option<usize>,
  reference: Option<Point>,
) -> Option<Snap> {
  search_snap(items, transform, pointer, owner, reference, None, None)
}

fn search_snap(
  items: &[DrawingItem],
  transform: ViewTransform,
  pointer: Pos2,
  owner: Option<usize>,
  reference: Option<Point>,
  moving: Option<Snap>,
  selected: Option<usize>,
) -> Option<Snap> {
  let mut best = None;
  let mut best_score = f32::INFINITY;
  for index in drawing_order(items.len(), selected) {
    let item = &items[index];
    if !item.is_visible()
      || owner.is_some_and(|owner| owner != index)
      || moving.is_some_and(|snap| snap.item == index)
    {
      continue;
    }
    // Для перпендикуляра переводим исходную точку в координаты целевого чертежа.
    let reference = moving
      .map(|snap| item.local_point(items[snap.item].world_point(snap.point)))
      .or(reference);
    let local = item.local_point(transform.screen_to_world(pointer));
    let mut offer = |point: Point, kind: SnapKind, approximate: bool| {
      let distance = transform
        .world_to_screen(item.world_point(point))
        .distance(pointer);
      let priority = if selected == Some(index) {
        SELECTED_PRIORITY
      } else {
        0.0
      };
      let score = distance - priority
        + match kind {
          SnapKind::Contour => SNAP_RADIUS * 2.0,
          // Стык выигрывает у практически совпадающей привязки, не перехватывая заметно более близкую точку.
          SnapKind::CurveStart | SnapKind::CurveEnd | SnapKind::CurveSeam => -SEAM_PRIORITY,
          _ => 0.0,
        };
      if distance <= SNAP_RADIUS && score < best_score {
        best_score = score;
        best = Some(Snap {
          item: index,
          point,
          kind,
          approximate,
        });
      }
    };
    for primitive_index in nearby_primitives(item, transform, local) {
      let primitive = &item.primitives[primitive_index];
      if !item.appearance.primitive_visible(primitive_index) {
        continue;
      }
      let source = item.appearance.source_curves.get(&primitive_index);
      if let Some(source) = source.filter(|source| source.arc_path) {
        for &(point, kind) in &source.nodes {
          if kind == crate::cad_scene::SourceNodeKind::Center {
            offer(point, SnapKind::Center, false);
          }
        }
      }
      if let Some([start, end]) = source.and_then(|source| source.seam()) {
        if distance(start, end) <= 1.0e-9 {
          offer(start, SnapKind::CurveSeam, false);
        } else {
          offer(start, SnapKind::CurveStart, false);
          offer(end, SnapKind::CurveEnd, false);
        }
      }
      match primitive {
        Primitive::Point(point) => offer(*point, SnapKind::Endpoint, false),
        Primitive::Path { curves, .. } => {
          for curve in curves {
            match curve {
              MeasureCurve::Line { start, end } => {
                if let Some(reference) = reference
                  && let Some(foot) = perpendicular_on_segment(reference, *start, *end)
                  && distance(reference, foot) > 1.0e-9
                {
                  offer(foot, SnapKind::Perpendicular, false);
                }
                offer(*start, SnapKind::Endpoint, false);
                offer(*end, SnapKind::Endpoint, false);
                offer(
                  Point::new((start.x + end.x) * 0.5, (start.y + end.y) * 0.5),
                  SnapKind::Midpoint,
                  false,
                );
                offer(
                  nearest_on_segment(local, *start, *end),
                  SnapKind::Contour,
                  false,
                );
              }
              MeasureCurve::Round(curve) => {
                offer(curve.center, SnapKind::Center, curve.approximate);
                if !curve.is_full() {
                  offer(
                    curve.point_at(curve.start),
                    SnapKind::Endpoint,
                    curve.approximate,
                  );
                  offer(
                    curve.point_at(curve.start + curve.sweep),
                    SnapKind::Endpoint,
                    curve.approximate,
                  );
                  offer(
                    curve.point_at(curve.start + curve.sweep * 0.5),
                    SnapKind::Midpoint,
                    curve.approximate,
                  );
                }
                for quarter in 0..4 {
                  let angle = quarter as f64 * std::f64::consts::FRAC_PI_2;
                  if curve.contains_angle(angle) {
                    offer(curve.point_at(angle), SnapKind::Quadrant, curve.approximate);
                  }
                }
                offer(curve.nearest(local), SnapKind::Contour, curve.approximate);
              }
              MeasureCurve::Polyline { points, closed } => {
                if !closed {
                  if let Some(point) = points.first() {
                    offer(*point, SnapKind::Endpoint, false);
                  }
                  if let Some(point) = points.last() {
                    offer(*point, SnapKind::Endpoint, false);
                  }
                }
                for pair in points.windows(2) {
                  offer(
                    nearest_on_segment(local, pair[0], pair[1]),
                    SnapKind::Contour,
                    true,
                  );
                }
                if *closed && points.len() > 1 {
                  offer(
                    nearest_on_segment(local, points[points.len() - 1], points[0]),
                    SnapKind::Contour,
                    true,
                  );
                }
              }
            }
          }
        }
      }
    }
  }
  best
}

fn nearby_primitives(item: &DrawingItem, transform: ViewTransform, local: Point) -> Vec<usize> {
  if item.appearance.snap_index.matches(item.primitives.len()) {
    let radius = (SNAP_RADIUS as f64 + 0.1) / transform.local_scale(item).abs().max(1.0e-12);
    item
      .appearance
      .snap_index
      .query(crate::spatial::neighborhood(local, radius))
  } else {
    (0..item.primitives.len()).collect()
  }
}

fn perpendicular_on_segment(point: Point, start: Point, end: Point) -> Option<Point> {
  let dx = end.x - start.x;
  let dy = end.y - start.y;
  let denominator = dx * dx + dy * dy;
  if denominator < 1.0e-20 {
    return None;
  }
  let t = ((point.x - start.x) * dx + (point.y - start.y) * dy) / denominator;
  // Привязка только к самому отрезку, не к его воображаемому продолжению.
  (0.0..=1.0)
    .contains(&t)
    .then(|| Point::new(start.x + t * dx, start.y + t * dy))
}

fn nearest_on_segment(point: Point, start: Point, end: Point) -> Point {
  let dx = end.x - start.x;
  let dy = end.y - start.y;
  let denominator = dx * dx + dy * dy;
  if denominator < 1.0e-20 {
    return start;
  }
  let t = (((point.x - start.x) * dx + (point.y - start.y) * dy) / denominator).clamp(0.0, 1.0);
  Point::new(start.x + t * dx, start.y + t * dy)
}

#[derive(Clone, Debug)]
pub struct Dimension {
  pub item: usize,
  pub kind: DimensionKind,
  pub label: Point,
  pub approximate: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum DimensionKind {
  Linear {
    start: Point,
    end: Point,
  },
  Round {
    curve: RoundCurve,
    diameter: bool,
  },
  Angle {
    first: Point,
    vertex: Point,
    last: Point,
  },
  Region(std::sync::Arc<crate::region::RegionMeasurement>),
}

pub struct RegionLabels {
  pub area: String,
  pub perimeter: String,
  pub slit_length: Option<String>,
  pub unit: &'static str,
}

// Для карточки и подписи используем один перевод в метры и одинаковое округление.
pub fn region_labels(
  item: &DrawingItem,
  region: &crate::region::RegionMeasurement,
) -> RegionLabels {
  let known = item.units.is_known();
  let factor = if known {
    item.units.factor() / 1000.0
  } else {
    1.0
  };
  let value = if known { metric_number } else { number };
  RegionLabels {
    area: value(region.area * factor * factor),
    perimeter: value(region.perimeter * factor),
    slit_length: (region.slit_count > 0).then(|| value(region.slit_length * factor)),
    unit: if known { "м" } else { "ед. DXF" },
  }
}

impl Dimension {
  pub fn linear(item: usize, start: Point, end: Point, label: Point) -> Self {
    Self {
      item,
      kind: DimensionKind::Linear { start, end },
      label,
      approximate: false,
    }
  }

  pub fn value(&self) -> f64 {
    match self.kind {
      DimensionKind::Linear { start, end } => distance(start, end),
      DimensionKind::Round { curve, diameter } => curve.radius * if diameter { 2.0 } else { 1.0 },
      DimensionKind::Angle {
        first,
        vertex,
        last,
      } => angle_radians(first, vertex, last).abs().to_degrees(),
      DimensionKind::Region(ref region) => region.area,
    }
  }

  pub fn round(pick: RoundPick, diameter: bool, label: Point) -> Self {
    Self {
      item: pick.item,
      kind: DimensionKind::Round {
        curve: pick.curve,
        diameter,
      },
      label,
      approximate: pick.curve.approximate,
    }
  }

  pub fn text(&self, item: &DrawingItem) -> String {
    if let DimensionKind::Region(region) = &self.kind {
      let labels = region_labels(item, region);
      let mut text = format!(
        "{}S = {} {}²\nP = {} {}",
        if self.approximate { "≈ " } else { "" },
        labels.area,
        labels.unit,
        labels.perimeter,
        labels.unit
      );
      if region.contour_only {
        text.push_str("\nОтдельный контур · без вычитания отверстий");
      } else {
        text.push_str(&format!(" · отверстий: {}", region.holes));
      }
      if let Some(length) = labels.slit_length {
        text.push_str(&format!(
          "\nПрорези: {} · {} {} (включены в P)",
          region.slit_count, length, labels.unit
        ));
      }
      match region.elevation {
        RegionElevation::Level(z) => text.push_str(&format!("\nУровень {}", level_label(item, z))),
        RegionElevation::Projection => text.push_str("\nОбщая проекция на плоскость XY"),
        RegionElevation::SinglePlane => {}
      }
      return text;
    }
    if matches!(self.kind, DimensionKind::Angle { .. }) {
      return format!(
        "{}{}°",
        if self.approximate { "≈ " } else { "" },
        number(self.value())
      );
    }
    let prefix = match self.kind {
      DimensionKind::Linear { .. } => "",
      DimensionKind::Round { diameter: true, .. } => "Ø ",
      DimensionKind::Round {
        diameter: false, ..
      } => "R ",
      DimensionKind::Angle { .. } | DimensionKind::Region(_) => unreachable!(),
    };
    let value = self.value() * item.units.factor();
    let digits = if value.abs() < 0.001 { 6 } else { 3 };
    let number = format!("{value:.digits$}");
    let number = number
      .trim_end_matches('0')
      .trim_end_matches('.')
      .replace('.', ",");
    format!(
      "{}{prefix}{number} {}",
      if self.approximate { "≈ " } else { "" },
      item.units.label()
    )
  }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
  #[default]
  Select,
  Align,
  Linear,
  Diameter,
  Radius,
  Angle,
  Region,
}

enum Draft {
  Start(Snap),
  AngleVertex { first: Snap, vertex: Snap },
  Place(Dimension),
  Region(RegionSelection),
}

struct RegionSelection {
  world: Point,
  targets: Vec<RegionTarget>,
  active: usize,
}

struct RegionTarget {
  item: usize,
  hit: Result<RegionHit, String>,
}

pub fn level_label(item: &DrawingItem, z: f64) -> String {
  format!(
    "Z = {} {}",
    metric_number(z * item.units.factor()),
    item.units.label()
  )
}

#[derive(Default)]
pub struct MeasurementState {
  pub tool: Tool,
  pub contour_only: bool,
  pub completed: Vec<Dimension>,
  draft: Option<Draft>,
  pub notice: Option<String>,
  align_history: Vec<(usize, Point)>,
}

impl MeasurementState {
  pub fn has_draft(&self) -> bool {
    self.draft.is_some()
  }

  pub fn take_alignment(&mut self) -> Option<(usize, Point)> {
    self.align_history.pop()
  }

  #[cfg(test)]
  pub fn can_undo(&self) -> bool {
    self.draft.is_some()
      || if self.tool == Tool::Align {
        !self.align_history.is_empty()
      } else {
        !self.completed.is_empty()
      }
  }

  pub fn set_tool(&mut self, tool: Tool) {
    self.align_history.clear();
    self.tool = tool;
    self.draft = None;
    self.notice = None;
  }

  pub fn start_snap(&self) -> Option<Snap> {
    match self.draft {
      Some(Draft::Start(snap)) => Some(snap),
      Some(Draft::AngleVertex { vertex, .. }) => Some(vertex),
      _ => None,
    }
  }

  pub fn hover_snap_selected(
    &self,
    items: &[DrawingItem],
    transform: ViewTransform,
    pointer: Pos2,
    selected: Option<usize>,
  ) -> Option<Snap> {
    if self.draft.is_none()
      && matches!(self.tool, Tool::Linear | Tool::Angle | Tool::Align)
      && selected.is_some()
    {
      return search_snap(items, transform, pointer, None, None, None, selected);
    }
    self.hover_snap(items, transform, pointer)
  }

  pub fn hover_snap(
    &self,
    items: &[DrawingItem],
    transform: ViewTransform,
    pointer: Pos2,
  ) -> Option<Snap> {
    if self.tool == Tool::Align {
      if let Some(anchor) = self.start_snap()
        && !items.get(anchor.item)?.is_visible()
      {
        return None;
      }
      return search_snap(
        items,
        transform,
        pointer,
        None,
        None,
        self.start_snap(),
        None,
      );
    }
    if !matches!(self.tool, Tool::Linear | Tool::Angle) {
      return None;
    }
    let owner = match self.draft {
      Some(Draft::Start(snap)) => Some(snap.item),
      Some(Draft::AngleVertex { first, .. }) => Some(first.item),
      Some(Draft::Place(_) | Draft::Region(_)) => return None,
      None => None,
    };
    if let Some(start) = self.start_snap()
      && self.tool == Tool::Linear
    {
      snap_point_from(items, transform, pointer, owner, Some(start.point))
    } else {
      snap_point(items, transform, pointer, owner)
    }
  }

  pub fn hover_round(
    &self,
    items: &[DrawingItem],
    transform: ViewTransform,
    pointer: Pos2,
    selected: Option<usize>,
  ) -> Option<RoundPick> {
    if self.draft.is_some() || !matches!(self.tool, Tool::Diameter | Tool::Radius) {
      return None;
    }
    pick_round_selected(
      items,
      transform,
      pointer,
      self.tool == Tool::Diameter,
      selected,
    )
  }

  #[cfg(test)]
  pub fn align_click(
    &mut self,
    items: &mut [DrawingItem],
    view: ViewTransform,
    pointer: Pos2,
  ) -> Option<usize> {
    self.align_click_selected(items, view, pointer, None)
  }

  pub fn align_click_selected(
    &mut self,
    items: &mut [DrawingItem],
    view: ViewTransform,
    pointer: Pos2,
    selected: Option<usize>,
  ) -> Option<usize> {
    self.notice = None;
    let Some(snap) = self.hover_snap_selected(items, view, pointer, selected) else {
      self.notice = Some(
        if self.start_snap().is_some() {
          "Укажите привязку на другом чертеже · Esc — отмена"
        } else {
          "Укажите точку на видимой геометрии перемещаемого чертежа"
        }
        .into(),
      );
      return None;
    };
    let Some(anchor) = self.start_snap() else {
      self.draft = Some(Draft::Start(snap));
      return Some(snap.item);
    };
    let target = items[snap.item].world_point(snap.point);
    let source = &mut items[anchor.item];
    let current = source.world_point(anchor.point);
    let offset = Point::new(
      source.offset.x + (target.x - current.x),
      source.offset.y + (target.y - current.y),
    );
    if !offset.x.is_finite() || !offset.y.is_finite() {
      return None;
    }
    if offset != source.offset {
      self.align_history.push((anchor.item, source.offset));
      source.offset = offset;
    }
    self.draft = None;
    self.notice = Some("Точки совмещены · Ctrl+Z — вернуть · Esc — к выбору".into());
    Some(anchor.item)
  }

  #[cfg(test)]
  pub fn undo_alignment(&mut self, items: &mut [DrawingItem]) -> Option<usize> {
    self.notice = None;
    if self.draft.take().is_some() {
      return None;
    }
    let (index, offset) = self.take_alignment()?;
    items.get_mut(index)?.offset = offset;
    Some(index)
  }

  fn begin_region(&mut self, items: &[DrawingItem], world: Point, selected: Option<usize>) {
    let mut targets = Vec::new();
    for index in drawing_order(items.len(), selected) {
      let item = &items[index];
      if !item.is_visible() {
        continue;
      }
      let local = item.local_point(world);
      let Some(hit) =
        pick_region(item, local, self.contour_only, RegionElevation::SinglePlane).transpose()
      else {
        continue;
      };
      targets.push(RegionTarget { item: index, hit });
    }
    self.draft = None;
    let Some(first) = targets.first() else {
      self.notice = Some("Не найден замкнутый контур. Щёлкните внутри детали и проверьте видимость слоёв, разрывы и разветвления.".into());
      return;
    };
    self.notice = first.hit.as_ref().err().cloned();
    if targets.len() > 1 || first.hit.is_ok() {
      self.draft = Some(Draft::Region(RegionSelection {
        world,
        targets,
        active: 0,
      }));
    }
  }

  fn region_selection(&self) -> Option<&RegionSelection> {
    match &self.draft {
      Some(Draft::Region(selection)) => Some(selection),
      _ => None,
    }
  }

  pub fn region_target(&self) -> Option<(usize, usize)> {
    let selection = self.region_selection()?;
    Some((
      selection.targets[selection.active].item,
      selection.targets.len(),
    ))
  }

  // Карточка показывает уже вычисленную область даже до размещения подписи.
  pub fn selected_region(&self) -> Option<&crate::region::RegionMeasurement> {
    let selection = self.region_selection()?;
    match &selection.targets[selection.active].hit {
      Ok(RegionHit::Ready(region)) => Some(region),
      _ => None,
    }
  }

  pub fn next_region_target(&mut self) {
    if let Some(Draft::Region(selection)) = &mut self.draft {
      selection.active = (selection.active + 1) % selection.targets.len();
      self.notice = selection.targets[selection.active]
        .hit
        .as_ref()
        .err()
        .cloned();
    }
  }

  pub fn set_region_mode(&mut self, items: &[DrawingItem], contour_only: bool) {
    let current = self
      .region_selection()
      .map(|s| (s.world, s.targets[s.active].item));
    self.set_tool(Tool::Region);
    self.contour_only = contour_only;
    if let Some((point, index)) = current {
      self.begin_region(items, point, Some(index));
    }
  }

  pub fn pending_elevation(&self) -> Option<(usize, &ElevationChoices)> {
    let selection = self.region_selection()?;
    let target = &selection.targets[selection.active];
    let Ok(RegionHit::Choose(choices)) = &target.hit else {
      return None;
    };
    Some((target.item, choices))
  }

  pub fn choose_elevation(&mut self, items: &[DrawingItem], choice: RegionElevation) {
    let Some((index, choices)) = self.pending_elevation() else {
      return;
    };
    if !matches!(choice, RegionElevation::Projection)
      && !matches!(choice, RegionElevation::Level(z) if choices.levels.contains(&z))
    {
      return;
    }
    let Some(item) = items.get(index).filter(|item| item.is_visible()) else {
      self.cancel();
      return;
    };
    let Some(Draft::Region(selection)) = &mut self.draft else {
      return;
    };
    let point = item.local_point(selection.world);
    match pick_region(item, point, self.contour_only, choice) {
      Ok(Some(hit)) => {
        selection.targets[selection.active].hit = Ok(hit);
        self.notice = None;
      }
      Ok(None) => {
        self.notice = Some("На выбранном уровне в этой точке нет замкнутого контура.".into())
      }
      Err(error) => self.notice = Some(error),
    }
  }

  fn placement(&self, items: &[DrawingItem], world: Point) -> Option<Dimension> {
    match self.draft.as_ref()? {
      Draft::Place(dimension) => {
        let item = items.get(dimension.item).filter(|item| item.is_visible())?;
        let mut result = dimension.clone();
        result.label = item.local_point(world);
        Some(result)
      }
      Draft::Region(selection) => {
        let target = &selection.targets[selection.active];
        let Ok(RegionHit::Ready(region)) = &target.hit else {
          return None;
        };
        let item = items.get(target.item).filter(|item| item.is_visible())?;
        Some(Dimension {
          item: target.item,
          label: item.local_point(world),
          approximate: region.approximate,
          kind: DimensionKind::Region(region.clone()),
        })
      }
      _ => None,
    }
  }

  #[cfg(test)]
  pub fn click(&mut self, items: &[DrawingItem], transform: ViewTransform, pointer: Pos2) {
    self.click_selected(items, transform, pointer, None);
  }

  pub fn click_selected(
    &mut self,
    items: &[DrawingItem],
    transform: ViewTransform,
    pointer: Pos2,
    selected: Option<usize>,
  ) {
    if self.pending_elevation().is_some() {
      return;
    }
    self.notice = None;
    let world = transform.screen_to_world(pointer);
    if let Some(dimension) = self.placement(items, world) {
      self.completed.push(dimension);
      self.draft = None;
      return;
    }
    if self.tool == Tool::Region {
      self.begin_region(items, world, selected);
      return;
    }
    if let Some(snap) = self.hover_snap_selected(items, transform, pointer, selected) {
      if let Some(Draft::AngleVertex { first, vertex }) = self.draft {
        if distance(vertex.point, snap.point) > 1e-9 {
          self.draft = Some(Draft::Place(angle_dimension(first, vertex, snap)));
        }
        return;
      }
      if let Some(Draft::Start(start)) = self.draft {
        if distance(start.point, snap.point) > 1.0e-9 {
          if self.tool == Tool::Angle {
            self.draft = Some(Draft::AngleVertex {
              first: start,
              vertex: snap,
            });
            return;
          }
          let mut dimension = Dimension::linear(start.item, start.point, snap.point, snap.point);
          dimension.approximate = start.approximate || snap.approximate;
          self.draft = Some(Draft::Place(dimension));
        }
      } else {
        self.draft = Some(Draft::Start(snap));
      }
    } else if let Some(pick) = self.hover_round(items, transform, pointer, selected) {
      let local = items[pick.item].local_point(transform.screen_to_world(pointer));
      self.draft = Some(Draft::Place(Dimension::round(
        pick,
        self.tool == Tool::Diameter,
        local,
      )));
    }
  }

  pub fn preview(
    &self,
    items: &[DrawingItem],
    transform: ViewTransform,
    pointer: Pos2,
  ) -> Option<Dimension> {
    if self.tool == Tool::Align {
      return None;
    }
    match &self.draft {
      Some(Draft::Place(_) | Draft::Region(_)) => {
        self.placement(items, transform.screen_to_world(pointer))
      }
      Some(Draft::Start(start)) => {
        if self.tool == Tool::Angle {
          return None;
        }
        let snap = self.hover_snap(items, transform, pointer)?;
        if distance(start.point, snap.point) < 1.0e-9 {
          return None;
        }
        let mut result = Dimension::linear(start.item, start.point, snap.point, snap.point);
        result.approximate = start.approximate || snap.approximate;
        Some(result)
      }
      Some(Draft::AngleVertex { first, vertex }) => {
        let snap = self.hover_snap(items, transform, pointer)?;
        (distance(vertex.point, snap.point) > 1e-9).then(|| angle_dimension(*first, *vertex, snap))
      }
      None => None,
    }
  }

  pub fn cancel(&mut self) {
    self.notice = None;
    if self.draft.take().is_none() {
      self.tool = Tool::Select;
    }
  }

  pub fn undo(&mut self) {
    if self.draft.take().is_none() {
      self.completed.pop();
    }
  }

  pub fn clear(&mut self) {
    self.align_history.clear();
    self.notice = None;
    self.completed.clear();
    self.draft = None;
  }

  pub fn remove_item(&mut self, index: usize) {
    self.align_history.clear();
    self.notice = None;
    self.draft = None;
    self.completed.retain(|dimension| dimension.item != index);
    for dimension in &mut self.completed {
      if dimension.item > index {
        dimension.item -= 1;
      }
    }
  }

  pub fn hint(&self) -> &'static str {
    match (&self.draft, self.tool) {
      (Some(Draft::Start(_)), Tool::Align) => "Укажите точку на другом чертеже · Esc — отмена",
      (_, Tool::Align) => "Укажите точку на чертеже, который нужно переместить",
      (Some(Draft::Region(_)), _) if self.pending_elevation().is_some() => {
        "Выберите уровень Z или общую проекцию · Esc — отмена"
      }
      (Some(Draft::Place(_) | Draft::Region(_)), _) => {
        "Расположите размер и щёлкните · Esc — отмена"
      }
      (Some(Draft::Start(_)), Tool::Angle) => {
        "Угол: выберите вершину (вторую точку) · Esc — отмена"
      }
      (Some(Draft::AngleVertex { .. }), _) => {
        "Угол: выберите третью точку на втором луче · Esc — отмена"
      }
      (Some(Draft::Start(_)), _) => {
        "Вторая точка на детали · Доступен «Перпендикуляр» · Esc — отмена"
      }
      (_, Tool::Linear) => "Выберите первую точку с привязкой · Размер по исходному DXF",
      (_, Tool::Diameter) => "Щёлкните по контуру круглого отверстия · Затем расположите размер",
      (_, Tool::Radius) => "Щёлкните по круговой дуге скругления · Затем расположите размер",
      (_, Tool::Angle) => {
        "Угол: первая точка → вершина → третья точка → размещение · Меньший угол 0–180°"
      }
      (_, Tool::Region) => {
        if self.contour_only {
          "Щёлкните внутри элемента · Меньший замкнутый объект; иначе цепочка линий/дуг · Без вычитания отверстий"
        } else {
          "Щёлкните внутри детали · S без отверстий · P включает границы и прорези · Для планов выберите «Отдельный контур»"
        }
      }
      (_, Tool::Select) => {
        "ЛКМ — двигать · Круглый маркер — поворот, Shift: 45° · Угловые маркеры / Ctrl+колесо — масштаб детали"
      }
    }
  }
}

fn number(value: f64) -> String {
  let digits = if value.abs() < 0.001 { 6 } else { 3 };
  format!("{value:.digits$}")
    .trim_end_matches('0')
    .trim_end_matches('.')
    .replace('.', ",")
}

fn metric_number(value: f64) -> String {
  // Не округляем мелкую деталь до нуля после перевода миллиметров в метры.
  let digits = if value == 0.0 {
    3
  } else {
    (5.0 - value.abs().log10().floor()).clamp(3.0, 12.0) as usize
  };
  format!("{value:.digits$}")
    .trim_end_matches('0')
    .trim_end_matches('.')
    .replace('.', ",")
}

pub fn angle_radians(first: Point, vertex: Point, last: Point) -> f64 {
  let a = Point::new(first.x - vertex.x, first.y - vertex.y);
  let b = Point::new(last.x - vertex.x, last.y - vertex.y);
  (a.x * b.y - a.y * b.x).atan2(a.x * b.x + a.y * b.y)
}

fn angle_dimension(first: Snap, vertex: Snap, last: Snap) -> Dimension {
  Dimension {
    item: first.item,
    label: last.point,
    kind: DimensionKind::Angle {
      first: first.point,
      vertex: vertex.point,
      last: last.point,
    },
    approximate: first.approximate || vertex.approximate || last.approximate,
  }
}

pub fn distance(a: Point, b: Point) -> f64 {
  (a.x - b.x).hypot(a.y - b.y)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::geometry::{DrawingItem, Point, ViewTransform};
  use eframe::egui::{Pos2, Vec2};

  fn imported(drawing: dxf::Drawing) -> DrawingItem {
    // Параллельные тесты не должны перезаписывать общий файл при одинаковом времени.
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("measurement.dxf");
    drawing.save_file(&path).unwrap();
    crate::dxf_import::load_dxf(&path).unwrap()
  }

  #[test]
  fn measurement_snaps_projected_centers_for_lengths_and_alignment() {
    use dxf::entities::{Arc, Circle, Ellipse, Entity, EntityType};
    let mut drawing = dxf::Drawing::new();
    drawing.header.version = dxf::enums::AcadVersion::R2000;
    for (i, entity) in [
      EntityType::Circle(Circle {
        center: dxf::Point::new(0.0, 0.0, 50.0),
        radius: 20.0,
        normal: dxf::Vector::new(0.0, 0.6, 0.8),
        ..Default::default()
      }),
      EntityType::Ellipse(Ellipse {
        center: dxf::Point::new(100.0, 30.0, 0.0),
        major_axis: dxf::Vector::new(20.0, 0.0, 0.0),
        minor_axis_ratio: 0.5,
        start_parameter: 0.1,
        end_parameter: 0.5,
        ..Default::default()
      }),
      EntityType::Arc(Arc {
        center: dxf::Point::new(-200.0, 0.0, 50.0),
        radius: 20.0,
        normal: dxf::Vector::new(0.0, 0.6, 0.8),
        start_angle: 5.0,
        end_angle: 25.0,
        ..Default::default()
      }),
    ]
    .into_iter()
    .enumerate()
    {
      let mut entity = Entity::new(entity);
      entity.common.layer = format!("L{i}");
      drawing.add_entity(entity);
    }
    let mut item = imported(drawing);
    item.rotation = crate::geometry::Rotation::new(0.8);
    item.scale = 1.75;
    let center = |i: usize| Point::new(i as f64 * 100.0, 30.0);
    for i in 0..3 {
      for zoom in [0.1, 1.0, 100.0, 10_000.0] {
        let view = ViewTransform::centered(zoom, Pos2::ZERO, item.world_point(center(i)));
        let items = std::slice::from_ref(&item);
        let snap = snap_point(items, view, Pos2::ZERO, None).unwrap();
        assert_eq!(snap.kind, SnapKind::Center);
        assert!(distance(snap.point, center(i)) < 1e-9);
        assert!(!snap.approximate);
        let Primitive::Path { points, .. } = &item.primitives[i] else {
          panic!()
        };
        let edge = view.world_to_screen(item.world_point(points[0]));
        for diameter in [true, false] {
          assert!(pick_round(items, view, edge, diameter).is_none());
        }
      }
      let view = ViewTransform::centered(4.0, Pos2::ZERO, item.world_point(center(i)));
      let layer = item.appearance.styles[i].layer;
      item.appearance.layers[layer].visible = false;
      assert!(snap_point(std::slice::from_ref(&item), view, Pos2::ZERO, None).is_none());
      item.appearance.layers[layer].visible = true;
    }
    let view = ViewTransform::new(4.0, Pos2::ZERO);
    let mut state = MeasurementState::default();
    state.set_tool(Tool::Linear);
    for i in [0, 1, 2] {
      let mouse = view.world_to_screen(item.world_point(center(i)));
      state.click(std::slice::from_ref(&item), view, mouse);
    }
    assert_eq!(state.completed[0].value(), 100.0);
    state.set_tool(Tool::Align);
    let mut items = [item.clone(), item];
    items[1].offset.x += 1000.0;
    let a = view.world_to_screen(items[0].world_point(center(2)));
    let b = view.world_to_screen(items[1].world_point(center(1)));
    assert_eq!(state.align_click(&mut items, view, a), Some(0));
    items[1].appearance.hidden = true;
    assert_eq!(state.align_click(&mut items, view, b), None);
    items[1].appearance.hidden = false;
    assert_eq!(state.align_click(&mut items, view, b), Some(0));
    assert!(
      distance(
        items[0].world_point(center(2)),
        items[1].world_point(center(1))
      ) < 1e-9
    );
  }

  #[test]
  fn alignment_of_rotated_inch_and_mm_squares_preserves_source_dimensions() {
    use dxf::{
      entities::{Entity, EntityType, Line},
      enums::{AcadVersion, Units},
    };
    let square = |units, side: f64| {
      let mut drawing = dxf::Drawing::new();
      drawing.header.version = AcadVersion::R2000;
      drawing.header.default_drawing_units = units;
      let corners = [(0., 0.), (side, 0.), (side, side), (0., side)];
      for i in 0..4 {
        let (x, y) = corners[i];
        let (u, v) = corners[(i + 1) % 4];
        drawing.add_entity(Entity::new(EntityType::Line(Line::new(
          dxf::Point::new(x, y, 0.0),
          dxf::Point::new(u, v, 0.0),
        ))));
      }
      imported(drawing)
    };
    let mut items = [square(Units::Inches, 1.0), square(Units::Millimeters, 25.4)];
    let view = ViewTransform::new(15.0, Pos2::new(100.0, 500.0));
    let dimension = Dimension::linear(0, Point::default(), Point::new(1.0, 0.0), Point::default());
    assert_eq!(dimension.text(&items[0]), "25,4 мм");
    items[1].offset = Point::new(45.0, 2.0);
    for item in &mut items {
      item.rotation = crate::geometry::Rotation::new(0.7);
    }
    let mut state = MeasurementState::default();
    state.set_tool(Tool::Align);
    for index in [0, 1] {
      let corner = view.world_to_screen(items[index].world_point(Point::default()));
      assert_eq!(state.align_click(&mut items, view, corner), Some(0));
    }
    for (a, b) in items[0]
      .bounds
      .corners()
      .into_iter()
      .zip(items[1].bounds.corners())
    {
      let target = items[1].world_point(b);
      assert!(distance(items[0].world_point(a), target) < 1.0e-9);
      assert!(distance(items[0].local_point(target), a) < 1.0e-9);
    }
    assert_eq!(items[0].scale, 1.0);
    let anchor = items[0].world_point(Point::default());
    items[0].set_scale_keeping_anchor(3.0, Point::default(), anchor);
    assert!(distance(items[0].world_point(Point::default()), anchor) < 1.0e-9);
    assert_eq!(dimension.text(&items[0]), "25,4 мм");
  }

  #[test]
  fn alignment_snaps_between_files_with_different_placement_and_can_undo() {
    use dxf::entities::{Circle, Entity, EntityType};
    let mut drawing = dxf::Drawing::new();
    drawing.add_entity(Entity::new(EntityType::Circle(Circle {
      center: dxf::Point::new(7.0, 11.0, 0.0),
      radius: 6.0,
      ..Default::default()
    })));
    let mut items = [imported(drawing.clone()), imported(drawing)];
    items[0].rotation = crate::geometry::Rotation::new(0.7);
    items[0].scale = 1.7;
    items[0].offset = Point::new(-5.0, 10.0);
    items[1].offset = Point::new(90.0, -20.0);
    items[1].rotation = crate::geometry::Rotation::new(-0.9);
    items[1].scale = 2.3;
    let view = ViewTransform::new(4.0, Pos2::new(200.0, 250.0));
    let source = Point::new(13.0, 11.0);
    let target = Point::new(7.0, 11.0);
    let initial = items[0].offset;
    let original_angle = items[0].rotation.radians();
    let fixed = items[1].world_point(target);
    let first = view.world_to_screen(items[0].world_point(source)) + Vec2::new(2.0, 1.0);
    let second = view.world_to_screen(fixed) + Vec2::new(-3.0, 1.0);
    let mut state = MeasurementState::default();
    state.set_tool(Tool::Align);
    assert_eq!(state.align_click(&mut items, view, first), Some(0));
    assert!(state.hover_snap(&items, view, first).is_none());
    assert_eq!(state.align_click(&mut items, view, first), None);
    assert_eq!(items[0].offset, initial);
    state.cancel();
    assert!(state.start_snap().is_none());
    state.align_click(&mut items, view, first);
    items[1].appearance.layers[0].visible = false;
    assert!(state.hover_snap(&items, view, second).is_none());
    items[1].appearance.layers[0].visible = true;
    assert_eq!(
      state.hover_snap(&items, view, second).unwrap().kind,
      SnapKind::Center
    );
    assert_eq!(state.align_click(&mut items, view, second), Some(0));
    assert!(distance(items[0].world_point(source), fixed) < 1e-10);
    assert_eq!(items[1].world_point(target), fixed);
    assert_eq!(items[0].rotation.radians(), original_angle);
    assert_eq!(items[0].scale, 1.7);
    assert!(state.completed.is_empty());
    state.undo_alignment(&mut items);
    assert_eq!(items[0].offset, initial);
  }

  #[test]
  fn alignment_projects_normal_in_target_coordinates_and_preserves_dimensions() {
    use dxf::entities::{Entity, EntityType, Line};
    let mut drawing = dxf::Drawing::new();
    drawing.add_entity(Entity::new(EntityType::Line(Line::new(
      dxf::Point::origin(),
      dxf::Point::new(100.0, 0.0, 0.0),
    ))));
    let mut items = [imported(drawing.clone()), imported(drawing)];
    items[1].rotation = crate::geometry::Rotation::new(0.9);
    items[1].scale = 2.0;
    let anchor_world = items[1].world_point(Point::new(28.0, 35.0));
    items[0].offset = anchor_world;
    let foot = items[1].world_point(Point::new(28.0, 0.0));
    let view = ViewTransform::new(3.0, Pos2::new(100.0, 250.0));
    let mut state = MeasurementState::default();
    state.completed.push(Dimension::linear(
      0,
      Point::default(),
      Point::new(100.0, 0.0),
      Point::new(50.0, 10.0),
    ));
    state.set_tool(Tool::Align);
    state.align_click(&mut items, view, view.world_to_screen(anchor_world));
    let cursor = view.world_to_screen(foot) + Vec2::new(1.0, 2.0);
    assert_eq!(
      state.hover_snap(&items, view, cursor).unwrap().kind,
      SnapKind::Perpendicular
    );
    state.align_click(&mut items, view, cursor);
    assert!(distance(items[0].world_point(Point::default()), foot) < 1e-9);
    state.undo_alignment(&mut items);
    assert!(distance(items[0].offset, anchor_world) < 1e-9);
    assert_eq!(state.completed[0].value(), 100.0);
    assert!(!state.can_undo());
  }

  #[test]
  fn linear_dimension_uses_closed_ellipse_seam_after_layout_transform() {
    use dxf::entities::{Ellipse, Entity, EntityType, Line};
    let mut drawing = dxf::Drawing::new();
    drawing.header.version = dxf::enums::AcadVersion::R2000;
    let mut ellipse = Entity::new(EntityType::Ellipse(Ellipse {
      major_axis: dxf::Vector::new(10.0, 0.0, 0.0),
      minor_axis_ratio: 0.6,
      start_parameter: 0.7,
      end_parameter: 0.7 + std::f64::consts::TAU,
      ..Default::default()
    }));
    ellipse.common.layer = "Контур".into();
    drawing.add_entity(ellipse);
    drawing.add_entity(Entity::new(EntityType::Line(Line::new(
      dxf::Point::new(35.0, 10.0, 0.0),
      dxf::Point::new(40.0, 10.0, 0.0),
    ))));
    let mut item = imported(drawing);
    item.offset = Point::new(80.0, -20.0);
    item.scale = 1.8;
    item.rotation = crate::geometry::Rotation::new(0.5);
    let view = ViewTransform::new(4.0, Pos2::new(20.0, 200.0));
    let start = Point::new(10.0 * 0.7_f64.cos(), 6.0 * 0.7_f64.sin());
    let target = Point::new(35.0, 10.0);
    let screen = |point| view.world_to_screen(item.world_point(point));
    let cursor = screen(start) + Vec2::new(2.0, -1.0);
    let mut state = MeasurementState::default();
    state.set_tool(Tool::Linear);
    let items = std::slice::from_ref(&item);
    let snap = state.hover_snap(items, view, cursor).unwrap();
    assert_eq!(snap.kind.label(), "Начало и конец кривой");
    assert!(distance(snap.point, start) < 1e-9);
    state.click(items, view, cursor);
    state.click(items, view, screen(target));
    state.click(items, view, screen(Point::new(20.0, 20.0)));
    assert!((state.completed[0].value() - distance(start, target)).abs() < 1e-9);
    item
      .appearance
      .layers
      .iter_mut()
      .find(|layer| layer.name == "Контур")
      .unwrap()
      .visible = false;
    assert!(state.hover_snap(&[item], view, cursor).is_none());
  }

  #[test]
  fn separate_ends_of_a_closed_spline_are_individual_angle_snaps() {
    use dxf::entities::{Entity, EntityType, Spline};
    let mut drawing = dxf::Drawing::new();
    drawing.header.version = dxf::enums::AcadVersion::R2000;
    drawing.add_entity(Entity::new(EntityType::Spline(Spline {
      flags: 1,
      degree_of_curve: 2,
      control_points: vec![
        dxf::Point::origin(),
        dxf::Point::new(0.0, 20.0, 0.0),
        dxf::Point::new(20.0, 10.0, 0.0),
      ],
      knot_values: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
      ..Default::default()
    })));
    let item = imported(drawing);
    let view = ViewTransform::new(4.0, Pos2::ZERO);
    let mut state = MeasurementState::default();
    state.set_tool(Tool::Angle);
    for (point, kind) in [
      (Point::default(), SnapKind::CurveStart),
      (Point::new(20.0, 10.0), SnapKind::CurveEnd),
    ] {
      let pointer = view.world_to_screen(item.world_point(point)) + Vec2::new(1.0, 1.0);
      let snap = state
        .hover_snap(std::slice::from_ref(&item), view, pointer)
        .unwrap();
      assert_eq!(snap.kind, kind);
      assert_eq!(snap.point, point);
    }
  }

  #[test]
  fn hidden_layers_do_not_offer_snaps_diameters_or_geometry_warnings() {
    let mut drawing = dxf::Drawing::new();
    drawing.add_entity(dxf::entities::Entity::new(
      dxf::entities::EntityType::Circle(dxf::entities::Circle {
        radius: 10.0,
        ..Default::default()
      }),
    ));
    drawing.add_entity(dxf::entities::Entity::new(dxf::entities::EntityType::Line(
      dxf::entities::Line::new(dxf::Point::origin(), dxf::Point::new(100.0, 0.0, 0.0)),
    )));
    let mut item = imported(drawing);
    let transform = ViewTransform::new(3.0, Pos2::ZERO);
    let cursor = transform.world_to_screen(Point::new(10.0, 0.0));
    assert!(pick_round(std::slice::from_ref(&item), transform, cursor, true).is_some());
    for layer in &mut item.appearance.layers {
      layer.visible = false;
    }
    assert!(pick_round(std::slice::from_ref(&item), transform, cursor, true).is_none());
    assert!(snap_point(std::slice::from_ref(&item), transform, cursor, None).is_none());
    let report = crate::diagnostics::analyze(&item);
    assert!(
      report
        .findings
        .iter()
        .all(|finding| finding.kind == crate::diagnostics::IssueKind::UnknownUnits)
    );
  }

  #[test]
  fn indexed_snapping_matches_full_search_after_move_scale_and_layer_changes() {
    use dxf::entities::{Arc as DxfArc, Circle, Entity, EntityType, Line};
    let mut drawing = dxf::Drawing::new();
    for i in 0..80 {
      let x = (i % 10) as f64 * 20.0;
      let y = (i / 10) as f64 * 20.0;
      drawing.add_entity(Entity::new(EntityType::Circle(Circle {
        center: dxf::Point::new(x, y, 0.0),
        radius: 5.0,
        ..Default::default()
      })));
      let mut line = Entity::new(EntityType::Line(Line::new(
        dxf::Point::new(x - 8.0, y + 7.0, 0.0),
        dxf::Point::new(x + 8.0, y + 7.0, 0.0),
      )));
      line.common.layer = "Lines".into();
      drawing.add_entity(line);
    }
    drawing.add_entity(Entity::new(EntityType::Arc(DxfArc {
      center: dxf::Point::new(400.0, 300.0, 0.0),
      radius: 100.0,
      start_angle: 0.0,
      end_angle: 20.0,
      ..Default::default()
    })));
    let mut indexed = imported(drawing);
    assert!(
      indexed
        .appearance
        .snap_index
        .matches(indexed.primitives.len())
    );
    for layer in &mut indexed.appearance.layers {
      if layer.name == "Lines" {
        layer.visible = false;
      }
    }
    for item_scale in [0.1, 1.0, 4.0] {
      indexed.scale = item_scale;
      indexed.offset = Point::new(500.0, -250.0);
      let mut exhaustive = indexed.clone();
      exhaustive.appearance.snap_index = Default::default();
      for view_scale in [0.1, 1.0, 10.0] {
        let view = ViewTransform::new(view_scale, Pos2::new(100.0, 300.0));
        for local in (0..150)
          .map(|i| Point::new((i % 15) as f64 * 14.0 - 8.0, (i / 15) as f64 * 16.0))
          .chain([Point::new(400.0, 300.0), Point::new(500.0, 300.0)])
        {
          let cursor = view.world_to_screen(indexed.world_point(local));
          let snap = |item: &DrawingItem| {
            snap_point_from(
              std::slice::from_ref(item),
              view,
              cursor,
              None,
              Some(Point::default()),
            )
            .map(|snap| (snap.kind, snap.point, snap.approximate))
          };
          assert_eq!(snap(&indexed), snap(&exhaustive));
          for diameter in [true, false] {
            let round = |item: &DrawingItem| {
              pick_round(std::slice::from_ref(item), view, cursor, diameter)
                .map(|pick| (pick.curve.center, pick.curve.radius))
            };
            assert_eq!(round(&indexed), round(&exhaustive));
          }
        }
      }
    }
  }

  #[test]
  fn aligned_dimension_reports_distance_between_source_points() {
    let dimension = Dimension::linear(
      0,
      Point::new(10.0, 20.0),
      Point::new(40.0, 60.0),
      Point::new(70.0, 80.0),
    );
    assert_eq!(dimension.value(), 50.0);
  }

  #[test]
  fn second_point_snaps_to_the_perpendicular_between_parallel_lines() {
    let mut drawing = dxf::Drawing::new();
    for y in [0.0, 40.0] {
      drawing.add_entity(dxf::entities::Entity::new(dxf::entities::EntityType::Line(
        dxf::entities::Line::new(dxf::Point::new(0.0, y, 0.0), dxf::Point::new(100.0, y, 0.0)),
      )));
    }
    let items = vec![imported(drawing)];
    let transform = ViewTransform::new(3.0, Pos2::ZERO);
    let mut state = MeasurementState::default();
    state.set_tool(Tool::Linear);
    state.click(
      &items,
      transform,
      transform.world_to_screen(Point::new(23.0, 0.0)),
    );
    let cursor = transform.world_to_screen(Point::new(24.5, 40.8));
    let snap = state.hover_snap(&items, transform, cursor).unwrap();
    assert_eq!(snap.kind.label(), "Перпендикуляр");
    assert_eq!(snap.point, Point::new(23.0, 40.0));
    state.click(&items, transform, cursor);
    state.click(
      &items,
      transform,
      transform.world_to_screen(Point::new(10.0, 20.0)),
    );
    assert_eq!(state.completed[0].value(), 40.0);
  }

  #[test]
  fn perpendicular_to_inclined_polyline_keeps_source_distance_after_move_and_scale() {
    let mut drawing = dxf::Drawing::new();
    drawing.header.version = dxf::enums::AcadVersion::R2000;
    for vertices in [[(6.0, -8.0), (86.0, 52.0)], [(0.0, 0.0), (80.0, 60.0)]] {
      drawing.add_entity(dxf::entities::Entity::new(
        dxf::entities::EntityType::LwPolyline(dxf::entities::LwPolyline {
          vertices: vertices
            .into_iter()
            .map(|(x, y)| dxf::LwPolylineVertex {
              x,
              y,
              ..Default::default()
            })
            .collect(),
          ..Default::default()
        }),
      ));
    }
    let mut item = imported(drawing);
    item.scale = 2.4;
    item.offset = Point::new(500.0, -300.0);
    let items = vec![item];
    let transform = ViewTransform::new(3.2, Pos2::new(100.0, 300.0));
    let screen = |point| transform.world_to_screen(items[0].world_point(point));
    let mut state = MeasurementState::default();
    state.set_tool(Tool::Linear);
    state.click(&items, transform, screen(Point::new(30.0, 10.0)));
    let cursor = screen(Point::new(24.0, 18.0)) + Vec2::new(3.0, 2.0);
    let snap = state.hover_snap(&items, transform, cursor).unwrap();
    assert_eq!(snap.kind, SnapKind::Perpendicular);
    assert!(distance(snap.point, Point::new(24.0, 18.0)) < 0.0001);
    state.click(&items, transform, cursor);
    state.click(&items, transform, screen(Point::new(20.0, 20.0)));
    assert!((state.completed[0].value() - 10.0).abs() < 0.0001);
  }

  #[test]
  fn perpendicular_does_not_snap_to_an_extension_of_the_segment() {
    let mut drawing = dxf::Drawing::new();
    drawing.add_entity(dxf::entities::Entity::new(dxf::entities::EntityType::Line(
      dxf::entities::Line::new(
        dxf::Point::new(-20.0, 0.0, 0.0),
        dxf::Point::new(-20.0, 10.0, 0.0),
      ),
    )));
    drawing.add_entity(dxf::entities::Entity::new(dxf::entities::EntityType::Line(
      dxf::entities::Line::new(
        dxf::Point::new(0.0, 40.0, 0.0),
        dxf::Point::new(100.0, 40.0, 0.0),
      ),
    )));
    let items = vec![imported(drawing)];
    let transform = ViewTransform::new(3.0, Pos2::ZERO);
    let mut state = MeasurementState::default();
    state.set_tool(Tool::Linear);
    state.click(
      &items,
      transform,
      transform.world_to_screen(Point::new(-20.0, 0.0)),
    );
    assert!(
      state
        .hover_snap(
          &items,
          transform,
          transform.world_to_screen(Point::new(-20.0, 40.0))
        )
        .is_none()
    );
    let endpoint = state
      .hover_snap(
        &items,
        transform,
        transform.world_to_screen(Point::new(0.0, 40.0)),
      )
      .unwrap();
    assert_eq!(endpoint.kind, SnapKind::Endpoint);
  }

  #[test]
  fn perpendicular_only_activates_for_second_point_within_screen_snap_radius() {
    let mut drawing = dxf::Drawing::new();
    for y in [0.0, 40.0] {
      drawing.add_entity(dxf::entities::Entity::new(dxf::entities::EntityType::Line(
        dxf::entities::Line::new(dxf::Point::new(0.0, y, 0.0), dxf::Point::new(100.0, y, 0.0)),
      )));
    }
    let items = vec![imported(drawing)];
    for scale in [1.0, 4.0, 20.0] {
      let transform = ViewTransform::new(scale, Pos2::ZERO);
      let mut state = MeasurementState::default();
      state.set_tool(Tool::Linear);
      let first = transform.world_to_screen(Point::new(23.0, 0.0));
      assert_eq!(
        state.hover_snap(&items, transform, first).unwrap().kind,
        SnapKind::Contour
      );
      state.click(&items, transform, first);
      let foot = transform.world_to_screen(Point::new(23.0, 40.0));
      assert_eq!(
        state
          .hover_snap(&items, transform, foot + Vec2::new(9.0, 0.0))
          .unwrap()
          .kind,
        SnapKind::Perpendicular
      );
      assert_eq!(
        state
          .hover_snap(&items, transform, foot + Vec2::new(11.0, 0.0))
          .unwrap()
          .kind,
        SnapKind::Contour
      );
    }
  }

  #[test]
  fn snapping_uses_source_endpoint_after_moving_and_scaling_detail() {
    let mut drawing = dxf::Drawing::new();
    drawing.add_entity(dxf::entities::Entity::new(dxf::entities::EntityType::Line(
      dxf::entities::Line::new(
        dxf::Point::new(10.0, 20.0, 0.0),
        dxf::Point::new(40.0, 60.0, 0.0),
      ),
    )));
    let mut item = imported(drawing);
    item.scale = 3.0;
    item.offset = Point::new(500.0, -200.0);
    let transform = ViewTransform::new(1.7, Pos2::ZERO);
    let cursor =
      transform.world_to_screen(item.world_point(Point::new(10.0, 20.0))) + Vec2::new(3.0, 2.0);
    let snap = snap_point(&[item], transform, cursor, None).unwrap();
    assert_eq!(snap.point, Point::new(10.0, 20.0));
    assert_eq!(snap.kind, SnapKind::Endpoint);
  }

  #[test]
  fn diameter_uses_exact_dxf_circle_with_reversed_normal() {
    let mut drawing = dxf::Drawing::new();
    drawing.add_entity(dxf::entities::Entity::new(
      dxf::entities::EntityType::Circle(dxf::entities::Circle {
        center: dxf::Point::new(40.0, 20.0, 0.0),
        radius: 2.5,
        normal: dxf::Vector::new(0.0, 0.0, -1.0),
        ..Default::default()
      }),
    ));
    let mut item = imported(drawing);
    item.scale = 3.0;
    let transform = ViewTransform::new(2.0, Pos2::ZERO);
    let cursor = transform.world_to_screen(item.world_point(Point::new(-42.5, 20.0)));
    let pick = pick_round(&[item], transform, cursor, true).unwrap();
    assert!(!pick.curve.approximate);
    assert_eq!(Dimension::round(pick, true, Point::default()).value(), 5.0);
  }

  #[test]
  fn empty_spline_does_not_change_the_previous_exact_circle() {
    let mut drawing = dxf::Drawing::new();
    drawing.header.version = dxf::enums::AcadVersion::R2000;
    drawing.add_entity(dxf::entities::Entity::new(
      dxf::entities::EntityType::Circle(dxf::entities::Circle {
        radius: 6.0,
        ..Default::default()
      }),
    ));
    drawing.add_entity(dxf::entities::Entity::new(
      dxf::entities::EntityType::Spline(Default::default()),
    ));
    let item = imported(drawing);
    let transform = ViewTransform::new(3.0, Pos2::ZERO);
    let pick = pick_round(
      &[item],
      transform,
      transform.world_to_screen(Point::new(6.0, 0.0)),
      true,
    )
    .unwrap();
    assert!(!pick.curve.approximate);
    assert_eq!(pick.curve.radius, 6.0);
  }

  #[test]
  fn radius_uses_exact_dxf_arc() {
    let mut drawing = dxf::Drawing::new();
    drawing.add_entity(dxf::entities::Entity::new(dxf::entities::EntityType::Arc(
      dxf::entities::Arc {
        center: dxf::Point::new(10.0, 20.0, 0.0),
        radius: 12.0,
        start_angle: 0.0,
        end_angle: 90.0,
        ..Default::default()
      },
    )));
    let item = imported(drawing);
    let transform = ViewTransform::new(3.0, Pos2::ZERO);
    let cursor = transform.world_to_screen(Point::new(22.0, 20.0));
    let pick = pick_round(&[item], transform, cursor, false).unwrap();
    assert!(!pick.curve.is_full());
    assert_eq!(
      Dimension::round(pick, false, Point::default()).value(),
      12.0
    );
  }

  #[test]
  fn radius_recognizes_polyline_bulge_as_exact_arc() {
    let mut drawing = dxf::Drawing::new();
    drawing.header.version = dxf::enums::AcadVersion::R2000;
    drawing.add_entity(dxf::entities::Entity::new(
      dxf::entities::EntityType::LwPolyline(dxf::entities::LwPolyline {
        vertices: vec![
          dxf::LwPolylineVertex {
            x: 0.0,
            y: 0.0,
            bulge: 1.0,
            ..Default::default()
          },
          dxf::LwPolylineVertex {
            x: 10.0,
            y: 0.0,
            ..Default::default()
          },
        ],
        ..Default::default()
      }),
    ));
    let item = imported(drawing);
    let transform = ViewTransform::new(3.0, Pos2::ZERO);
    let cursor = transform.world_to_screen(Point::new(5.0, -5.0));
    let pick = pick_round(&[item], transform, cursor, false).unwrap();
    assert_eq!(Dimension::round(pick, false, Point::default()).value(), 5.0);
  }

  #[test]
  fn linear_tool_snaps_to_circle_center() {
    let mut drawing = dxf::Drawing::new();
    drawing.add_entity(dxf::entities::Entity::new(
      dxf::entities::EntityType::Circle(dxf::entities::Circle {
        center: dxf::Point::new(10.0, 20.0, 0.0),
        radius: 20.0,
        ..Default::default()
      }),
    ));
    let item = imported(drawing);
    let transform = ViewTransform::new(2.0, Pos2::ZERO);
    let snap = snap_point(
      &[item],
      transform,
      transform.world_to_screen(Point::new(10.0, 20.0)),
      None,
    )
    .unwrap();
    assert_eq!(snap.point, Point::new(10.0, 20.0));
    assert_eq!(snap.kind, SnapKind::Center);
  }

  #[test]
  fn three_clicks_place_an_aligned_dimension_that_survives_visual_scaling() {
    let mut drawing = dxf::Drawing::new();
    drawing.add_entity(dxf::entities::Entity::new(dxf::entities::EntityType::Line(
      dxf::entities::Line::new(
        dxf::Point::new(10.0, 20.0, 0.0),
        dxf::Point::new(40.0, 60.0, 0.0),
      ),
    )));
    let mut items = vec![imported(drawing)];
    let transform = ViewTransform::new(2.0, Pos2::ZERO);
    let mut state = MeasurementState::default();
    state.set_tool(Tool::Linear);
    for point in [
      Point::new(10.0, 20.0),
      Point::new(40.0, 60.0),
      Point::new(70.0, 80.0),
    ] {
      state.click(&items, transform, transform.world_to_screen(point));
    }
    items[0].scale = 4.0;
    items[0].offset = Point::new(200.0, 100.0);
    assert_eq!(state.completed.len(), 1);
    assert_eq!(state.completed[0].value(), 50.0);
    assert_eq!(state.completed[0].label, Point::new(70.0, 80.0));
  }

  #[test]
  fn dimension_converts_explicit_dxf_inches_to_millimeters() {
    let mut drawing = dxf::Drawing::new();
    drawing.header.version = dxf::enums::AcadVersion::R2000;
    drawing.header.default_drawing_units = dxf::enums::Units::Inches;
    drawing.add_entity(dxf::entities::Entity::new(dxf::entities::EntityType::Line(
      dxf::entities::Line::new(
        dxf::Point::new(0.0, 0.0, 0.0),
        dxf::Point::new(2.0, 0.0, 0.0),
      ),
    )));
    let item = imported(drawing);
    let dimension = Dimension::linear(
      0,
      Point::default(),
      Point::new(2.0, 0.0),
      Point::new(0.0, 1.0),
    );
    assert_eq!(dimension.text(&item), "50,8 мм");
  }

  fn rational_spline_drawing(x_scale: f64) -> dxf::Drawing {
    let mut drawing = dxf::Drawing::new();
    drawing.header.version = dxf::enums::AcadVersion::R2000;
    drawing.add_entity(dxf::entities::Entity::new(
      dxf::entities::EntityType::Spline(dxf::entities::Spline {
        degree_of_curve: 2,
        control_points: [
          (10.0, 0.0),
          (10.0, 10.0),
          (0.0, 10.0),
          (-10.0, 10.0),
          (-10.0, 0.0),
          (-10.0, -10.0),
          (0.0, -10.0),
          (10.0, -10.0),
          (10.0, 0.0),
        ]
        .into_iter()
        .map(|(x, y)| dxf::Point::new(x * x_scale, y, 0.0))
        .collect(),
        weight_values: vec![
          1.0,
          std::f64::consts::FRAC_1_SQRT_2,
          1.0,
          std::f64::consts::FRAC_1_SQRT_2,
          1.0,
          std::f64::consts::FRAC_1_SQRT_2,
          1.0,
          std::f64::consts::FRAC_1_SQRT_2,
          1.0,
        ],
        knot_values: vec![0.0, 0.0, 0.0, 1.0, 1.0, 2.0, 2.0, 3.0, 3.0, 4.0, 4.0, 4.0],
        ..Default::default()
      }),
    ));
    drawing
  }

  #[test]
  fn circular_spline_hole_can_be_measured_with_approximation_mark() {
    let item = imported(rational_spline_drawing(1.0));
    let transform = ViewTransform::new(3.0, Pos2::ZERO);
    let pick = pick_round(
      &[item],
      transform,
      transform.world_to_screen(Point::new(10.0, 0.0)),
      true,
    )
    .unwrap();
    assert!(pick.curve.approximate);
    assert!((Dimension::round(pick, true, Point::default()).value() - 20.0).abs() < 0.000001);
  }

  #[test]
  fn slightly_oval_spline_does_not_receive_a_fabricated_diameter_or_radius() {
    let item = imported(rational_spline_drawing(1.0213363278));
    let transform = ViewTransform::new(3.0, Pos2::ZERO);
    let cursor = transform.world_to_screen(Point::new(10.213363278, 0.0));
    assert!(pick_round(std::slice::from_ref(&item), transform, cursor, true).is_none());
    assert!(pick_round(&[item], transform, cursor, false).is_none());
  }

  #[test]
  fn stretched_circle_is_not_reported_as_a_diameter() {
    let mut drawing = dxf::Drawing::new();
    drawing.add_block(dxf::Block {
      name: "hole".into(),
      entities: vec![dxf::entities::Entity::new(
        dxf::entities::EntityType::Circle(dxf::entities::Circle {
          radius: 10.0,
          ..Default::default()
        }),
      )],
      ..Default::default()
    });
    drawing.add_entity(dxf::entities::Entity::new(
      dxf::entities::EntityType::Insert(dxf::entities::Insert {
        name: "hole".into(),
        x_scale_factor: 2.0,
        ..Default::default()
      }),
    ));
    let item = imported(drawing);
    let transform = ViewTransform::new(3.0, Pos2::ZERO);
    assert!(
      pick_round(
        &[item],
        transform,
        transform.world_to_screen(Point::new(20.0, 0.0)),
        true
      )
      .is_none()
    );
  }

  #[test]
  fn two_clicks_place_diameter_and_undo_removes_only_the_measurement() {
    let mut drawing = dxf::Drawing::new();
    drawing.add_entity(dxf::entities::Entity::new(
      dxf::entities::EntityType::Circle(dxf::entities::Circle {
        radius: 6.0,
        ..Default::default()
      }),
    ));
    let items = vec![imported(drawing)];
    let transform = ViewTransform::new(3.0, Pos2::ZERO);
    let mut state = MeasurementState::default();
    state.set_tool(Tool::Diameter);
    state.click(
      &items,
      transform,
      transform.world_to_screen(Point::new(6.0, 0.0)),
    );
    state.click(
      &items,
      transform,
      transform.world_to_screen(Point::new(20.0, 20.0)),
    );
    assert_eq!(state.completed[0].value(), 12.0);
    state.undo();
    assert!(state.completed.is_empty());
    assert_eq!(items[0].primitives.len(), 1);
  }

  #[test]
  fn line_measurement_does_not_mix_independently_placed_files() {
    let mut drawing = dxf::Drawing::new();
    drawing.add_entity(dxf::entities::Entity::new(dxf::entities::EntityType::Line(
      dxf::entities::Line::new(dxf::Point::origin(), dxf::Point::new(100.0, 0.0, 0.0)),
    )));
    let item = imported(drawing);
    let mut second = item.clone();
    second.offset = Point::new(300.0, 0.0);
    let items = vec![item, second];
    let transform = ViewTransform::new(1.0, Pos2::ZERO);
    let mut state = MeasurementState::default();
    state.set_tool(Tool::Linear);
    state.click(
      &items,
      transform,
      transform.world_to_screen(Point::default()),
    );
    state.click(
      &items,
      transform,
      transform.world_to_screen(Point::new(300.0, 0.0)),
    );
    assert!(state.completed.is_empty());
    assert!(state.start_snap().is_some());
    state.cancel();
    assert!(state.start_snap().is_none());
  }
}

use eframe::egui;

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
  pub x: f64,
  pub y: f64,
}

impl Point {
  pub const fn new(x: f64, y: f64) -> Self {
    Self { x, y }
  }

  pub fn to_pos2(self) -> egui::Pos2 {
    egui::pos2(self.x as f32, self.y as f32)
  }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
  pub min: Point,
  pub max: Point,
}

impl Bounds {
  pub fn empty() -> Self {
    Self {
      min: Point::new(f64::INFINITY, f64::INFINITY),
      max: Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY),
    }
  }

  pub fn from_points(points: impl IntoIterator<Item = Point>) -> Option<Self> {
    let mut bounds = Self::empty();
    for point in points {
      bounds.include(point);
    }
    bounds.is_valid().then_some(bounds)
  }

  pub fn include(&mut self, point: Point) {
    if !point.x.is_finite() || !point.y.is_finite() {
      return;
    }
    self.min.x = self.min.x.min(point.x);
    self.min.y = self.min.y.min(point.y);
    self.max.x = self.max.x.max(point.x);
    self.max.y = self.max.y.max(point.y);
  }

  pub fn include_bounds(&mut self, other: Self) {
    self.include(other.min);
    self.include(other.max);
  }

  pub fn is_valid(self) -> bool {
    self.min.x.is_finite()
      && self.min.y.is_finite()
      && self.max.x.is_finite()
      && self.max.y.is_finite()
  }

  pub fn width(self) -> f64 {
    (self.max.x - self.min.x).max(0.0)
  }

  pub fn height(self) -> f64 {
    (self.max.y - self.min.y).max(0.0)
  }

  pub fn center(self) -> Point {
    Point::new(
      (self.min.x + self.max.x) * 0.5,
      (self.min.y + self.max.y) * 0.5,
    )
  }

  pub fn translated(self, offset: Point) -> Self {
    Self {
      min: Point::new(self.min.x + offset.x, self.min.y + offset.y),
      max: Point::new(self.max.x + offset.x, self.max.y + offset.y),
    }
  }

  pub fn corners(self) -> [Point; 4] {
    [
      self.min,
      Point::new(self.max.x, self.min.y),
      self.max,
      Point::new(self.min.x, self.max.y),
    ]
  }
}

#[derive(Clone, Copy, Debug)]
pub struct Rotation {
  radians: f64,
  sin: f64,
  cos: f64,
}

impl Default for Rotation {
  fn default() -> Self {
    Self {
      radians: 0.0,
      sin: 0.0,
      cos: 1.0,
    }
  }
}

impl Rotation {
  pub fn new(radians: f64) -> Self {
    if !radians.is_finite() {
      return Self::default();
    }
    let radians =
      (radians + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
    let (sin, cos) = radians.sin_cos();
    Self { radians, sin, cos }
  }

  pub fn radians(self) -> f64 {
    self.radians
  }

  pub fn apply(self, point: Point) -> Point {
    Point::new(
      self.cos * point.x - self.sin * point.y,
      self.sin * point.x + self.cos * point.y,
    )
  }

  fn inverse(self, point: Point) -> Point {
    Point::new(
      self.cos * point.x + self.sin * point.y,
      -self.sin * point.x + self.cos * point.y,
    )
  }
}

#[derive(Clone, Debug)]
pub enum MeasureCurve {
  Line { start: Point, end: Point },
  Round(RoundCurve),
  Polyline { points: Vec<Point>, closed: bool },
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoundCurve {
  pub center: Point,
  pub radius: f64,
  pub start: f64,
  pub sweep: f64,
  pub approximate: bool,
}

impl RoundCurve {
  pub fn is_full(self) -> bool {
    self.sweep.abs() >= std::f64::consts::TAU - 1.0e-7
  }

  pub fn point_at(self, angle: f64) -> Point {
    Point::new(
      self.center.x + self.radius * angle.cos(),
      self.center.y + self.radius * angle.sin(),
    )
  }

  pub fn contains_angle(self, angle: f64) -> bool {
    self.is_full()
      || ((angle - self.start) * self.sweep.signum()).rem_euclid(std::f64::consts::TAU)
        <= self.sweep.abs() + 1.0e-9
  }

  pub fn nearest(self, point: Point) -> Point {
    let angle = (point.y - self.center.y).atan2(point.x - self.center.x);
    if self.contains_angle(angle) {
      self.point_at(angle)
    } else {
      let a = self.point_at(self.start);
      let b = self.point_at(self.start + self.sweep);
      if (a.x - point.x).hypot(a.y - point.y) < (b.x - point.x).hypot(b.y - point.y) {
        a
      } else {
        b
      }
    }
  }
}

#[derive(Clone, Debug)]
pub enum Primitive {
  Path {
    points: Vec<Point>,
    closed: bool,
    curves: Vec<MeasureCurve>,
  },
  Point(Point),
}

impl Primitive {
  pub fn bounds(&self) -> Option<Bounds> {
    match self {
      Self::Path { points, .. } => Bounds::from_points(points.iter().copied()),
      Self::Point(point) => Bounds::from_points([*point]),
    }
  }
}

#[derive(Clone, Debug)]
pub struct DrawingItem {
  pub appearance: crate::cad_scene::Appearance,
  pub units: LengthUnit,
  pub path: std::path::PathBuf,
  pub name: String,
  pub primitives: Vec<Primitive>,
  pub bounds: Bounds,
  /// Перенос на общем холсте в миллиметрах.
  pub offset: Point,
  /// Ручной коэффициент изображения. Масштаб 100% соответствует единице.
  pub scale: f64,
  pub rotation: Rotation,
  pub unsupported_entities: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LengthUnit(i16);

impl LengthUnit {
  // Индекс равен коду $INSUNITS. Неизвестные единицы показываем один к одному.
  const FACTORS: [f64; 25] = [
    1.0,
    25.4,
    304.8,
    1_609_344.0,
    1.0,
    10.0,
    1000.0,
    1_000_000.0,
    0.0000254,
    0.0254,
    914.4,
    1.0e-7,
    1.0e-6,
    0.001,
    100.0,
    10_000.0,
    100_000.0,
    1.0e12,
    1.495978707e14,
    9.4607304725808e18,
    3.085677581491367e19,
    1_200_000.0 / 3937.0,
    100_000.0 / 3937.0,
    3_600_000.0 / 3937.0,
    6_336_000_000.0 / 3937.0,
  ];

  pub fn from_dxf_code(code: i16) -> Self {
    if (code as usize) < Self::FACTORS.len() {
      Self(code)
    } else {
      Self::default()
    }
  }

  pub fn dxf_code(self) -> i16 {
    self.0
  }

  pub fn factor(self) -> f64 {
    Self::FACTORS[self.0 as usize]
  }

  pub fn is_known(self) -> bool {
    self.dxf_code() != 0
  }

  pub fn label(self) -> &'static str {
    if self.is_known() { "мм" } else { "ед. DXF" }
  }
}

impl DrawingItem {
  /// Миллиметры холста на локальную единицу с учётом ручного увеличения.
  /// Для измерений исходной детали нужен только коэффициент её единиц.
  pub fn world_scale(&self) -> f64 {
    self.units.factor() * self.scale
  }

  pub fn set_units_keeping_center(&mut self, units: LengthUnit) {
    let center = self.bounds.center();
    let world = self.world_point(center);
    self.units = units;
    self.offset = Point::new(
      world.x - center.x * units.factor(),
      world.y - center.y * units.factor(),
    );
  }

  fn transformed_bounds(&self, bounds: Bounds) -> Bounds {
    Bounds::from_points(bounds.corners().map(|point| self.transformed_point(point)))
      .unwrap_or(bounds)
  }

  pub fn layout_bounds(&self) -> Bounds {
    // Поворачиваем видимую рамку вокруг прежней опоры модели. Старый перенос не участвует.
    self.transformed_bounds(self.canvas_bounds())
  }

  pub fn placed_bounds(&self) -> Bounds {
    self.transformed_bounds(self.bounds).translated(self.offset)
  }

  pub fn world_point(&self, point: Point) -> Point {
    let point = self.transformed_point(point);
    Point::new(point.x + self.offset.x, point.y + self.offset.y)
  }

  fn transformed_point(&self, point: Point) -> Point {
    let factor = self.units.factor();
    if self.scale == 1.0 && self.rotation.radians() == 0.0 {
      return Point::new(point.x * factor, point.y * factor);
    }
    let center = self.bounds.center();
    let scale = self.world_scale();
    // Синус и косинус сохраняются при изменении угла, а не вычисляются для каждой вершины.
    let rotated = self.rotation.apply(Point::new(
      (point.x - center.x) * scale,
      (point.y - center.y) * scale,
    ));
    Point::new(center.x * factor + rotated.x, center.y * factor + rotated.y)
  }

  pub fn local_point(&self, world: Point) -> Point {
    let factor = self.units.factor();
    let x = world.x - self.offset.x;
    let y = world.y - self.offset.y;
    if self.scale == 1.0 && self.rotation.radians() == 0.0 {
      return Point::new(x / factor, y / factor);
    }
    let center = self.bounds.center();
    let scale = self.world_scale();
    let unrotated = self
      .rotation
      .inverse(Point::new(x - center.x * factor, y - center.y * factor));
    Point::new(
      center.x + unrotated.x / scale,
      center.y + unrotated.y / scale,
    )
  }

  pub fn world_bounds(&self, bounds: Bounds) -> Bounds {
    Bounds::from_points(bounds.corners().map(|p| self.world_point(p))).unwrap_or(bounds)
  }

  pub fn set_scale_keeping_anchor(&mut self, scale: f64, local_anchor: Point, world_anchor: Point) {
    self.scale = scale;
    self.restore_anchor(local_anchor, world_anchor);
  }

  pub fn restore_anchor(&mut self, local_anchor: Point, world_anchor: Point) {
    let moved_anchor = self.world_point(local_anchor);
    self.offset.x += world_anchor.x - moved_anchor.x;
    self.offset.y += world_anchor.y - moved_anchor.y;
  }
}

#[derive(Clone, Copy, Debug)]
pub struct ViewTransform {
  pub scale: f32,
  /// Положение центра вида на экране.
  pub origin: egui::Pos2,
  /// Мировая точка в центре вида остаётся в двойной точности.
  pub center: Point,
}

impl ViewTransform {
  pub fn new(scale: f32, origin: egui::Pos2) -> Self {
    Self {
      scale,
      origin,
      center: Point::default(),
    }
  }

  pub fn centered(scale: f32, origin: egui::Pos2, center: Point) -> Self {
    Self {
      center,
      ..Self::new(scale, origin)
    }
  }

  pub fn local_scale(self, item: &DrawingItem) -> f64 {
    self.scale as f64 * item.world_scale()
  }

  pub fn world_to_screen(self, point: Point) -> egui::Pos2 {
    self.world_to_screen_f64(point).to_pos2()
  }

  pub fn world_to_screen_f64(self, point: Point) -> Point {
    Point::new(
      self.origin.x as f64 + (point.x - self.center.x) * self.scale as f64,
      self.origin.y as f64 - (point.y - self.center.y) * self.scale as f64,
    )
  }

  pub fn screen_to_world(self, point: egui::Pos2) -> Point {
    Point::new(
      self.center.x + (point.x as f64 - self.origin.x as f64) / self.scale as f64,
      self.center.y + (self.origin.y as f64 - point.y as f64) / self.scale as f64,
    )
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn bounds_ignore_non_finite_points() {
    let bounds = Bounds::from_points([
      Point::new(f64::NAN, 0.0),
      Point::new(-3.0, 4.0),
      Point::new(7.0, -2.0),
    ])
    .unwrap();

    assert_eq!(bounds.min, Point::new(-3.0, -2.0));
    assert_eq!(bounds.max, Point::new(7.0, 4.0));
  }

  #[test]
  fn item_can_be_moved_and_scaled_independently() {
    let mut item = DrawingItem {
      rotation: Default::default(),
      appearance: Default::default(),
      units: LengthUnit::default(),
      path: std::path::PathBuf::from("detail.dxf"),
      name: "detail".to_owned(),
      primitives: vec![],
      bounds: Bounds {
        min: Point::new(0.0, 0.0),
        max: Point::new(100.0, 50.0),
      },
      offset: Point::new(10.0, 20.0),
      scale: 2.0,
      unsupported_entities: 0,
    };

    assert_eq!(
      item.world_point(Point::new(0.0, 0.0)),
      Point::new(-40.0, -5.0)
    );
    item.offset = Point::new(30.0, 40.0);
    assert_eq!(
      item.world_point(Point::new(0.0, 0.0)),
      Point::new(-20.0, 15.0)
    );
  }
}

use std::collections::{HashMap, HashSet, VecDeque};

use crate::{
  geometry::{Bounds, DrawingItem, Point, Primitive},
  planar::{ContactKind, Contacts, Edge, EdgeShape, contacts, distance, drawing_edges_for},
  spatial::SpatialIndex,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum RegionElevation {
  #[default]
  SinglePlane,
  // Высота хранится в исходных единицах чертежа, как площадь и периметр.
  Level(f64),
  Projection,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegionMeasurement {
  pub elevation: RegionElevation,
  pub area: f64,
  pub perimeter: f64,
  pub holes: usize,
  pub approximate: bool,
  // Контуры и прорези нужны только при наведении до размещения подписи.
  #[serde(skip)]
  pub boundaries: Vec<Vec<Point>>,
  pub slit_count: usize,
  pub slit_length: f64,
  #[serde(skip)]
  pub slits: Vec<Vec<Point>>,
  pub contour_only: bool,
}

struct Boundary {
  edges: Vec<usize>,
  points: Vec<Point>,
  bounds: Bounds,
  area: f64,
  perimeter: f64,
  approximate: bool,
}

pub enum RegionHit {
  Ready(std::sync::Arc<RegionMeasurement>),
  Choose(ElevationChoices),
}

#[derive(Default)]
pub struct ElevationChoices {
  pub levels: Vec<f64>,
  pub varying: bool,
}

impl ElevationChoices {
  fn for_primitives(item: &DrawingItem, indices: impl IntoIterator<Item = usize>) -> Self {
    let tolerance = crate::elevation::TOLERANCE_MM / item.units.factor();
    let mut ranges = Vec::new();
    let mut result = Self::default();
    for i in indices {
      match height(item, i) {
        Some((min, max)) if max - min <= tolerance => ranges.push((min, max)),
        _ => result.varying = true,
      }
    }
    ranges.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    for (min, max) in ranges {
      if result
        .levels
        .last()
        .is_none_or(|start| max - start > tolerance)
      {
        result.levels.push(min);
      }
    }
    result
  }

  fn needs_choice(&self) -> bool {
    self.varying || self.levels.len() > 1
  }
}

fn height(item: &DrawingItem, primitive: usize) -> Option<(f64, f64)> {
  // Объекты записаны в порядке добавления геометрии. Надписи имеют пустые диапазоны.
  let objects = &item.appearance.elevations;
  let index = objects.partition_point(|o| o.primitives.end <= primitive);
  let Some(object) = objects
    .get(index)
    .filter(|o| o.primitives.contains(&primitive))
  else {
    return Some((0.0, 0.0));
  };
  let z = object.range?;
  Some((z.min, z.max))
}

fn on_level(item: &DrawingItem, primitive: usize, elevation: RegionElevation) -> bool {
  let RegionElevation::Level(level) = elevation else {
    return true;
  };
  let tolerance = crate::elevation::TOLERANCE_MM / item.units.factor();
  height(item, primitive).is_some_and(|(min, max)| min >= level && max - level <= tolerance)
}

struct Footprint {
  boundary: Boundary,
  edges: Vec<Edge>,
  coincident: Vec<usize>,
}

impl Footprint {
  fn relevant_primitives(&self, edges: &[Edge], tolerance: f64) -> Result<HashSet<usize>, String> {
    let mut relevant: HashSet<_> = self.edges.iter().map(|e| e.primitive).collect();
    let index = SpatialIndex::new(
      self.edges.len(),
      self
        .edges
        .iter()
        .enumerate()
        .map(|(i, edge)| (i, edge.shape.bounds())),
    );
    let mut comparisons = 0;
    for edge in edges {
      if relevant.contains(&edge.primitive) {
        continue;
      }
      let bounds = expanded(edge.shape.bounds(), tolerance);
      if !crate::spatial::intersects(bounds, self.boundary.bounds) {
        continue;
      }
      let (a, b) = edge.shape.ends();
      // Габариты не отличают выемку в детали от материала. Проверяем сами кривые.
      let nearby = index.query(bounds);
      comparisons += nearby.len() + 2 * self.boundary.points.len();
      if comparisons > 50_000_000 {
        return Err("Слишком сложная граница детали. Оставьте видимыми только нужные слои.".into());
      }
      if [a, b]
        .iter()
        .any(|p| contains_bounds(self.boundary.bounds, *p) && inside(&self.boundary.points, *p))
        || nearby.into_iter().any(|i| {
          let other = self.edges[i].shape;
          let (c, d) = other.ends();
          [a, b]
            .iter()
            .any(|p| distance(*p, c) <= tolerance || distance(*p, d) <= tolerance)
            || !crate::planar::pair_contacts(edge.shape, other, tolerance * 0.1).is_empty()
        })
      {
        relevant.insert(edge.primitive);
      }
    }
    Ok(relevant)
  }
}

fn expanded(bounds: Bounds, delta: f64) -> Bounds {
  Bounds {
    min: Point::new(bounds.min.x - delta, bounds.min.y - delta),
    max: Point::new(bounds.max.x + delta, bounds.max.y + delta),
  }
}

// None — промах. Ошибка означает, что под курсором есть геометрия, но выдавать размер опасно.
pub fn pick_region(
  item: &DrawingItem,
  point: Point,
  contour_only: bool,
  elevation: RegionElevation,
) -> Result<Option<RegionHit>, String> {
  if item.appearance.hidden || !contains_bounds(item.bounds, point) {
    return Ok(None);
  }
  let Some(footprint) = find_boundary(item, point, contour_only, elevation)? else {
    return Ok(None);
  };
  let tolerance = crate::elevation::TOLERANCE_MM / item.units.factor();
  let result = if contour_only {
    if elevation == RegionElevation::SinglePlane {
      let indices = footprint
        .edges
        .iter()
        .map(|e| e.primitive)
        .chain(footprint.coincident.iter().copied());
      let choices = ElevationChoices::for_primitives(item, indices);
      if choices.needs_choice() {
        return Ok(Some(RegionHit::Choose(choices)));
      }
    }
    finish_contour(item, footprint, elevation)?
  } else {
    if item.unsupported_entities > 0 {
      return Err(
        "Часть сущностей не показана. Достоверную площадь этого файла определить нельзя.".into(),
      );
    }
    let indices = nearby_primitives(item, expanded(footprint.boundary.bounds, tolerance));
    let mut edges = drawing_edges_for(
      item,
      indices
        .into_iter()
        .filter(|&i| on_level(item, i, elevation)),
    );
    if edges.limited {
      return Err("Слишком много участков для расчёта детали. Для элемента плана выберите «Отдельный контур» или оставьте только нужные слои.".into());
    }
    let relevant = footprint.relevant_primitives(&edges.values, tolerance)?;
    if elevation == RegionElevation::SinglePlane {
      let choices = ElevationChoices::for_primitives(item, relevant.iter().copied());
      if choices.needs_choice() {
        return Ok(Some(RegionHit::Choose(choices)));
      }
    }
    edges.values.retain(|e| relevant.contains(&e.primitive));
    finish_detail(item, point, edges, footprint.boundary.area, elevation)?
  };
  Ok(Some(RegionHit::Ready(std::sync::Arc::new(result))))
}

#[cfg(test)]
pub fn measure_region(item: &DrawingItem, point: Point) -> Result<RegionMeasurement, String> {
  measure_single_plane(item, point, false)
}

#[cfg(test)]
pub fn measure_contour(item: &DrawingItem, point: Point) -> Result<RegionMeasurement, String> {
  measure_single_plane(item, point, true)
}

#[cfg(test)]
fn measure_single_plane(
  item: &DrawingItem,
  point: Point,
  contour: bool,
) -> Result<RegionMeasurement, String> {
  match pick_region(item, point, contour, RegionElevation::SinglePlane)? {
    Some(RegionHit::Ready(result)) => Ok(std::sync::Arc::unwrap_or_clone(result)),
    Some(RegionHit::Choose(_)) => Err("Выберите уровень Z или общую проекцию.".into()),
    None => Err("Не найден замкнутый контур под курсором.".into()),
  }
}

fn finish_detail(
  item: &DrawingItem,
  point: Point,
  edges: crate::planar::Edges,
  outer_area: f64,
  elevation: RegionElevation,
) -> Result<RegionMeasurement, String> {
  let tolerance = crate::elevation::TOLERANCE_MM / item.units.factor();
  let graph = EndpointGraph::new(&edges.values, tolerance);
  let boundaries = boundaries(&edges.values, &graph)?;
  let root = boundaries.iter().enumerate()
    .filter(|(_, b)| contains_bounds(b.bounds, point) && inside(&b.points, point))
    .max_by(|(_, a), (_, b)| a.area.total_cmp(&b.area))
    .map(|(i, _)| i)
    .ok_or("Не найден замкнутый контур под курсором. Щёлкните внутри детали; проверьте разрывы и разветвления.")?;
  let outer = &boundaries[root];
  // Наложение внешних контуров не должно превращать оставшееся отверстие в деталь.
  if outer.area < outer_area * (1.0 - 1e-9) {
    return Err("Внешний контур неоднозначен. Проверьте наложения и касания.".into());
  }
  let selected: Vec<_> = boundaries
    .iter()
    .enumerate()
    .filter(|(i, b)| {
      *i == root || (bounds_inside(outer.bounds, b.bounds) && inside(&outer.points, b.points[0]))
    })
    .map(|(i, _)| i)
    .collect();
  let mut owner = vec![false; edges.values.len()];
  for index in &selected {
    for edge in &boundaries[*index].edges {
      owner[*edge] = true;
    }
  }
  let intersections = contacts(&edges.values, 0.001 / item.units.factor());
  if intersections.limited {
    return Err(
      "Проверка пересечений достигла защитного лимита. Сузьте набор видимых слоёв.".into(),
    );
  }
  if intersections
    .values
    .iter()
    .any(|c| owner[c.a] && owner[c.b])
  {
    return Err("Контуры детали пересекаются, касаются или накладываются. Однозначную площадь определить нельзя.".into());
  }
  let index = SpatialIndex::new(
    boundaries.len(),
    selected.iter().map(|i| (*i, boundaries[*i].bounds)),
  );
  let mut result = RegionMeasurement {
    elevation,
    area: 0.0,
    perimeter: 0.0,
    holes: 0,
    approximate: false,
    boundaries: Vec::new(),
    slit_count: 0,
    slit_length: 0.0,
    slits: Vec::new(),
    contour_only: false,
  };
  let mut comparisons = 0;
  for &i in &selected {
    let b = &boundaries[i];
    let p = b.points[0];
    let mut depth = 0;
    for parent in index.query(Bounds { min: p, max: p }) {
      comparisons += 1;
      if comparisons > 2_000_000 {
        return Err("Слишком сложная вложенность контуров. Оставьте только нужную деталь.".into());
      }
      if boundaries[parent].area > b.area && inside(&boundaries[parent].points, p) {
        depth += 1;
      }
    }
    result.area += if depth % 2 == 0 { b.area } else { -b.area };
    result.holes += usize::from(depth % 2 == 1);
    result.perimeter += b.perimeter;
    result.approximate |= b.approximate;
    result.boundaries.push(b.points.clone());
  }
  add_slits(
    &edges.values,
    &graph,
    &intersections,
    &selected.iter().map(|i| &boundaries[*i]).collect::<Vec<_>>(),
    &owner,
    tolerance,
    &mut result,
  )?;
  if result.area <= 0.0 || !result.area.is_finite() || !result.perimeter.is_finite() {
    return Err("Некорректная площадь или длина контура.".into());
  }
  Ok(result)
}

fn find_boundary(
  item: &DrawingItem,
  point: Point,
  contour_only: bool,
  elevation: RegionElevation,
) -> Result<Option<Footprint>, String> {
  let tolerance = crate::elevation::TOLERANCE_MM / item.units.factor();
  let mut search = BoundarySearch {
    point,
    tolerance,
    contour_only,
    best: None,
    gap_hit: false,
    work: 0,
  };
  let visible = |i| item.appearance.primitive_diagnostic(i) && on_level(item, i, elevation);
  let mut visited = HashSet::new();
  // Замкнутые DXF-объекты выбираются независимо от посторонних линий плана.
  for index in nearby_primitives(
    item,
    Bounds {
      min: point,
      max: point,
    },
  ) {
    if !visible(index) || !closed_primitive(&item.primitives[index], tolerance) {
      continue;
    }
    visited.insert(index);
    search.consider(item, &[index])?;
  }
  // Для детали ищем и внешнюю цепочку LINE/ARC, даже если попали внутрь отверстия.
  if search.best.is_none() || !contour_only {
    let active_path = |i: usize| {
      visible(i)
        && matches!(&item.primitives[i], Primitive::Path { curves, points, .. } if !curves.is_empty() && points.len() >= 2)
        && !closed_primitive(&item.primitives[i], tolerance)
    };
    let mut neighbors = NeighborSearch::default();
    // Один луч может пройти через разрыв. Проверяем сразу оба направления
    // наименее загруженной оси, затем обходим каждую связную цепочку один раз.
    let seeds = [
      Bounds {
        min: Point::new(item.bounds.min.x, point.y),
        max: Point::new(item.bounds.max.x, point.y),
      },
      Bounds {
        min: Point::new(point.x, item.bounds.min.y),
        max: Point::new(point.x, item.bounds.max.y),
      },
    ]
    .into_iter()
    .map(|bounds| {
      let mut paths = nearby_primitives(item, expanded(bounds, tolerance));
      paths.retain(|&i| active_path(i));
      paths
    })
    .min_by_key(Vec::len)
    .unwrap_or_default();
    for first in seeds {
      if visited.contains(&first) {
        continue;
      }
      if search.work > 100_000 {
        return Err("Слишком много соседних контуров. Для однозначного выбора оставьте видимыми только нужные слои.".into());
      }
      let mut component = Vec::new();
      let mut stack = vec![first];
      visited.insert(first);
      while let Some(index) = stack.pop() {
        component.push(index);
        if component.len() > 10_000 {
          return Err("Выбранная цепочка связана с большим количеством объектов. Оставьте видимыми только нужные слои.".into());
        }
        for endpoint in primitive_ends(&item.primitives[index]) {
          let candidates = neighbors.query(item, endpoint, tolerance, &active_path);
          // Считаем и повторные обращения к уже посещённым активным концам.
          search.work += candidates.len();
          if search.work > 200_000 {
            return Err("Слишком плотная геометрия для локального расчёта. Оставьте видимыми только нужные слои.".into());
          }
          for neighbor in candidates {
            if !visited.contains(&neighbor)
              && primitive_ends(&item.primitives[neighbor])
                .any(|p| distance(p, endpoint) <= tolerance)
            {
              visited.insert(neighbor);
              stack.push(neighbor);
            }
          }
        }
      }
      search.consider(item, &component)?;
    }
  }
  if search.best.is_none() && search.gap_hit {
    return Err("Возможен разрыв контура вокруг точки. Проверьте границу перед измерением.".into());
  }
  Ok(search.best)
}

fn finish_contour(
  item: &DrawingItem,
  footprint: Footprint,
  elevation: RegionElevation,
) -> Result<RegionMeasurement, String> {
  let boundary = footprint.boundary;
  let intersections = contacts(&footprint.edges, 0.001 / item.units.factor());
  if intersections.limited || !intersections.values.is_empty() {
    return Err(
      "Выбранный контур пересекает или дублирует сам себя; достоверную площадь определить нельзя."
        .into(),
    );
  }
  Ok(RegionMeasurement {
    elevation,
    area: boundary.area,
    perimeter: boundary.perimeter,
    approximate: boundary.approximate,
    boundaries: vec![boundary.points],
    holes: 0,
    slit_count: 0,
    slit_length: 0.0,
    slits: Vec::new(),
    contour_only: true,
  })
}

struct BoundarySearch {
  point: Point,
  tolerance: f64,
  contour_only: bool,
  best: Option<Footprint>,
  gap_hit: bool,
  work: usize,
}

impl BoundarySearch {
  fn consider(&mut self, item: &DrawingItem, indices: &[usize]) -> Result<(), String> {
    let edges = drawing_edges_for(item, indices.iter().copied());
    self.work += edges.values.len();
    if edges.limited || edges.values.len() > 20_000 || self.work > 200_000 {
      return Err(
        "Слишком сложный контур для локального расчёта. Оставьте видимыми только нужные слои."
          .into(),
      );
    }
    // Совпадающие в проекции цепочки могут по отдельности быть корректными контурами.
    let mut found_on_level = false;
    if indices.len() > 1 {
      let choices = ElevationChoices::for_primitives(item, indices.iter().copied());
      if choices.needs_choice() {
        let mut by_level = vec![Vec::new(); choices.levels.len()];
        for &edge in &edges.values {
          let Some((min, _)) = height(item, edge.primitive) else {
            continue;
          };
          let end = choices.levels.partition_point(|z| *z <= min);
          if end > 0
            && on_level(
              item,
              edge.primitive,
              RegionElevation::Level(choices.levels[end - 1]),
            )
          {
            by_level[end - 1].push(edge);
          }
        }
        for level in by_level {
          found_on_level |= self.consider_edges(&level, false)?;
        }
      }
    }
    self.consider_edges(&edges.values, !found_on_level)?;
    Ok(())
  }

  fn consider_edges(&mut self, edges: &[Edge], check_ambiguity: bool) -> Result<bool, String> {
    let graph = EndpointGraph::new(edges, self.tolerance);
    let mut found = false;
    for boundary in boundaries(edges, &graph)? {
      if !contains_bounds(boundary.bounds, self.point) || !inside(&boundary.points, self.point) {
        continue;
      }
      found = true;
      if let Some(best) = &mut self.best {
        let old = &best.boundary;
        if (old.area - boundary.area).abs() <= old.area * 1e-10
          && distance(old.bounds.min, boundary.bounds.min) <= self.tolerance
          && distance(old.bounds.max, boundary.bounds.max) <= self.tolerance
        {
          best
            .coincident
            .extend(boundary.edges.iter().map(|&i| edges[i].primitive));
          continue;
        }
        if (self.contour_only && old.area <= boundary.area)
          || (!self.contour_only && old.area >= boundary.area)
        {
          continue;
        }
      }
      self.best = Some(Footprint {
        edges: boundary.edges.iter().map(|&i| edges[i]).collect(),
        boundary,
        coincident: Vec::new(),
      });
    }
    if !found && check_ambiguity {
      match graph.unresolved_boundary(edges, self.point) {
        Some(UnresolvedBoundary::Ambiguous) => return Err("Под курсором есть замкнутый путь с наложением, пересечением или разветвлением. Однозначную площадь определить нельзя.".into()),
        Some(UnresolvedBoundary::Gap) => self.gap_hit = true,
        None => {}
      }
    }
    Ok(found)
  }
}

fn nearby_primitives(item: &DrawingItem, bounds: Bounds) -> Vec<usize> {
  if item.appearance.snap_index.matches(item.primitives.len()) {
    return item.appearance.snap_index.query(bounds);
  }
  item
    .primitives
    .iter()
    .enumerate()
    .filter_map(|(i, p)| {
      let b = p.bounds()?;
      (b.max.x >= bounds.min.x
        && b.min.x <= bounds.max.x
        && b.max.y >= bounds.min.y
        && b.min.y <= bounds.max.y)
        .then_some(i)
    })
    .collect()
}

#[derive(Default)]
struct NeighborSearch {
  discarded: usize,
  endpoints: Option<SpatialIndex>,
}

impl NeighborSearch {
  fn query(
    &mut self,
    item: &DrawingItem,
    endpoint: Point,
    tolerance: f64,
    active_path: &impl Fn(usize) -> bool,
  ) -> Vec<usize> {
    let bounds = crate::spatial::neighborhood(endpoint, tolerance);
    // Обычно достаточно готового индекса чертежа. Если приходится многократно
    // отбрасывать чужие габариты, один раз индексируем только активные концы.
    if self.discarded >= 50_000 || !item.appearance.snap_index.matches(item.primitives.len()) {
      let index = self.endpoints.get_or_insert_with(|| {
        let paths = (0..item.primitives.len()).filter(|&i| active_path(i));
        SpatialIndex::new(
          item.primitives.len(),
          paths.flat_map(|i| {
            primitive_ends(&item.primitives[i]).map(move |p| (i, Bounds { min: p, max: p }))
          }),
        )
      });
      let mut candidates = index.query(bounds);
      candidates.dedup();
      return candidates;
    }
    let mut candidates = nearby_primitives(item, bounds);
    let total = candidates.len();
    candidates.retain(|&i| {
      active_path(i) && primitive_ends(&item.primitives[i]).any(|p| contains_bounds(bounds, p))
    });
    self.discarded += total - candidates.len();
    candidates
  }
}

fn primitive_ends(primitive: &Primitive) -> impl Iterator<Item = Point> {
  match primitive {
    Primitive::Path { points, .. } if points.len() >= 2 => {
      Some([points[0], points[points.len() - 1]])
    }
    _ => None,
  }
  .into_iter()
  .flatten()
}

fn closed_primitive(primitive: &Primitive, tolerance: f64) -> bool {
  match primitive {
    Primitive::Path { closed, points, .. } if points.len() >= 3 => {
      *closed || distance(points[0], points[points.len() - 1]) <= tolerance
    }
    _ => false,
  }
}

enum UnresolvedBoundary {
  Ambiguous,
  Gap,
}

struct EndpointGraph {
  positions: Vec<Point>,
  nodes: Vec<[usize; 2]>,
  adjacent: Vec<Vec<usize>>,
}

impl EndpointGraph {
  fn new(edges: &[Edge], tolerance: f64) -> Self {
    let mut positions: Vec<Point> = Vec::new();
    let mut samples = Vec::new();
    let mut buckets: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    let mut nodes = Vec::new();
    for edge in edges {
      let (a, b) = edge.shape.ends();
      let mut pair = [0; 2];
      for (side, p) in [a, b].into_iter().enumerate() {
        let key = (
          (p.x / tolerance).floor().clamp(-9e18, 9e18) as i64,
          (p.y / tolerance).floor().clamp(-9e18, 9e18) as i64,
        );
        let found = (-1..=1)
          .flat_map(|x| (-1..=1).map(move |y| (key.0 + x, key.1 + y)))
          .filter_map(|k| buckets.get(&k))
          .flatten()
          .find(|i| {
            // Точки разбиения дуги не являются исходными концами. При смене
            // единиц соседние хорды могут оказаться короче допуска стыка.
            if samples[**i] || edge.interior_sample[side] {
              positions[**i] == p
            } else {
              distance(positions[**i], p) <= tolerance
            }
          })
          .copied();
        pair[side] = found.unwrap_or_else(|| {
          let i = positions.len();
          positions.push(p);
          samples.push(edge.interior_sample[side]);
          buckets.entry(key).or_default().push(i);
          i
        });
      }
      nodes.push(pair);
    }
    let mut adjacent = vec![Vec::new(); positions.len()];
    for (edge, pair) in nodes.iter().enumerate() {
      for node in pair {
        adjacent[*node].push(edge);
      }
    }
    Self {
      positions,
      nodes,
      adjacent,
    }
  }

  fn unresolved_boundary(&self, edges: &[Edge], point: Point) -> Option<UnresolvedBoundary> {
    // Два пути к одной вершине с разной чётностью пересечений луча образуют
    // замкнутый обход вокруг курсора. Это попадание даже при раздвоении границы.
    let crossings: Vec<_> = edges
      .iter()
      .enumerate()
      .map(|(i, edge)| {
        let [a, b] = self.nodes[i];
        let mut previous = self.positions[a];
        let mut odd = false;
        for next in edge.shape.points().into_iter().chain([self.positions[b]]) {
          odd ^= ray_crosses(previous, next, point);
          previous = next;
        }
        odd
      })
      .collect();
    let mut parity = vec![None; self.positions.len()];
    let mut hit = None;
    for start in 0..self.positions.len() {
      if parity[start].is_some() {
        continue;
      }
      parity[start] = Some(false);
      let mut stack = vec![start];
      let mut ends = Vec::new();
      let mut simple = true;
      let mut length = 0.0;
      while let Some(node) = stack.pop() {
        match self.adjacent[node].len() {
          1 => ends.push(node),
          2 => {}
          _ => simple = false,
        }
        for &edge in &self.adjacent[node] {
          let [a, b] = self.nodes[edge];
          let next = if a == node { b } else { a };
          let value = parity[node].unwrap() ^ crossings[edge];
          if let Some(old) = parity[next] {
            if old != value {
              return Some(UnresolvedBoundary::Ambiguous);
            }
          } else {
            length += edges[edge].shape.length();
            parity[next] = Some(value);
            stack.push(next);
          }
        }
      }
      // Зазор до 1 % длины цепочки учитываем исключительно для отказа при выборе.
      // Сравнение чётности на концах не добавляет ребро и не меняет допуск стыка.
      if simple
        && let [a, b] = ends[..]
        && distance(self.positions[a], self.positions[b]) <= length * 0.01
        && (parity[a] != parity[b]) != ray_crosses(self.positions[a], self.positions[b], point)
      {
        hit = Some(UnresolvedBoundary::Gap);
      }
    }
    hit
  }

  fn closed_core(&self) -> Vec<bool> {
    // Отделяем тупиковые прорези от границ; исходные участки сохраняются для длины реза.
    let mut active = vec![true; self.nodes.len()];
    let mut degree: Vec<_> = self.adjacent.iter().map(Vec::len).collect();
    let mut queue: VecDeque<_> = (0..degree.len()).filter(|i| degree[*i] < 2).collect();
    while let Some(node) = queue.pop_front() {
      for &edge in &self.adjacent[node] {
        if !active[edge] {
          continue;
        }
        active[edge] = false;
        for endpoint in self.nodes[edge] {
          degree[endpoint] -= 1;
          if degree[endpoint] == 1 {
            queue.push_back(endpoint);
          }
        }
      }
    }
    active
  }
}

fn boundaries(edges: &[Edge], graph: &EndpointGraph) -> Result<Vec<Boundary>, String> {
  let nodes = &graph.nodes;
  let active = graph.closed_core();
  let adjacent: Vec<Vec<usize>> = graph
    .adjacent
    .iter()
    .map(|neighbors| neighbors.iter().copied().filter(|i| active[*i]).collect())
    .collect();
  let mut visited = vec![false; edges.len()];
  let mut result = Vec::new();
  let mut total_points = 0;
  for first in 0..edges.len() {
    if visited[first] || !active[first] {
      continue;
    }
    let start = nodes[first][0];
    let mut node = start;
    let mut current = first;
    let mut indices = Vec::new();
    let mut ordered = Vec::new();
    let mut curved_area = 0.0;
    let mut perimeter = 0.0;
    loop {
      if visited[current] || adjacent[node].len() != 2 {
        break;
      }
      visited[current] = true;
      indices.push(current);
      let forward = nodes[current][0] == node;
      let edge = edges[current];
      curved_area += if forward {
        edge.area_correction
      } else {
        -edge.area_correction
      };
      perimeter += edge.length;
      ordered.push(if forward {
        edges[current].shape
      } else {
        edges[current].shape.reversed()
      });
      node = nodes[current][usize::from(forward)];
      if node == start {
        if adjacent[node].len() != 2 {
          break;
        }
        let origin = ordered[0].ends().0;
        let mut area = curved_area;
        let mut points = Vec::new();
        let mut approximate = indices.iter().any(|i| edges[*i].approximate);
        for (i, shape) in ordered.iter().enumerate() {
          area += shape.area_integral(origin);
          let sampled = shape.points();
          total_points += sampled.len();
          if total_points > 2_000_000 {
            return Err("Слишком много криволинейных границ для расчёта площади. Оставьте видимыми только нужную деталь.".into());
          }
          points.extend(sampled.into_iter().skip(usize::from(i > 0)));
          let end = shape.ends().1;
          let next = ordered[(i + 1) % ordered.len()].ends().0;
          let gap = distance(end, next);
          if gap > 1e-9 {
            let bridge = EdgeShape::Line(end, next);
            area += bridge.area_integral(origin);
            perimeter += gap;
            approximate = true;
          }
        }
        if let Some(bounds) = Bounds::from_points(points.iter().copied())
          && area.abs() > 1e-18
        {
          result.push(Boundary {
            edges: indices,
            points,
            bounds,
            area: area.abs(),
            perimeter,
            approximate,
          });
        }
        break;
      }
      if adjacent[node].len() != 2 {
        break;
      }
      current = *adjacent[node].iter().find(|e| **e != current).unwrap();
    }
  }
  Ok(result)
}

fn add_slits(
  edges: &[Edge],
  graph: &EndpointGraph,
  contacts: &Contacts,
  contours: &[&Boundary],
  owner: &[bool],
  tolerance: f64,
  result: &mut RegionMeasurement,
) -> Result<(), String> {
  let error = "Внутри детали есть незамкнутый или неоднозначный контур. Прорезь должна одним концом примыкать к границе, а другим заканчиваться в материале, без пересечений и разветвлений.";
  let outer = contours
    .iter()
    .max_by(|a, b| a.area.total_cmp(&b.area))
    .unwrap();
  let mut edge_contacts = vec![Vec::new(); edges.len()];
  for (index, contact) in contacts.values.iter().enumerate() {
    edge_contacts[contact.a].push(index);
    edge_contacts[contact.b].push(index);
  }
  let mut visited = owner.to_vec();
  let mut visited_nodes = vec![false; graph.positions.len()];
  let open_degree: Vec<_> = graph
    .adjacent
    .iter()
    .map(|neighbors| neighbors.iter().filter(|i| !owner[**i]).count())
    .collect();
  let contour_index = SpatialIndex::new(
    contours.len(),
    contours.iter().enumerate().map(|(i, b)| (i, b.bounds)),
  );
  let mut sample_count = 0;
  let mut comparisons = 0;
  for first in 0..edges.len() {
    if visited[first] {
      continue;
    }
    let mut component = Vec::new();
    let mut stack = vec![first];
    visited[first] = true;
    while let Some(edge) = stack.pop() {
      component.push(edge);
      for node in graph.nodes[edge] {
        if visited_nodes[node] {
          continue;
        }
        visited_nodes[node] = true;
        for &neighbor in &graph.adjacent[node] {
          if !visited[neighbor] {
            visited[neighbor] = true;
            stack.push(neighbor);
          }
        }
      }
    }
    let relevant = component.iter().any(|i| {
      let (a, b) = edges[*i].shape.ends();
      (contains_bounds(outer.bounds, a) && inside(&outer.points, a))
        || (contains_bounds(outer.bounds, b) && inside(&outer.points, b))
        || graph.nodes[*i]
          .iter()
          .any(|n| graph.adjacent[*n].iter().any(|e| owner[*e]))
        || edge_contacts[*i].iter().any(|c| {
          let c = &contacts.values[*c];
          owner[c.a] || owner[c.b]
        })
    });
    if !relevant {
      continue;
    }
    let mut nodes: Vec<_> = component.iter().flat_map(|i| graph.nodes[*i]).collect();
    nodes.sort_unstable();
    nodes.dedup();
    let mut ends = Vec::new();
    for &node in &nodes {
      let degree = open_degree[node];
      if degree == 1 {
        ends.push(node);
      }
      if degree > 2 {
        return Err(error.into());
      }
    }
    if ends.len() != 2 {
      return Err(error.into());
    }
    let mut attachments = Vec::new();
    for &node in &nodes {
      if graph.adjacent[node].iter().any(|i| owner[*i]) {
        if !ends.contains(&node) {
          return Err(error.into());
        }
        attachments.push(node);
      }
    }
    for &edge in &component {
      for &index in &edge_contacts[edge] {
        let contact = &contacts.values[index];
        let other = if contact.a == edge {
          contact.b
        } else {
          contact.a
        };
        let ContactKind::Crossing(point) = contact.kind else {
          return Err(error.into());
        };
        if !owner[other] {
          return Err(error.into());
        }
        let Some(&node) = ends
          .iter()
          .find(|n| distance(graph.positions[**n], point) <= tolerance)
        else {
          return Err(error.into());
        };
        attachments.push(node);
      }
    }
    attachments.sort_unstable();
    attachments.dedup();
    if attachments.len() != 1 {
      return Err(error.into());
    }
    for edge in component {
      let shape = edges[edge].shape;
      let points = shape.points();
      sample_count += points.len();
      if sample_count > 2_000_000 {
        return Err("Слишком много точек прорезей. Оставьте видимой только нужную деталь.".into());
      }
      // Прорезь лежит в материале, а не в отверстии или снаружи. Ширина реза в DXF не задана.
      for pair in points.windows(2) {
        let midpoint = Point::new((pair[0].x + pair[1].x) * 0.5, (pair[0].y + pair[1].y) * 0.5);
        let mut depth = 0;
        for index in contour_index.query(Bounds {
          min: midpoint,
          max: midpoint,
        }) {
          comparisons += contours[index].points.len();
          if comparisons > 20_000_000 {
            return Err("Проверка расположения прорезей достигла защитного лимита. Оставьте только нужную деталь.".into());
          }
          depth += usize::from(inside(&contours[index].points, midpoint));
        }
        if depth % 2 == 0 {
          return Err(error.into());
        }
      }
      result.slit_length += edges[edge].length;
      result.perimeter += edges[edge].length;
      result.approximate |= edges[edge].approximate;
      let (a, b) = shape.ends();
      for (side, p) in [a, b].into_iter().enumerate() {
        result.approximate |= distance(p, graph.positions[graph.nodes[edge][side]]) > 1e-9;
      }
      result.slits.push(points);
    }
    result.slit_count += 1;
  }
  Ok(())
}

fn contains_bounds(b: Bounds, p: Point) -> bool {
  p.x >= b.min.x && p.x <= b.max.x && p.y >= b.min.y && p.y <= b.max.y
}
fn bounds_inside(a: Bounds, b: Bounds) -> bool {
  contains_bounds(a, b.min) && contains_bounds(a, b.max)
}

fn ray_crosses(a: Point, b: Point, p: Point) -> bool {
  (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x
}

fn inside(points: &[Point], p: Point) -> bool {
  let mut inside = false;
  if points.is_empty() {
    return false;
  }
  let mut a = points[points.len() - 1];
  for &b in points {
    inside ^= ray_crosses(a, b, p);
    a = b;
  }
  inside
}

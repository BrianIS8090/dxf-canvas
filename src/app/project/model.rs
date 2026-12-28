use std::{collections::HashSet, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::{
  app::{
    DxfCanvasApp, MAX_ITEM_SCALE, MAX_ZOOM, MIN_ITEM_SCALE, MIN_ZOOM, history::FileMask,
    space_dimensions::InactiveDimensions,
  },
  diagnostics::{CheckOptions, CheckProfile},
  geometry::{Bounds, DrawingItem, LengthUnit, Point, Rotation},
  loading::is_supported_drawing,
  measurement::{Dimension, DimensionKind},
  region::RegionElevation,
  source_stamp::SourceStamp,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Workspace {
  pub files: Vec<Drawing>,
  center: Point,
  zoom: f32,
  label_size: f32,
  selection: Option<usize>,
  layer_owner: Option<usize>,
  isolation: Option<FileMask>,
  contour_only: bool,
  show_source_geometry: bool,
  show_curve_seams: bool,
  check_enabled: bool,
  check_plan: bool,
  check_file: Option<usize>,
  check_area: Option<[Point; 2]>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Drawing {
  pub path: PathBuf,
  pub source: SourceStamp,
  name: String,
  source_units: i16,
  units: i16,
  offset: Point,
  scale: f64,
  rotation: f64,
  hidden: bool,
  spaces: Vec<Space>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Space {
  name: String,
  model: bool,
  active: bool,
  layers: Vec<(String, bool)>,
  isolation: Option<Vec<bool>>,
  measurements: Vec<Measurement>,
}

// Владелец задаётся вложенностью «файл → вкладка», а не номером в старом массиве.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Measurement {
  order: usize,
  label: Point,
  approximate: bool,
  kind: DimensionKind,
}

impl Measurement {
  fn capture((order, dimension): (usize, &Dimension)) -> Self {
    Self {
      order,
      label: dimension.label,
      approximate: dimension.approximate,
      kind: dimension.kind.clone(),
    }
  }

  fn valid(&self) -> bool {
    if !point_ok(self.label) {
      return false;
    }
    match &self.kind {
      DimensionKind::Linear { start, end } => point_ok(*start) && point_ok(*end) && start != end,
      DimensionKind::Angle {
        first,
        vertex,
        last,
      } => [*first, *vertex, *last].into_iter().all(point_ok) && first != vertex && vertex != last,
      DimensionKind::Round { curve, .. } => {
        point_ok(curve.center)
          && curve.radius > 0.0
          && number_ok(curve.radius)
          && curve.start.is_finite()
          && curve.sweep.is_finite()
          && curve.sweep != 0.0
      }
      DimensionKind::Region(region) => {
        region.area.is_finite()
          && region.area > 0.0
          && region.perimeter.is_finite()
          && region.perimeter > 0.0
          && region.slit_length.is_finite()
          && region.slit_length >= 0.0
          && !matches!(region.elevation, RegionElevation::Level(z) if !z.is_finite())
      }
    }
  }
}

fn number_ok(value: f64) -> bool {
  // Даже при предельном приближении координата должна помещаться в экранное число.
  (value * MAX_ZOOM as f64).abs() < f32::MAX as f64
}

fn point_ok(point: Point) -> bool {
  number_ok(point.x) && number_ok(point.y)
}

impl Workspace {
  pub fn capture(app: &DxfCanvasApp) -> Result<Self, String> {
    let mut active: Vec<Vec<Measurement>> = (0..app.items.len()).map(|_| Vec::new()).collect();
    for (order, dimension) in app.measurements.completed.iter().enumerate() {
      active
        .get_mut(dimension.item)
        .ok_or("Не найден чертёж для размера")?
        .push(Measurement::capture((order, dimension)));
    }
    let mut files = Vec::new();
    for (index, item) in app.items.iter().enumerate() {
      let tabs = &item.appearance.spaces;
      let mut spaces = Vec::new();
      for (space, info) in tabs
        .items
        .iter()
        .enumerate()
        .filter(|(_, info)| info.available)
      {
        let appearance = item
          .space_appearance(space)
          .ok_or("Нет данных для вкладки")?;
        spaces.push(Space {
          name: info.name.clone(),
          model: info.is_model,
          active: space == tabs.active,
          layers: appearance
            .layers
            .iter()
            .map(|layer| (layer.name.clone(), layer.visible))
            .collect(),
          isolation: appearance.layer_isolation.clone(),
          measurements: if space == tabs.active {
            std::mem::take(&mut active[index])
          } else {
            app
              .dimensions_for_space(index, space)
              .enumerate()
              .map(Measurement::capture)
              .collect()
          },
        });
      }
      files.push(Drawing {
        path: std::path::absolute(&item.path).map_err(|error| error.to_string())?,
        source: tabs
          .source
          .ok_or_else(|| format!("Нет сведений об исходнике {}", item.path.display()))?,
        name: item.name.clone(),
        source_units: tabs.source_units.dxf_code(),
        units: item.units.dxf_code(),
        offset: item.offset,
        scale: item.scale,
        rotation: item.rotation.radians(),
        hidden: item.appearance.hidden,
        spaces,
      });
    }
    // Не заменяем рабочий проект неполным набором при потере связи размера с вкладкой.
    let stored: usize = files
      .iter()
      .flat_map(|file| &file.spaces)
      .map(|tab| tab.measurements.len())
      .sum();
    let inactive: usize = app.inactive_dimensions.values().map(Vec::len).sum();
    if stored != app.measurements.completed.len() + inactive {
      return Err("Не удалось сопоставить все размеры с вкладками чертежей.".into());
    }
    let options = app.diagnostics.options;
    let workspace = Self {
      files,
      center: app.view_center,
      zoom: app.zoom,
      label_size: app.label_font_size,
      selection: app.selected_item,
      layer_owner: app.workspace.layer_owner,
      isolation: app.isolation.clone(),
      contour_only: app.measurements.contour_only,
      show_source_geometry: app.workspace.show_source_geometry,
      show_curve_seams: app.workspace.show_curve_seams,
      check_enabled: app.diagnostics.enabled,
      check_plan: options.profile == CheckProfile::Plan,
      check_file: options.file,
      check_area: options.area.map(|area| [area.min, area.max]),
    };
    workspace.validate()?;
    Ok(workspace)
  }

  pub fn validate(&self) -> Result<(), String> {
    if self.files.is_empty() {
      return Err("В проекте нет чертежей.".into());
    }
    let invalid = |index: Option<usize>| index.is_some_and(|i| i >= self.files.len());
    if invalid(self.selection)
      || invalid(self.layer_owner)
      || invalid(self.check_file)
      || self.isolation.as_ref().is_some_and(|mask| {
        mask.hidden.len() > self.files.len() || invalid(mask.selected) || invalid(mask.layer_owner)
      })
    {
      return Err("В проекте указана неверная ссылка на чертёж.".into());
    }
    if !point_ok(self.center)
      || !(MIN_ZOOM..=MAX_ZOOM).contains(&self.zoom)
      || !(8.0..=36.0).contains(&self.label_size)
      || self
        .check_area
        .is_some_and(|[a, b]| !point_ok(a) || !point_ok(b) || a.x > b.x || a.y > b.y)
    {
      return Err("Некорректные параметры вида или области проверки.".into());
    }
    let mut paths = HashSet::new();
    let mut orders = HashSet::new();
    for drawing in &self.files {
      let path = &drawing.path;
      if !path.is_absolute() || !is_supported_drawing(path) || drawing.name.trim().is_empty() {
        return Err(format!(
          "Нужна полная ссылка на DXF или DWG. {}",
          path.display()
        ));
      }
      let key = std::path::absolute(path).map_err(|error| error.to_string())?;
      #[cfg(windows)]
      let key = key.to_string_lossy().to_lowercase();
      if !paths.insert(key) {
        return Err(format!("Чертёж указан дважды. {}", path.display()));
      }
      if !point_ok(drawing.offset)
        || !(MIN_ITEM_SCALE..=MAX_ITEM_SCALE).contains(&drawing.scale)
        || drawing.rotation.abs() > std::f64::consts::PI
        || !drawing.rotation.is_finite()
        || [drawing.source_units, drawing.units]
          .into_iter()
          .any(|code| LengthUnit::from_dxf_code(code).dxf_code() != code)
      {
        return Err(format!(
          "Неверные единицы или положение чертежа. {}",
          path.display()
        ));
      }
      let mut names = HashSet::new();
      if drawing.spaces.iter().filter(|tab| tab.active).count() != 1 {
        return Err("В проекте неверно указана активная вкладка.".into());
      }
      for tab in &drawing.spaces {
        if !names.insert((&tab.name, tab.model))
          || tab
            .isolation
            .as_ref()
            .is_some_and(|mask| mask.len() != tab.layers.len())
        {
          return Err(format!("Неверные данные вкладки «{}».", tab.name));
        }
        for measurement in &tab.measurements {
          if !measurement.valid() || (tab.active && !orders.insert(measurement.order)) {
            return Err(format!("Недопустимый размер на вкладке «{}».", tab.name));
          }
        }
      }
    }
    if orders.iter().any(|&i| i >= orders.len()) {
      return Err("Нарушен порядок размеров.".into());
    }
    Ok(())
  }
}

// Набор целиком готовится в рабочем потоке. Старая сцена до успешного завершения не меняется.
#[derive(Default)]
pub(super) struct Scene {
  items: Vec<DrawingItem>,
  active: Vec<(usize, Dimension)>,
  inactive: InactiveDimensions,
}

impl Scene {
  pub fn add(&mut self, file: &mut Drawing, mut item: DrawingItem) -> Result<(), String> {
    if file.path != item.path
      || item.appearance.spaces.source != Some(file.source)
      || item.appearance.spaces.source_units.dxf_code() != file.source_units
    {
      return Err("Изменился исходный чертёж. Размеры не перенесены.".into());
    }
    let tabs = &item.appearance.spaces;
    if tabs.items.iter().filter(|tab| tab.available).count() != file.spaces.len() {
      return Err("Изменился набор доступных вкладок.".into());
    }
    let index = self.items.len();
    let mut active = None;
    for tab in &mut file.spaces {
      let space = item
        .appearance
        .spaces
        .items
        .iter()
        .position(|info| info.available && info.name == tab.name && info.is_model == tab.model)
        .ok_or_else(|| format!("Нет вкладки «{}».", tab.name))?;
      let appearance = item.space_appearance(space).ok_or("Нет данных вкладки")?;
      if !appearance
        .layers
        .iter()
        .map(|l| &l.name)
        .eq(tab.layers.iter().map(|(name, _)| name))
      {
        return Err(format!("Изменились слои вкладки «{}».", tab.name));
      }
      let visible = tab
        .layers
        .iter()
        .map(|(_, visible)| *visible)
        .collect::<Vec<_>>();
      item.set_space_layers(space, &visible, tab.isolation.take())?;
      if tab.active {
        active = Some(space);
      }
      for measurement in tab.measurements.drain(..) {
        let dimension = Dimension {
          item: index,
          label: measurement.label,
          kind: measurement.kind,
          approximate: measurement.approximate,
        };
        if tab.active {
          self.active.push((measurement.order, dimension));
        } else {
          self
            .inactive
            .entry((index, space))
            .or_default()
            .push(dimension);
        }
      }
    }
    crate::cad_scene::select_space(&mut item, active.ok_or("Нет активной вкладки")?)?;
    item.name = std::mem::take(&mut file.name);
    item.units = LengthUnit::from_dxf_code(file.units);
    item.offset = file.offset;
    item.scale = file.scale;
    item.rotation = Rotation::new(file.rotation);
    item.appearance.hidden = file.hidden;
    if !item.placed_bounds().corners().into_iter().all(point_ok) {
      return Err("Неверные координаты чертежа после преобразования.".into());
    }
    self.items.push(item);
    Ok(())
  }

  pub fn activate(mut self, workspace: Workspace, app: &mut DxfCanvasApp) {
    self.active.sort_unstable_by_key(|(order, _)| *order);
    app.items = self.items;
    app.history = Default::default();
    app.measurements = Default::default();
    app.measurements.completed = self.active.into_iter().map(|(_, d)| d).collect();
    app.measurements.contour_only = workspace.contour_only;
    app.inactive_dimensions = self.inactive;
    app.view_center = workspace.center;
    app.zoom = workspace.zoom;
    app.label_font_size = workspace.label_size;
    app.selected_item = workspace.selection;
    app.isolation = workspace.isolation;
    app.workspace = Default::default();
    app.workspace.layer_owner = workspace.layer_owner;
    app.workspace.show_source_geometry = workspace.show_source_geometry;
    app.workspace.show_curve_seams = workspace.show_curve_seams;
    app.layer_filter.clear();
    app.interaction = None;
    app.needs_layout = false;
    app.needs_fit = false;
    app.fit_initial_import = false;
    app.selection_before_import = None;
    app.check_after_import = false;
    app.recalculate_world_bounds();
    app.checking.cancel();
    app.diagnostics.clear();
    app.diagnostics.enabled = workspace.check_enabled;
    app.diagnostics.options = CheckOptions {
      profile: if workspace.check_plan {
        CheckProfile::Plan
      } else {
        CheckProfile::Detail
      },
      file: workspace.check_file,
      area: workspace.check_area.map(|[min, max]| Bounds { min, max }),
    };
    app.refresh_checks();
  }
}

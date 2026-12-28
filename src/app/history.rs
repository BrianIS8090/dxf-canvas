use super::space_dimensions::InactiveDimensions;
use super::*;
use crate::geometry::LengthUnit;
use crate::measurement::{Dimension, DimensionKind};
use std::collections::VecDeque;

const STEP_LIMIT: usize = 96;
const REMOVAL_LIMIT: usize = 4;
const WHEEL_PAUSE: f64 = 0.3;

#[derive(Clone, Copy, PartialEq)]
struct Placement {
  index: usize,
  offset: Point,
  scale: f64,
  radians: f64,
}

impl Placement {
  fn new(index: usize, item: &DrawingItem) -> Self {
    Self {
      index,
      offset: item.offset,
      scale: item.scale,
      radians: item.rotation.radians(),
    }
  }

  fn restore(self, items: &mut [DrawingItem]) {
    let item = &mut items[self.index];
    item.offset = self.offset;
    item.scale = self.scale;
    item.rotation = crate::geometry::Rotation::new(self.radians);
  }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Gesture {
  Drag,
  Slider,
  Wheel(f64),
}

struct Motion {
  gesture: Gesture,
  invalidated_area: bool,
  placement: Placement,
  selected: Option<usize>,
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FileMask {
  pub(super) hidden: Vec<bool>,
  pub(super) selected: Option<usize>,
  pub(super) layer_owner: Option<usize>,
}

impl FileMask {
  fn capture(app: &DxfCanvasApp) -> Self {
    Self {
      hidden: app
        .items
        .iter()
        .map(|item| item.appearance.hidden)
        .collect(),
      selected: app.selected_item,
      layer_owner: app.workspace.layer_owner,
    }
  }

  fn apply(self, app: &mut DxfCanvasApp) {
    for (index, item) in app.items.iter_mut().enumerate() {
      // Файлы, догруженные после сохранения маски, видны вне изоляции.
      item.appearance.hidden = self
        .hidden
        .get(index)
        .copied()
        .unwrap_or(app.isolation.is_some());
    }
    app.selected_item = self.selected;
    app.workspace.layer_owner = self.layer_owner;
  }
}

#[derive(PartialEq)]
struct FileVisibility {
  mask: FileMask,
  isolation: Option<FileMask>,
}

impl FileVisibility {
  fn capture(app: &DxfCanvasApp) -> Self {
    Self {
      mask: FileMask::capture(app),
      isolation: app.isolation.clone(),
    }
  }

  fn apply(self, app: &mut DxfCanvasApp) {
    app.isolation = self.isolation;
    self.mask.apply(app);
  }
}

#[derive(Clone, Copy)]
pub(super) enum FileChange {
  Hide(usize),
  Show(usize),
  Isolate(usize),
  Restore,
  ShowAll,
}

#[derive(PartialEq)]
struct LayerMask {
  visible: Vec<bool>,
  isolation: Option<Vec<bool>>,
}

impl LayerMask {
  fn capture(item: &DrawingItem) -> Self {
    Self {
      visible: item
        .appearance
        .layers
        .iter()
        .map(|layer| layer.visible)
        .collect(),
      isolation: item.appearance.layer_isolation.clone(),
    }
  }

  fn apply(self, item: &mut DrawingItem) {
    item.appearance.layer_isolation = self.isolation;
    for (layer, visible) in item.appearance.layers.iter_mut().zip(self.visible) {
      layer.visible = visible;
    }
  }
}

struct Removed {
  index: usize,
  item: DrawingItem,
  dimensions: Vec<(usize, Dimension)>,
  inactive: InactiveDimensions,
  visibility: FileVisibility,
  checked_file: Option<usize>,
  tool: Tool,
}

enum Action {
  Transform(Placement, Option<usize>),
  Layout {
    placements: Vec<Placement>,
    center: Point,
    zoom: f32,
    selected: Option<usize>,
  },
  Removed(Box<Removed>),
  Files(FileVisibility),
  Layers(usize, LayerMask, Option<usize>),
  Dimension,
  ClearDimensions(Vec<Dimension>, InactiveDimensions),
  Units {
    index: usize,
    previous: LengthUnit,
    offset: Point,
    regions: Vec<(usize, Dimension)>,
    inactive: InactiveDimensions,
  },
  Space {
    index: usize,
    previous: usize,
    positions: Vec<usize>,
    center: Point,
    zoom: f32,
    selected: Option<usize>,
    layer_owner: Option<usize>,
  },
}

#[derive(Default)]
pub(super) struct History {
  actions: VecDeque<Action>,
  motion: Option<Motion>,
}

impl History {
  fn push(&mut self, action: Action) {
    // Удалённый чертёж хранится ровно один раз. Удаляем старые шаги только с начала,
    // чтобы при возврате файла все более ранние команды снова видели прежнюю нумерацию.
    if matches!(action, Action::Removed(_))
      && self
        .actions
        .iter()
        .filter(|a| matches!(a, Action::Removed(_)))
        .count()
        >= REMOVAL_LIMIT
    {
      while let Some(oldest) = self.actions.pop_front() {
        if matches!(oldest, Action::Removed(_)) {
          break;
        }
      }
    }
    if self.actions.len() >= STEP_LIMIT {
      self.actions.pop_front();
    }
    self.actions.push_back(action);
  }
}

fn without_index(selected: Option<usize>, index: usize) -> Option<usize> {
  match selected {
    Some(i) if i == index => None,
    Some(i) if i > index => Some(i - 1),
    other => other,
  }
}

impl DxfCanvasApp {
  pub(super) fn begin_motion(&mut self, index: usize, gesture: Gesture) {
    if let Some(previous) = &mut self.history.motion
      && previous.placement.index == index
    {
      let ongoing = match (previous.gesture, gesture) {
        (Gesture::Wheel(last), Gesture::Wheel(now)) => now - last <= WHEEL_PAUSE,
        (Gesture::Slider, Gesture::Slider) => true,
        _ => false,
      };
      if ongoing {
        previous.gesture = gesture;
        return;
      }
    }
    self.finish_motion();
    self.history.motion = Some(Motion {
      gesture,
      invalidated_area: false,
      placement: Placement::new(index, &self.items[index]),
      selected: self.selected_item,
    });
  }

  pub(super) fn update_motion(&mut self) {
    self.recalculate_world_bounds();
    if self.diagnostics.enabled
      && self.diagnostics.options.area.is_some()
      && let Some(motion) = &mut self.history.motion
      && !motion.invalidated_area
      && motion.placement
        != Placement::new(motion.placement.index, &self.items[motion.placement.index])
    {
      // Пока пользователь двигает объект, старая подсветка уже неверна. Новую
      // проверку запускаем только после отпускания мыши или остановки колеса.
      self.diagnostics.invalidate();
      motion.invalidated_area = true;
    }
  }

  pub(super) fn finish_idle_wheel(&mut self, context: &egui::Context) {
    if let Some(Gesture::Wheel(last)) = self.history.motion.as_ref().map(|m| m.gesture) {
      let remaining = WHEEL_PAUSE - (context.input(|input| input.time) - last);
      if remaining > 0.0 {
        context.request_repaint_after(std::time::Duration::from_secs_f64(remaining));
      } else {
        self.finish_motion();
      }
    }
  }

  pub(super) fn finish_motion(&mut self) {
    if let Some(motion) = self.history.motion.take() {
      let before = motion.placement;
      let changed = before != Placement::new(before.index, &self.items[before.index]);
      if changed {
        self
          .history
          .push(Action::Transform(before, motion.selected));
      }
      if changed || motion.invalidated_area {
        self.refresh_area_check();
      }
    }
  }

  fn refresh_area_check(&mut self) {
    if self.diagnostics.enabled && self.diagnostics.options.area.is_some() {
      self.refresh_checks();
    }
  }

  pub(super) fn finish_slider(&mut self) {
    if self
      .history
      .motion
      .as_ref()
      .is_some_and(|m| m.gesture == Gesture::Slider)
    {
      self.finish_motion();
    }
  }

  pub(super) fn measurement_click(&mut self, view: ViewTransform, pointer: Pos2) {
    self.finish_motion();
    let selected = self.visible_selection();
    if self.measurements.tool == Tool::Align {
      if let Some(index) =
        self
          .measurements
          .align_click_selected(&mut self.items, view, pointer, selected)
      {
        if let Some((owner, offset)) = self.measurements.take_alignment() {
          let placement = Placement {
            offset,
            ..Placement::new(owner, &self.items[owner])
          };
          self
            .history
            .push(Action::Transform(placement, self.selected_item));
          self.recalculate_world_bounds();
          self.refresh_area_check();
        }
        self.selected_item = Some(index);
      }
    } else {
      let count = self.measurements.completed.len();
      self
        .measurements
        .click_selected(&self.items, view, pointer, selected);
      if self.measurements.completed.len() > count {
        self.history.push(Action::Dimension);
      }
    }
  }

  pub(super) fn clear_dimensions(&mut self) {
    self.finish_motion();
    let completed = std::mem::take(&mut self.measurements.completed);
    let inactive = std::mem::take(&mut self.inactive_dimensions);
    if !completed.is_empty() || !inactive.is_empty() {
      self
        .history
        .push(Action::ClearDimensions(completed, inactive));
    }
    self.measurements.clear();
  }

  pub(super) fn change_units(&mut self, index: usize, units: LengthUnit) {
    if self
      .items
      .get(index)
      .is_none_or(|item| item.units == units || !item.is_visible())
    {
      return;
    }
    self.finish_motion();
    let item = &mut self.items[index];
    let previous = item.units;
    let offset = item.offset;
    let pivot = item.canvas_bounds().center();
    let world = item.world_point(pivot);
    item.set_units_keeping_center(units);
    item.restore_anchor(pivot, world);
    let mut regions = Vec::new();
    let mut inactive = InactiveDimensions::new();
    if previous.factor() != units.factor() {
      // Смена допуска может открыть стык или объединить разные уровни Z.
      // Позиции возвращаем вместе с результатами при отмене, включая другие листы.
      let is_region = |d: &Dimension| matches!(d.kind, DimensionKind::Region(_));
      let mut position = 0;
      self.measurements.completed.retain(|dimension| {
        let remove = dimension.item == index && is_region(dimension);
        if remove {
          regions.push((position, dimension.clone()));
        }
        position += 1;
        !remove
      });
      self.inactive_dimensions.retain(|&key, dimensions| {
        if key.0 == index && dimensions.iter().any(is_region) {
          inactive.insert(key, dimensions.clone());
          dimensions.retain(|d| !is_region(d));
        }
        !dimensions.is_empty()
      });
    }
    self.history.push(Action::Units {
      index,
      previous,
      offset,
      regions,
      inactive,
    });
    self.visibility_changed();
  }

  pub(super) fn switch_space(&mut self, index: usize, space: usize) -> Result<(), String> {
    let previous = self
      .items
      .get(index)
      .ok_or("Нет такого файла на холсте")?
      .appearance
      .spaces
      .active;
    if previous == space {
      return Ok(());
    }
    self.finish_motion();
    let selected = self.selected_item;
    let layer_owner = self.workspace.layer_owner;
    let positions = self.exchange_space(index, space, None)?;
    self.history.push(Action::Space {
      index,
      previous,
      positions,
      center: self.view_center,
      zoom: self.zoom,
      selected,
      layer_owner,
    });
    if !self.items[index].appearance.hidden {
      self.selected_item = Some(index);
    }
    self.visibility_changed();
    Ok(())
  }

  pub(super) fn perform_layout(&mut self, canvas_rect: Rect) {
    self.finish_motion();
    if self.measurements.tool == Tool::Align {
      self.measurements.set_tool(Tool::Align);
    }
    let mut placements: Vec<_> = self
      .items
      .iter()
      .enumerate()
      .map(|(i, item)| Placement::new(i, item))
      .collect();
    let aspect = (canvas_rect.width() / canvas_rect.height().max(1.0)) as f64;
    self.world_bounds = arrange(&mut self.items, aspect);
    self.needs_layout = false;
    placements.retain(|p| *p != Placement::new(p.index, &self.items[p.index]));
    if !placements.is_empty() {
      self.history.push(Action::Layout {
        placements,
        center: self.view_center,
        zoom: self.zoom,
        selected: self.selected_item,
      });
      self.refresh_area_check();
    }
  }

  fn visibility_changed(&mut self) {
    if self.visible_selection().is_none() {
      self.selected_item = None;
    }
    self.reset_targets();
    let tool = self.measurements.tool;
    self.measurements.set_tool(tool);
    self.recalculate_world_bounds();
    self.refresh_checks();
  }

  pub(super) fn visible_selection(&self) -> Option<usize> {
    self
      .selected_item
      .filter(|&i| self.items.get(i).is_some_and(DrawingItem::is_visible))
  }

  pub(super) fn visible_file_indices(&self) -> impl Iterator<Item = usize> + '_ {
    self
      .items
      .iter()
      .enumerate()
      .filter(|(_, item)| item.is_visible())
      .map(|(i, _)| i)
  }

  pub(super) fn change_files(&mut self, change: FileChange) {
    self.finish_motion();
    let before = FileVisibility::capture(self);
    match change {
      FileChange::Hide(index) => {
        if self.isolation.is_some() {
          return;
        }
        self.items[index].appearance.hidden = true;
      }
      FileChange::Show(index) => {
        if self.isolation.is_some() {
          return;
        }
        self.items[index].appearance.hidden = false;
        self.selected_item = Some(index);
      }
      FileChange::Isolate(index) => {
        if self.isolation.is_none() {
          self.isolation = Some(before.mask.clone());
        }
        for (i, item) in self.items.iter_mut().enumerate() {
          item.appearance.hidden = i != index;
        }
        self.selected_item = Some(index);
      }
      FileChange::Restore => {
        if let Some(previous) = self.isolation.take() {
          previous.apply(self);
        }
      }
      FileChange::ShowAll => {
        self.isolation = None;
        for item in &mut self.items {
          item.appearance.hidden = false;
        }
      }
    }
    if FileVisibility::capture(self) != before {
      self.history.push(Action::Files(before));
      self.visibility_changed();
    }
  }

  pub(super) fn change_layers(&mut self, index: usize, change: crate::cad_render::LayerChange) {
    use crate::cad_render::LayerChange;
    self.finish_motion();
    let item = &mut self.items[index];
    let before = LayerMask::capture(item);
    let appearance = &mut item.appearance;
    match change {
      LayerChange::Visible(i, visible) => appearance.layers[i].visible = visible,
      LayerChange::All(visible) => {
        for layer in &mut appearance.layers {
          layer.visible = visible;
        }
        appearance.layer_isolation = None;
      }
      LayerChange::Reset => {
        appearance.reset_layers();
        appearance.layer_isolation = None;
      }
      LayerChange::Isolate(layer) => {
        if appearance.layer_isolation.is_none() {
          appearance.layer_isolation = Some(before.visible.clone());
        }
        for (i, entry) in appearance.layers.iter_mut().enumerate() {
          entry.visible = i == layer;
        }
      }
      LayerChange::Restore => {
        if let Some(visible) = appearance.layer_isolation.take() {
          for (layer, visible) in appearance.layers.iter_mut().zip(visible) {
            layer.visible = visible;
          }
        }
      }
    }
    if LayerMask::capture(item) != before {
      self
        .history
        .push(Action::Layers(index, before, self.selected_item));
      item.update_layer_bounds();
      self.workspace.layer_owner = Some(index);
      self.selected_item = Some(index);
      self.visibility_changed();
    }
  }

  pub(super) fn remove_item(&mut self, index: usize) {
    if index >= self.items.len() {
      return;
    }
    self.finish_motion();
    // Размеры остальных деталей остаются на месте. Позиции удалённых нужны для
    // восстановления порядка даже при чередовании размеров нескольких файлов.
    let dimensions = self.take_dimensions(index);
    let inactive = self.remap_inactive_dimensions(|i| without_index(Some(i), index));
    let removed = Removed {
      inactive,
      visibility: FileVisibility::capture(self),
      checked_file: self.diagnostics.options.file,
      item: self.items.remove(index),
      index,
      dimensions,
      tool: self.measurements.tool,
    };
    self.history.push(Action::Removed(Box::new(removed)));
    self.measurements.remove_item(index);
    if self.items.len() < 2 && self.measurements.tool == Tool::Align {
      self.measurements.set_tool(Tool::Select);
    }
    self.diagnostics.options.file = without_index(self.diagnostics.options.file, index);
    self.selected_item = without_index(self.selected_item, index);
    self.workspace.layer_owner = without_index(self.workspace.layer_owner, index);
    if let Some(previous) = &mut self.isolation {
      if index < previous.hidden.len() {
        previous.hidden.remove(index);
      }
      previous.selected = without_index(previous.selected, index);
      previous.layer_owner = without_index(previous.layer_owner, index);
      if self.items.iter().all(|item| item.appearance.hidden)
        && let Some(previous) = self.isolation.take()
      {
        previous.apply(self);
      }
    }
    self.refresh_checks();
    self.reset_targets();
    self.recalculate_world_bounds();
    if self.items.is_empty() {
      self.needs_layout = false;
      self.needs_fit = false;
    }
  }

  fn reset_targets(&mut self) {
    self.workspace.origin.invalidate();
    self.workspace.focus_bounds = None;
    self.diagnostics.clear_selection();
    self.interaction = None;
  }

  fn restore_removed(&mut self, removed: Removed) -> Result<(), String> {
    let index = removed.index;
    let key = crate::loading::path_key(&removed.item.path);
    let reimported = self
      .items
      .iter()
      .position(|item| crate::loading::path_key(&item.path) == key);
    if let Some(current) = reimported {
      let original = removed.item.appearance.spaces.source;
      if original.is_none() || original != self.items[current].appearance.spaces.source {
        return Err(format!(
          "Чертёж {} изменился после удаления. На холсте оставлена новая версия. Прежние размеры не перенесены. Более ранние действия отменить нельзя.",
          removed.item.path.display()
        ));
      }
      // Повторно открытый экземпляр уступает место исходному вместе с его листами.
      // Действия, выполненные после повторной загрузки, к этому моменту уже отменены.
      self.items.remove(current);
    }
    self.items.insert(index, removed.item);
    // За один проход учитываем и извлечение повторного экземпляра, и возврат
    // исходного на прежнее место. Остальные загруженные файлы сохраняют порядок.
    let remap = |i| {
      let next = match reimported {
        Some(current) => without_index(Some(i), current)?,
        None => i,
      };
      Some(next + usize::from(next >= index))
    };
    self.diagnostics.options.file = match self.diagnostics.options.file {
      Some(i) => Some(remap(i).unwrap_or(index)),
      None if removed.checked_file == Some(index) => Some(index),
      None => None,
    };
    self.measurements.completed.retain_mut(|dimension| {
      if let Some(owner) = remap(dimension.item) {
        dimension.item = owner;
        true
      } else {
        false
      }
    });
    self.restore_dimensions(removed.dimensions);
    self.remap_inactive_dimensions(remap);
    self.inactive_dimensions.extend(removed.inactive);
    removed.visibility.apply(self);
    self.measurements.set_tool(removed.tool);
    self.refresh_checks();
    Ok(())
  }

  pub(super) fn refresh_checks(&mut self) {
    self.diagnostics.invalidate();
    if self.diagnostics.enabled {
      let visible = self.visible_file_indices().collect::<Vec<_>>();
      self.checking.request_for(self.diagnostics.options, visible);
    }
  }

  pub(super) fn can_undo(&self) -> bool {
    self.measurements.has_draft()
      || self.history.motion.is_some()
      || !self.history.actions.is_empty()
  }

  pub(super) fn undo_active_tool(&mut self) {
    if self.measurements.has_draft() {
      self.measurements.cancel();
      return;
    }
    self.finish_motion();
    // Загруженные размеры входят в сохранённое состояние. Удалять размер
    // можно лишь при отмене команды его построения в текущем сеансе.
    let Some(action) = self.history.actions.pop_back() else {
      return;
    };
    self.measurements.notice = None;
    match action {
      Action::Transform(before, selected) => {
        before.restore(&mut self.items);
        self.selected_item = selected;
        self.refresh_area_check();
      }
      Action::Layout {
        placements,
        center,
        zoom,
        selected,
      } => {
        for placement in placements {
          placement.restore(&mut self.items);
        }
        self.selected_item = selected;
        self.view_center = center;
        self.zoom = zoom;
        self.needs_fit = false;
        self.needs_layout = false;
        self.refresh_area_check();
      }
      Action::Removed(removed) => {
        if let Err(error) = self.restore_removed(*removed) {
          // У старых команд другие владельцы и нумерация. Текущая сцена остаётся целиком.
          self.history = History::default();
          self.errors.push(error);
          return;
        }
      }
      Action::Files(previous) => {
        previous.apply(self);
        self.visibility_changed();
        return;
      }
      Action::Layers(index, previous, selected) => {
        previous.apply(&mut self.items[index]);
        self.items[index].update_layer_bounds();
        self.selected_item = selected;
        self.workspace.layer_owner = Some(index);
        self.visibility_changed();
        return;
      }
      Action::Dimension => self.measurements.undo(),
      Action::ClearDimensions(dimensions, inactive) => {
        self.measurements.completed = dimensions;
        self.inactive_dimensions = inactive;
      }
      Action::Units {
        index,
        previous,
        offset,
        regions,
        inactive,
      } => {
        self.items[index].units = previous;
        self.items[index].offset = offset;
        self.restore_dimensions(regions);
        self.inactive_dimensions.extend(inactive);
        self.visibility_changed();
        return;
      }
      Action::Space {
        index,
        previous,
        positions,
        center,
        zoom,
        selected,
        layer_owner,
      } => {
        if let Err(error) = self.exchange_space(index, previous, Some(positions)) {
          self
            .errors
            .push(format!("Не удалось вернуть вкладку чертежа. {error}"));
          return;
        }
        self.view_center = center;
        self.zoom = zoom;
        self.needs_fit = false;
        self.selected_item = selected;
        self.workspace.layer_owner = layer_owner;
        self.visibility_changed();
        return;
      }
    }
    self.reset_targets();
    self.recalculate_world_bounds();
  }
}

#[cfg(test)]
mod workspace_tests {
  use super::*;
  use crate::app::tests::focus_test_app;
  use egui::Event;

  fn frame(app: &mut DxfCanvasApp, ctx: &egui::Context, events: Vec<Event>) -> Rect {
    let mut rect = Rect::NOTHING;
    let mut output = ctx.run_ui(
      egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
        events,
        ..Default::default()
      },
      |ui| {
        app.handle_shortcuts_and_drop(ctx);
        rect = ui.available_rect_before_wrap();
        app.draw_canvas(ui);
      },
    );
    output.textures_delta.clear();
    rect
  }

  fn undo_key(app: &mut DxfCanvasApp, context: &egui::Context) {
    for pressed in [true, false] {
      let _ = frame(
        app,
        context,
        vec![
          Event::ModifiersChanged(Modifiers::CTRL),
          Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::CTRL,
          },
        ],
      );
    }
  }

  fn layered_app() -> DxfCanvasApp {
    use crate::cad_scene::{EntityStyle, Layer};
    use crate::geometry::{MeasureCurve, Primitive, RoundCurve};
    let mut app = focus_test_app();
    app.diagnostics.clear();
    let target = &mut app.items[1];
    target.appearance.layers = ["Линия", "Окружность", "Отключён в DXF"]
      .into_iter()
      .enumerate()
      .map(|(index, name)| Layer {
        name: name.into(),
        color: Color32::BLUE,
        count: 1,
        visible: index < 2,
        initial_visible: index < 2,
        locked: false,
      })
      .collect();
    target.appearance.styles = (0..3)
      .map(|layer| EntityStyle {
        layer,
        ..Default::default()
      })
      .collect();
    let circle = RoundCurve {
      center: Point::new(75.0, 25.0),
      radius: 10.0,
      start: 0.0,
      sweep: std::f64::consts::TAU,
      approximate: false,
    };
    target.primitives.push(Primitive::Path {
      points: (0..64)
        .map(|i| circle.point_at(i as f64 * circle.sweep / 64.0))
        .collect(),
      closed: true,
      curves: vec![MeasureCurve::Round(circle)],
    });
    target
      .primitives
      .push(Primitive::Point(Point::new(2000.0, 2000.0)));
    target.update_layer_bounds();
    app.recalculate_world_bounds();
    app
  }

  #[test]
  fn hidden_file_cannot_be_picked_snapped_aligned_fitted_measured_or_rearranged() {
    let mut app = layered_app();
    let view = ViewTransform::new(4.0, Pos2::ZERO);
    let on_circle = view.world_to_screen(app.items[1].world_point(Point::new(85.0, 25.0)));
    let inside = view.world_to_screen(app.items[1].world_point(Point::new(75.0, 25.0)));
    let snap = view.world_to_screen(app.items[1].world_point(Point::new(20.0, 30.0)));
    assert_eq!(
      crate::measurement::pick_round(&app.items, view, on_circle, true)
        .unwrap()
        .item,
      1
    );
    assert_eq!(hit_test_items(&app.items, view, inside), Some(1));
    app.selected_item = Some(1);
    app.measurement_click(view, snap);
    assert!(app.measurements.has_draft());
    let before = format!("{:?}", app.items[1]);
    let dimensions = format!("{:?}", app.measurements.completed);
    app.change_files(FileChange::Hide(1));
    assert!(app.selected_item.is_none());
    assert!(!app.measurements.has_draft());
    assert_eq!(app.world_bounds, Some(app.items[0].placed_bounds()));
    assert!(hit_test_items(&app.items, view, inside).is_none());
    assert!(crate::measurement::snap_point(&app.items, view, snap, None).is_none());
    assert!(crate::measurement::snap_point(&app.items, view, snap, Some(1)).is_none());
    assert!(crate::measurement::pick_round(&app.items, view, on_circle, true).is_none());
    for (tool, point) in [
      (Tool::Align, snap),
      (Tool::Region, inside),
      (Tool::Diameter, on_circle),
      (Tool::Linear, snap),
    ] {
      app.measurements.set_tool(tool);
      app.measurement_click(view, point);
      assert!(!app.measurements.has_draft());
    }
    let hidden = format!("{:?}", app.items[1]);
    app.perform_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0)));
    assert_eq!(format!("{:?}", app.items[1]), hidden);
    app.undo_active_tool();
    app.undo_active_tool();
    assert_eq!(app.selected_item, Some(1));
    assert_eq!(format!("{:?}", app.items[1]), before);
    assert_eq!(format!("{:?}", app.measurements.completed), dimensions);
  }

  #[test]
  fn file_isolation_preserves_masks_and_selection_through_deletion_and_undo() {
    let mut app = layered_app();
    let mut third = app.items[0].clone();
    third.name = app.items[1].name.clone();
    third.path = PathBuf::from("other/target.dxf");
    third.offset = Point::new(830.0, 230.0);
    app.items.push(third);
    app.change_files(FileChange::Hide(2));
    app.selected_item = Some(0);
    let previous = format!("{:?}", app.items);
    app.change_files(FileChange::Isolate(1));
    app.remove_item(0);
    assert_eq!(app.visible_file_indices().collect::<Vec<_>>(), [0]);
    assert_eq!(app.selected_item, Some(0));
    assert_eq!(app.measurements.completed[0].item, 0);
    app.undo_active_tool();
    assert_eq!(app.visible_file_indices().collect::<Vec<_>>(), [1]);
    assert_eq!(app.selected_item, Some(1));
    assert_eq!(app.measurements.completed[0].item, 1);
    app.remove_item(1);
    assert!(app.isolation.is_none());
    assert_eq!(app.visible_file_indices().collect::<Vec<_>>(), [0]);
    assert_eq!(app.selected_item, Some(0));
    assert!(app.measurements.completed.is_empty());
    app.undo_active_tool();
    assert_eq!(app.visible_file_indices().collect::<Vec<_>>(), [1]);
    assert_eq!(app.measurements.completed[0].item, 1);
    app.change_files(FileChange::Restore);
    assert_eq!(app.selected_item, Some(0));
    assert_eq!(format!("{:?}", app.items), previous);
    app.undo_active_tool();
    assert_eq!(app.selected_item, Some(1));
    assert_eq!(app.visible_file_indices().collect::<Vec<_>>(), [1]);
    app.undo_active_tool();
    assert_eq!(format!("{:?}", app.items), previous);
  }

  #[test]
  fn layer_isolation_changes_snap_bounds_and_restores_custom_visibility() {
    use crate::cad_render::LayerChange;
    let mut app = layered_app();
    app.selected_item = Some(1);
    let target = &app.items[1];
    let view = ViewTransform::new(4.0, Pos2::ZERO);
    let snap = view.world_to_screen(target.world_point(Point::new(20.0, 30.0)));
    let circle = view.world_to_screen(target.world_point(Point::new(85.0, 25.0)));
    app.change_layers(1, LayerChange::Visible(0, false));
    let previous = format!("{:?}", app.items);
    app.change_layers(1, LayerChange::Isolate(0));
    assert_eq!(app.items[1].canvas_bounds().width(), 10.0);
    assert!(crate::measurement::snap_point(&app.items, view, snap, None).is_some());
    assert!(crate::measurement::pick_round(&app.items, view, circle, true).is_none());
    assert!(hit_test_items(&app.items, view, circle).is_none());
    app.change_layers(1, LayerChange::Isolate(2));
    app.change_layers(1, LayerChange::Restore);
    assert_eq!(format!("{:?}", app.items), previous);
    assert!(crate::measurement::snap_point(&app.items, view, snap, None).is_none());
    assert!(crate::measurement::pick_round(&app.items, view, circle, true).is_some());
    app.change_layers(1, LayerChange::All(false));
    assert_eq!(app.visible_file_indices().collect::<Vec<_>>(), [0]);
    assert_eq!(app.selected_item, None);
    app.undo_active_tool();
    assert_eq!(app.selected_item, Some(1));
    assert_eq!(format!("{:?}", app.items), previous);
    assert_eq!(app.measurements.completed.len(), 1);
  }

  #[test]
  fn hidden_results_do_not_navigate_or_reappear_in_check_before_restore() {
    let mut app = focus_test_app();
    let context = egui::Context::default();
    assert!(app.diagnostics.select(1, 0));
    let wait_for_reports = |app: &mut DxfCanvasApp| {
      let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
      while app.checking.is_busy() {
        if let Some(result) = app.checking.poll(&context, &app.items) {
          app.diagnostics.reports = result.unwrap();
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(1));
      }
    };
    app.change_files(FileChange::Hide(1));
    assert!(app.diagnostics.take_focus_request().is_none());
    assert!(app.diagnostics.selected.is_none());
    wait_for_reports(&mut app);
    assert_eq!(app.diagnostics.reports.len(), 2);
    assert!(app.diagnostics.reports[1].findings.is_empty());
    assert!(!app.diagnostics.select(1, 0));
    app.undo_active_tool();
    wait_for_reports(&mut app);
    assert_eq!(app.diagnostics.reports.len(), 2);
    assert!(app.diagnostics.select(1, 0));
  }

  fn checked(app: &mut DxfCanvasApp) {
    let context = egui::Context::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.checking.is_busy() {
      if let Some(result) = app.checking.poll(&context, &app.items) {
        app.diagnostics.reports = result.unwrap();
      }
      assert!(std::time::Instant::now() < deadline);
      std::thread::sleep(std::time::Duration::from_millis(1));
    }
  }

  fn multiple_spaces() -> DxfCanvasApp {
    let mut app = focus_test_app();
    app.diagnostics.clear();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("совпадение.dxf");
    std::fs::write(
      &path,
      concat!(
        "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1027\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n",
        "0\nSECTION\n2\nENTITIES\n",
        "0\nLINE\n8\nCUT\n10\n0\n20\n0\n11\n30\n21\n20\n",
        "0\nLINE\n8\nAUX\n10\n0\n20\n50\n11\n30\n21\n50\n",
        "0\nCIRCLE\n8\nPAPER\n67\n1\n410\nФасад\n10\n50\n20\n50\n40\n10\n",
        "0\nENDSEC\n0\nEOF\n",
      ),
    )
    .unwrap();
    app.items[1] = crate::dxf_import::load_dxf(&path).unwrap();
    assert_eq!(app.items[1].appearance.spaces.items.len(), 2);
    app.items[1].offset = Point::new(300.0, 200.0);
    let mut third = app.items[1].clone();
    third.path = PathBuf::from("other/совпадение.dxf");
    third.offset = Point::new(710.0, 230.0);
    app.items.push(third);
    app.selected_item = Some(1);
    app.measurements.completed.push(Dimension::linear(
      2,
      Point::default(),
      Point::new(1.0, 1.0),
      Point::new(5.0, 5.0),
    ));
    app
  }

  #[test]
  fn workspace_remove_first_append_namesake_then_undo_keeps_space_owners_and_check_target() {
    let context = egui::Context::default();
    for checked_file in [0, 2] {
      let mut app = multiple_spaces();
      app.items[0] = app.items[1].clone();
      app.items[0].path = PathBuf::from("first/совпадение.dxf");
      app.items[0].offset = Point::default();
      let before: Vec<_> = app.items.iter().map(|item| item.path.clone()).collect();
      for index in 0..3 {
        for space in 0..2 {
          let length = 10.0 * (index + 1) as f64 + space as f64;
          let dimension = Dimension::linear(
            index,
            Point::default(),
            Point::new(length, 0.0),
            Point::new(5.0, 12.0),
          );
          app
            .set_space_dimensions(index, space, vec![dimension])
            .unwrap();
        }
      }
      app.selected_item = Some(2);
      app.diagnostics.enabled = true;
      app.diagnostics.options.file = Some(checked_file);
      app.remove_item(0);
      checked(&mut app);
      assert_eq!(
        app.diagnostics.options.file,
        if checked_file == 0 { None } else { Some(1) }
      );
      assert_eq!(app.selected_item, Some(1));
      let directory = tempfile::tempdir().unwrap();
      let path = directory.path().join("совпадение.dxf");
      crate::test_fixtures::diagnostics_drawing()
        .save_file(&path)
        .unwrap();
      app.add_paths(vec![path.clone()]);
      let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
      while app.imports.is_busy() {
        app.poll_imports(&context);
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(1));
      }
      checked(&mut app);
      assert!(app.errors.is_empty());
      assert_eq!(app.items.len(), 3);
      assert!(app.items.iter().all(|item| item.name == "совпадение"));
      assert_eq!(app.selected_item, Some(2));
      // Первым шагом возвращаем смену вкладки. Само добавление файла оставляем на холсте.
      app.switch_space(1, 1).unwrap();
      checked(&mut app);
      assert_eq!(app.dimensions_for_space(1, 1).next().unwrap().value(), 31.0);
      app.undo_active_tool();
      checked(&mut app);
      assert_eq!(app.items.len(), 3);
      assert_eq!(app.items[1].appearance.spaces.active, 0);
      assert_eq!(app.items[2].path, path);
      app.undo_active_tool();
      checked(&mut app);
      assert_eq!(app.items.len(), 4);
      assert_eq!(app.selected_item, Some(2));
      assert_eq!(app.diagnostics.options.file, Some(checked_file));
      assert_eq!(app.diagnostics.reports.len(), 4);
      for (index, report) in app.diagnostics.reports.iter().enumerate() {
        assert_eq!(report.skipped, index != checked_file);
      }
      for (index, source) in before.iter().enumerate() {
        assert_eq!(&app.items[index].path, source);
        for space in 0..2 {
          let dimensions: Vec<_> = app.dimensions_for_space(index, space).collect();
          assert_eq!(dimensions.len(), 1);
          assert_eq!(dimensions[0].item, index);
          assert_eq!(
            dimensions[0].value(),
            10.0 * (index + 1) as f64 + space as f64
          );
        }
      }
      assert_eq!(app.items[3].path, path);
      assert_eq!(app.dimensions_for_space(3, 0).count(), 0);
      assert_eq!(app.dimensions_for_space(3, 1).count(), 0);
    }
  }

  #[test]
  fn workspace_switching_a_sheet_never_displays_model_dimensions_on_paper() {
    let mut app = multiple_spaces();
    app.switch_space(1, 1).unwrap();
    assert_eq!(app.measurements.completed.len(), 1);
    assert_eq!(app.measurements.completed[0].item, 2);
  }

  #[test]
  fn sheet_switch_undo_preserves_model_layers_global_hiding_and_measurement_order() {
    use crate::cad_render::LayerChange;
    let mut app = multiple_spaces();
    let cut = app.items[1]
      .appearance
      .layers
      .iter()
      .position(|l| l.name == "CUT")
      .unwrap();
    app.change_layers(1, LayerChange::Isolate(cut));
    let visibility = LayerMask::capture(&app.items[1]);
    let dimensions = format!("{:?}", app.measurements.completed);
    app.change_files(FileChange::Hide(1));
    assert!(app.switch_space(1, 8).is_err());
    assert_eq!(format!("{:?}", app.measurements.completed), dimensions);
    app.switch_space(1, 1).unwrap();
    assert!(app.items[1].appearance.hidden);
    assert!(app.items[1].appearance.layer_isolation.is_none());
    assert_eq!(app.dimensions_for_space(1, 0).count(), 1);
    assert_eq!(app.dimensions_for_space(1, 1).count(), 0);
    assert_eq!(app.dimensions_for_space(2, 0).count(), 1);
    assert!(app.visible_selection().is_none());
    app.undo_active_tool();
    assert!(app.items[1].appearance.hidden);
    assert_eq!(app.items[1].appearance.spaces.active, 0);
    assert!(visibility == LayerMask::capture(&app.items[1]));
    assert_eq!(format!("{:?}", app.measurements.completed), dimensions);
    app.undo_active_tool();
    assert_eq!(app.selected_item, Some(1));
    assert!(app.items[1].is_visible());
    app.undo_active_tool();
    assert!(app.items[1].appearance.layer_isolation.is_none());
  }

  #[test]
  fn inactive_dimensions_and_layers_follow_their_file_after_removal_restore_and_clear() {
    let mut app = multiple_spaces();
    let paper_dimension = Dimension::linear(
      999,
      Point::default(),
      Point::new(11.0, 0.0),
      Point::new(5.0, 4.0),
    );
    app
      .set_space_dimensions(1, 1, vec![paper_dimension])
      .unwrap();
    let layers = &app.items[1].space_appearance(1).unwrap().layers;
    let flags: Vec<_> = layers.iter().map(|l| l.name == "PAPER").collect();
    assert!(flags.contains(&true));
    assert!(app.items[1].set_space_layers(1, &[], None).is_err());
    app.items[1]
      .set_space_layers(1, &flags, Some(vec![true; flags.len()]))
      .unwrap();
    app.switch_space(2, 1).unwrap();
    app.remove_item(0);
    assert_eq!(app.dimensions_for_space(0, 1).next().unwrap().value(), 11.0);
    assert_eq!(app.dimensions_for_space(1, 0).next().unwrap().item, 1);
    app.remove_item(0);
    assert_eq!(app.dimensions_for_space(0, 1).count(), 0);
    assert_eq!(app.dimensions_for_space(0, 0).count(), 1);
    app.undo_active_tool();
    app.undo_active_tool();
    assert_eq!(app.dimensions_for_space(1, 1).next().unwrap().item, 1);
    assert_eq!(app.dimensions_for_space(2, 0).next().unwrap().item, 2);
    app.switch_space(1, 1).unwrap();
    assert_eq!(app.measurements.completed.len(), 1);
    assert_eq!(app.measurements.completed[0].value(), 11.0);
    assert_eq!(app.measurements.completed[0].item, 1);
    assert_eq!(
      app.items[1].appearance.layer_isolation.as_deref(),
      Some(vec![true; flags.len()].as_slice())
    );
    assert_eq!(LayerMask::capture(&app.items[1]).visible, flags);
    app.clear_dimensions();
    assert!(app.measurements.completed.is_empty());
    assert!(app.inactive_dimensions.is_empty());
    app.undo_active_tool();
    app.undo_active_tool();
    assert_eq!(app.dimensions_for_space(1, 1).next().unwrap().value(), 11.0);
    assert_eq!(app.dimensions_for_space(1, 0).next().unwrap().value(), 10.0);
    assert_eq!(app.dimensions_for_space(2, 0).next().unwrap().item, 2);
  }

  #[test]
  fn fixed_area_rechecks_only_on_release_and_after_undo() {
    let mut app = focus_test_app();
    app.diagnostics.options.area = Some(app.items[1].placed_bounds());
    app.diagnostics.options.file = Some(1);
    app.refresh_checks();
    checked(&mut app);
    assert!(app.diagnostics.reports[0].skipped);
    assert!(!app.diagnostics.reports[1].skipped);
    let area = app.diagnostics.options.area;
    app.begin_motion(1, Gesture::Drag);
    for _ in 0..10 {
      app.items[1].offset.x += 60.0;
      app.update_motion();
      assert!(app.diagnostics.reports.is_empty());
      assert!(!app.checking.is_busy());
    }
    app.finish_motion();
    assert!(app.checking.is_busy());
    checked(&mut app);
    assert!(app.diagnostics.reports[1].skipped);
    app.undo_active_tool();
    assert!(app.checking.is_busy());
    checked(&mut app);
    assert!(!app.diagnostics.reports[1].skipped);
    assert_eq!(app.diagnostics.options.area, area);
    app.remove_item(0);
    assert_eq!(app.diagnostics.options.file, Some(0));
    app.undo_active_tool();
    checked(&mut app);
    assert_eq!(app.diagnostics.options.file, Some(1));
    assert!(app.diagnostics.reports[0].skipped);
  }

  #[test]
  fn loading_with_nondefault_scope_defers_report_until_completion_or_cancel() {
    let mut app = focus_test_app();
    app.diagnostics.options.file = Some(1);
    app.diagnostics.options.profile = crate::diagnostics::CheckProfile::Plan;
    let context = egui::Context::default();
    app.add_paths(vec![
      "examples/measurement_demo.dxf".into(),
      "examples/advanced_demo.dxf".into(),
    ]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.items.len() == 2 {
      app.poll_imports(&context);
      assert!(std::time::Instant::now() < deadline);
      std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(app.imports.is_busy());
    assert!(!app.checking.is_busy());
    assert!(app.diagnostics.reports.is_empty());
    app.cancel_imports();
    assert!(app.checking.is_busy());
    checked(&mut app);
    assert_eq!(app.diagnostics.reports.len(), 3);
    assert!(app.diagnostics.reports[0].skipped);
    assert!(!app.diagnostics.reports[1].skipped);
    assert!(app.diagnostics.reports[2].skipped);
    assert_eq!(
      app.diagnostics.options.profile,
      crate::diagnostics::CheckProfile::Plan
    );
  }

  #[test]
  fn canvas_can_restore_when_every_file_is_hidden() {
    let mut app = layered_app();
    app.change_files(FileChange::Hide(0));
    app.change_files(FileChange::Hide(1));
    assert!(app.world_bounds.is_none());
    let context = egui::Context::default();
    let rect = frame(&mut app, &context, vec![]);
    let pos = rect.center();
    for pressed in [true, false] {
      let _ = frame(
        &mut app,
        &context,
        vec![
          Event::PointerMoved(pos),
          Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
          },
        ],
      );
    }
    assert_eq!(app.visible_file_indices().count(), 2);
    assert!(app.world_bounds.is_some());
    assert_eq!(app.measurements.completed.len(), 1);
  }

  #[test]
  fn drags_and_control_wheel_each_take_one_step() {
    let mut app = focus_test_app();
    app.diagnostics.clear();
    app.measurements.set_tool(Tool::Select);
    app.zoom = 3.0;
    app.view_center = app.items[0].bounds.center();
    let context = egui::Context::default();
    let rect = frame(&mut app, &context, vec![]);
    let before = app.items[0].offset;
    let button = |pos, pressed| Event::PointerButton {
      pos,
      pressed,
      button: PointerButton::Primary,
      modifiers: Modifiers::NONE,
    };
    let drag = |app: &mut DxfCanvasApp, start: Pos2, delta: Vec2| {
      let _ = frame(
        app,
        &context,
        vec![Event::PointerMoved(start), button(start, true)],
      );
      for i in 1..=5 {
        let _ = frame(
          app,
          &context,
          vec![Event::PointerMoved(start + delta * (i as f32 / 5.0))],
        );
      }
      let _ = frame(app, &context, vec![button(start + delta, false)]);
    };
    drag(&mut app, rect.center(), Vec2::new(30.0, -60.0));
    let moved = app.items[0].offset;
    assert_eq!(moved, Point::new(10.0, 20.0));
    let corner = selection_handles(&app.items[0], app.transform(rect))[0].1;
    drag(&mut app, corner, Vec2::new(-40.0, -30.0));
    let scale = app.items[0].scale;
    assert!(scale > 1.0);
    for _ in 0..3 {
      let _ = frame(
        &mut app,
        &context,
        vec![
          Event::ModifiersChanged(Modifiers::CTRL),
          Event::PointerMoved(rect.center()),
          Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: Vec2::new(0.0, 1.0),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::CTRL,
          },
        ],
      );
    }
    assert!(app.items[0].scale > scale);
    undo_key(&mut app, &context);
    assert_eq!(app.items[0].scale, scale);
    undo_key(&mut app, &context);
    assert_eq!(app.items[0].offset, moved);
    assert_eq!(app.items[0].scale, 1.0);
    undo_key(&mut app, &context);
    assert_eq!(app.items[0].offset, before);
    assert_eq!(app.measurements.completed.len(), 1);
  }

  #[test]
  fn undo_cancels_draft_then_steps_through_alignment_dimension_and_clear() {
    let mut app = focus_test_app();
    app.diagnostics.clear();
    app.items[0].primitives = vec![crate::geometry::Primitive::Point(Point::default())];
    let view = ViewTransform::new(4.0, Pos2::ZERO);
    let start = view.world_to_screen(app.items[1].world_point(Point::new(20.0, 30.0)));
    let end = view.world_to_screen(app.items[1].world_point(Point::new(30.0, 30.0)));
    for point in [start, end, end + Vec2::new(0.0, 30.0)] {
      app.measurement_click(view, point);
    }
    assert_eq!(app.measurements.completed.len(), 2);
    app.measurements.set_tool(Tool::Align);
    app.measurement_click(view, Pos2::ZERO);
    app.measurement_click(view, start);
    assert_ne!(app.items[0].offset, Point::default());
    let aligned = app.items[0].offset;
    app.clear_dimensions();
    assert!(app.measurements.completed.is_empty());
    app.measurements.set_tool(Tool::Linear);
    app.measurement_click(view, start);
    app.measurement_click(view, end);
    assert!(app.measurements.has_draft());
    app.undo_active_tool();
    assert!(!app.measurements.has_draft());
    assert!(app.measurements.completed.is_empty());
    app.undo_active_tool();
    assert_eq!(app.measurements.completed.len(), 2);
    assert_eq!(app.items[0].offset, aligned);
    app.undo_active_tool();
    assert_eq!(app.items[0].offset, Point::default());
    app.measurements.set_tool(Tool::Align);
    app.undo_active_tool();
    assert_eq!(app.measurements.completed.len(), 1);
  }

  #[test]
  fn bounded_history_does_not_copy_geometry_or_reuse_old_steps() {
    let mut app = focus_test_app();
    let address = app.items[1].primitives.as_ptr();
    for _ in 0..(STEP_LIMIT + 2) {
      app.begin_motion(1, Gesture::Drag);
      app.items[1].offset.x += 1.0;
      app.finish_motion();
    }
    assert_eq!(app.history.actions.len(), STEP_LIMIT);
    assert_eq!(app.items[1].primitives.as_ptr(), address);
    for _ in 0..(STEP_LIMIT + 1) {
      app.undo_active_tool();
    }
    assert!(!app.can_undo());
    assert_eq!(app.measurements.completed.len(), 1);
    app.remove_item(1);
    app.undo_active_tool();
    assert_eq!(app.items[1].primitives.as_ptr(), address);
  }
}

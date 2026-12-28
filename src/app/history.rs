use super::*;
use crate::measurement::Dimension;
use std::collections::VecDeque;

const STEP_LIMIT: usize = 96;
const REMOVAL_LIMIT: usize = 4;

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
  placement: Placement,
  selected: Option<usize>,
}

struct Removed {
  index: usize,
  item: DrawingItem,
  dimensions: Vec<(usize, Dimension)>,
  selected: Option<usize>,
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
  Dimension,
  ClearDimensions(Vec<Dimension>),
}

#[derive(Default)]
pub(super) struct History {
  actions: VecDeque<Action>,
  motion: Option<Motion>,
  truncated: bool,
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
        self.truncated = true;
        if matches!(oldest, Action::Removed(_)) {
          break;
        }
      }
    }
    if self.actions.len() >= STEP_LIMIT {
      self.actions.pop_front();
      self.truncated = true;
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
        (Gesture::Wheel(last), Gesture::Wheel(now)) => now - last <= 0.3,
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
      placement: Placement::new(index, &self.items[index]),
      selected: self.selected_item,
    });
  }

  pub(super) fn finish_motion(&mut self) {
    if let Some(motion) = self.history.motion.take() {
      let before = motion.placement;
      if before != Placement::new(before.index, &self.items[before.index]) {
        self
          .history
          .push(Action::Transform(before, motion.selected));
      }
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
    if self.measurements.tool == Tool::Align {
      if let Some(index) = self
        .measurements
        .align_click(&mut self.items, view, pointer)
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
        }
        self.selected_item = Some(index);
      }
    } else {
      let count = self.measurements.completed.len();
      self.measurements.click(&self.items, view, pointer);
      if self.measurements.completed.len() > count {
        self.history.push(Action::Dimension);
      }
    }
  }

  pub(super) fn clear_dimensions(&mut self) {
    self.finish_motion();
    let completed = std::mem::take(&mut self.measurements.completed);
    if !completed.is_empty() {
      self.history.push(Action::ClearDimensions(completed));
    }
    self.measurements.clear();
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
    }
  }

  pub(super) fn remove_item(&mut self, index: usize) {
    if index >= self.items.len() {
      return;
    }
    self.finish_motion();
    // Размеры остальных деталей остаются на месте. Позиции удалённых нужны для
    // восстановления порядка даже при чередовании размеров нескольких файлов.
    let dimensions = self
      .measurements
      .completed
      .iter()
      .enumerate()
      .filter(|(_, d)| d.item == index)
      .map(|(i, d)| (i, d.clone()))
      .collect();
    let removed = Removed {
      item: self.items.remove(index),
      index,
      dimensions,
      selected: self.selected_item,
      tool: self.measurements.tool,
    };
    self.history.push(Action::Removed(Box::new(removed)));
    self.measurements.remove_item(index);
    if self.items.len() < 2 && self.measurements.tool == Tool::Align {
      self.measurements.set_tool(Tool::Select);
    }
    if index < self.diagnostics.reports.len() {
      self.diagnostics.reports.remove(index);
    }
    self.selected_item = without_index(self.selected_item, index);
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

  fn restore_removed(&mut self, removed: Removed) {
    let index = removed.index;
    self.items.insert(index, removed.item);
    for dimension in &mut self.measurements.completed {
      if dimension.item >= index {
        dimension.item += 1;
      }
    }
    for (position, dimension) in removed.dimensions {
      self.measurements.completed.insert(position, dimension);
    }
    self.selected_item = removed.selected;
    self.measurements.set_tool(removed.tool);
    self.refresh_checks();
  }

  pub(super) fn refresh_checks(&mut self) {
    self.diagnostics.clear_selection();
    if self.diagnostics.enabled {
      self.diagnostics.reports.clear();
      self.checking.request();
    }
  }

  pub(super) fn can_undo(&self) -> bool {
    self.measurements.has_draft()
      || self.history.motion.is_some()
      || !self.history.actions.is_empty()
      || (!self.history.truncated && !self.measurements.completed.is_empty())
  }

  pub(super) fn undo_active_tool(&mut self) {
    if self.measurements.has_draft() {
      self.measurements.cancel();
      return;
    }
    self.finish_motion();
    self.measurements.notice = None;
    let Some(action) = self.history.actions.pop_back() else {
      // Восстановленные при открытии размеры могут существовать до первого шага.
      if !self.history.truncated {
        self.measurements.undo();
      }
      return;
    };
    match action {
      Action::Transform(before, selected) => {
        before.restore(&mut self.items);
        self.selected_item = selected;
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
      }
      Action::Removed(removed) => self.restore_removed(*removed),
      Action::Dimension => self.measurements.undo(),
      Action::ClearDimensions(dimensions) => self.measurements.completed = dimensions,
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

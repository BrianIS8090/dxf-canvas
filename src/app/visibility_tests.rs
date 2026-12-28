use super::tests::focus_test_app;
use super::*;
use crate::cad_render::LayerChange;
use crate::measurement::{pick_round, snap_point};
use egui::Event;

fn imported(blocks: &str, entities: &str) -> DxfCanvasApp {
  let dir = tempfile::tempdir().unwrap();
  let path = dir.path().join("контроль.dxf");
  std::fs::write(&path,format!(
    "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1027\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n{blocks}0\nSECTION\n2\nENTITIES\n{entities}0\nENDSEC\n0\nEOF\n"
  )).unwrap();
  let mut app = focus_test_app();
  app.diagnostics.clear();
  app.measurements.clear();
  app.measurements.set_tool(Tool::Select);
  app.items = vec![crate::dxf_import::load_dxf(&path).unwrap()];
  app.selected_item = Some(0);
  app.zoom = 3.0;
  app.recalculate_world_bounds();
  app
}

fn layer(item: &DrawingItem, name: &str) -> usize {
  item
    .appearance
    .layers
    .iter()
    .position(|l| l.name == name)
    .unwrap()
}

fn nested() -> DxfCanvasApp {
  let mut app = imported(
    concat!(
      "0\nSECTION\n2\nBLOCKS\n",
      "0\nBLOCK\n2\nHOLE\n70\n0\n10\n0\n20\n0\n",
      "0\nCIRCLE\n8\nCUT\n10\n0\n20\n0\n40\n5\n0\nENDBLK\n",
      "0\nBLOCK\n2\nPLATE\n70\n0\n10\n0\n20\n0\n",
      "0\nINSERT\n8\nPARTS\n2\nHOLE\n10\n0\n20\n0\n0\nENDBLK\n",
      "0\nENDSEC\n",
    ),
    concat!(
      "0\nINSERT\n8\nASSEMBLY\n2\nPLATE\n10\n50\n20\n50\n",
      "0\nINSERT\n8\nMUTED\n2\nPLATE\n10\n170\n20\n50\n",
      "0\nLINE\n8\nASSEMBLY\n10\n-40\n20\n0\n11\n-10\n21\n0\n",
      "0\nCIRCLE\n8\nPAPER\n67\n1\n410\nLayout1\n10\n10\n20\n10\n40\n2\n",
    ),
  );
  let hidden = layer(&app.items[0], "MUTED");
  app.change_layers(0, LayerChange::Visible(hidden, false));
  app
}

fn wait_for_report(app: &mut DxfCanvasApp) {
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

#[test]
fn workspace_isolated_nested_cut_keeps_its_geometry_without_siblings_or_muted_inserts() {
  let mut app = nested();
  let mask = |item: &DrawingItem| {
    item
      .appearance
      .layers
      .iter()
      .map(|l| l.visible)
      .collect::<Vec<_>>()
  };
  let original = mask(&app.items[0]);
  let original_bounds = app.world_bounds;
  let cut = layer(&app.items[0], "CUT");
  let parent = layer(&app.items[0], "ASSEMBLY");
  let muted = layer(&app.items[0], "MUTED");
  assert!(original[parent] && !original[muted]);
  app.diagnostics.enabled = true;
  app.change_layers(0, LayerChange::Isolate(cut));
  wait_for_report(&mut app);
  let item = &app.items[0];
  assert!(item.is_visible());
  assert_eq!(item.appearance.layer_isolation.as_ref(), Some(&original));
  assert_eq!(mask(item).into_iter().filter(|visible| *visible).count(), 1);
  assert!(item.appearance.layers[cut].visible);
  assert!(!item.appearance.layers[parent].visible);
  let bounds = app.world_bounds.unwrap();
  assert!((bounds.center().x - 50.0).abs() < 0.01);
  assert!((bounds.width() - 10.0).abs() < 0.01);
  assert!((bounds.height() - 10.0).abs() < 0.01);
  let view = ViewTransform::new(3.0, egui::pos2(160.0, 260.0));
  let screen = |x, y| view.world_to_screen(Point::new(x, y));
  assert!(pick_round(&app.items, view, screen(55.0, 50.0), true).is_some());
  assert!(snap_point(&app.items, view, screen(50.0, 50.0), None).is_some());
  assert_eq!(
    hit_test_items(&app.items, view, screen(50.0, 50.0)),
    Some(0)
  );
  for hidden in [screen(175.0, 50.0), screen(-40.0, 0.0)] {
    assert!(pick_round(&app.items, view, hidden, true).is_none());
    assert!(snap_point(&app.items, view, hidden, None).is_none());
    assert!(hit_test_items(&app.items, view, hidden).is_none());
  }
  let context = egui::Context::default();
  let mut output = context.run_ui(
    egui::RawInput {
      screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 400.0))),
      ..Default::default()
    },
    |ui| crate::cad_render::paint(ui.painter(), item, view),
  );
  output.textures_delta.clear();
  let mut vertices = 0;
  for clipped in context.tessellate(output.shapes, output.pixels_per_point) {
    if let egui::epaint::Primitive::Mesh(mesh) = clipped.primitive {
      for vertex in mesh.vertices {
        assert!(
          screen(50.0, 50.0).distance(vertex.pos) < 19.0,
          "Выведена скрытая геометрия"
        );
        vertices += 1;
      }
    }
  }
  assert!(vertices > 0);
  let report = &app.diagnostics.reports[0];
  assert!(!report.skipped);
  assert_eq!(report.elevation.checked, 1);
  assert_eq!(
    report.elevation.checked,
    crate::diagnostics::analyze(item).elevation.checked
  );
  app.switch_space(0, 1).unwrap();
  assert!(app.items[0].appearance.layer_isolation.is_none());
  app.switch_space(0, 0).unwrap();
  wait_for_report(&mut app);
  assert_eq!(app.world_bounds, Some(bounds));
  assert_eq!(app.diagnostics.reports[0].elevation.checked, 1);
  app.change_layers(0, LayerChange::Restore);
  assert_eq!(mask(&app.items[0]), original);
  assert_eq!(app.world_bounds, original_bounds);
  app.undo_active_tool();
  assert_eq!(app.world_bounds, Some(bounds));
  assert_eq!(
    app.items[0].appearance.layer_isolation.as_ref(),
    Some(&original)
  );
  app.undo_active_tool();
  app.undo_active_tool();
  app.undo_active_tool();
  wait_for_report(&mut app);
  assert_eq!(mask(&app.items[0]), original);
  assert_eq!(app.world_bounds, original_bounds);
  assert_eq!(app.diagnostics.reports[0].elevation.checked, 2);
}

#[test]
fn workspace_late_report_cannot_cross_distinct_parent_masks_in_isolation() {
  let mut app = nested();
  let cut = layer(&app.items[0], "CUT");
  let muted = layer(&app.items[0], "MUTED");
  app.diagnostics.enabled = true;
  app.change_layers(0, LayerChange::Isolate(cut));
  assert!(
    app
      .checking
      .poll(&egui::Context::default(), &app.items)
      .is_none()
  );
  // При восстановлении маски флаги текущих слоёв совпадают, родители отличаются.
  let item = &mut app.items[0];
  item.appearance.layer_isolation.as_mut().unwrap()[muted] = true;
  item.update_layer_bounds();
  wait_for_report(&mut app);
  assert_eq!(app.diagnostics.reports[0].elevation.checked, 2);
}

const CUT_SQUARE: &str = concat!(
  "0\nLWPOLYLINE\n8\nCUT\n90\n4\n70\n1\n",
  "10\n0\n20\n0\n10\n100\n20\n0\n10\n100\n20\n100\n10\n0\n20\n100\n",
);
const FAR_AUX: &str = "0\nLINE\n8\nAUX\n10\n10\n20\n1000000\n11\n20\n21\n1000000\n";

pub(super) fn distant_hidden_app() -> DxfCanvasApp {
  let mut app = imported("", &format!("{CUT_SQUARE}{FAR_AUX}"));
  app.items[0].offset = Point::new(86.25, -57.5);
  let aux = layer(&app.items[0], "AUX");
  app.change_layers(0, LayerChange::Visible(aux, false));
  assert_eq!(app.items[0].bounds.max.y, 1_000_000.0);
  assert_eq!(
    app.items[0].canvas_bounds().center(),
    Point::new(50.0, 50.0)
  );
  app.view_center = app.items[0].world_point(Point::new(50.0, 50.0));
  app
}

fn fit_square_pair(app: &mut DxfCanvasApp, canvas: Rect) {
  app.fit_all(canvas);
  let view = app.transform(canvas);
  let [a, b] = [0, 1].map(|i| {
    let item = &app.items[i];
    let start = item.world_point(Point::default());
    let end = item.world_point(Point::new(100.0, 0.0));
    let length = view
      .world_to_screen(start)
      .distance(view.world_to_screen(end));
    assert!(
      length > 150.0,
      "Сторона квадрата №{i} заняла всего {length} пикселей"
    );
    assert!((distance(start, end) - 100.0 * item.world_scale()).abs() < 1e-7);
    for p in item.canvas_bounds().corners() {
      assert!(canvas.contains(view.world_to_screen(item.world_point(p))));
    }
    item.world_bounds(item.canvas_bounds())
  });
  assert!(!crate::spatial::intersects(a, b));
}

#[test]
fn visible_layout_arrange_ignores_far_aux_but_preserves_rotation_scale_and_undo() {
  let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 820.0));
  for angle in [0.0, 0.71] {
    let mut app = distant_hidden_app();
    app.items.push(imported("", CUT_SQUARE).items.remove(0));
    app.items[0].scale = if angle == 0.0 { 1.0 } else { 1.5 };
    app.items[0].rotation = crate::geometry::Rotation::new(angle);
    let previous = app.items[0].offset;
    let source = app.items[0].bounds;
    let pivot = source.center();
    let edge = app.items[0].world_point(Point::default());
    app.perform_layout(canvas);
    fit_square_pair(&mut app, canvas);
    let first = &app.items[0];
    assert_eq!(first.bounds, source);
    assert_eq!(
      first.world_point(pivot),
      Point::new(pivot.x + first.offset.x, pivot.y + first.offset.y)
    );
    assert!((first.rotation.radians() - angle).abs() < 1e-10);
    assert_eq!(first.scale, if angle == 0.0 { 1.0 } else { 1.5 });
    app.undo_active_tool();
    assert_eq!(app.items[0].offset, previous);
    assert_eq!(app.items[0].world_point(Point::default()), edge);
  }
}

#[test]
fn visible_layout_first_batch_fits_two_squares_in_either_order() {
  let dir = tempfile::tempdir().unwrap();
  let files = ["с AUX.dxf", "без AUX.dxf"].map(|name| dir.path().join(name));
  let layers = concat!(
    "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nLAYER\n70\n1\n",
    "0\nLAYER\n2\nAUX\n70\n0\n62\n-3\n6\nCONTINUOUS\n0\nENDTAB\n0\nENDSEC\n",
  );
  for (file, aux) in files.iter().zip([FAR_AUX, ""]) {
    std::fs::write(file, format!(
      "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1027\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n{layers}0\nSECTION\n2\nENTITIES\n{CUT_SQUARE}{aux}0\nENDSEC\n0\nEOF\n"
    )).unwrap();
  }
  for first in [0, 1] {
    let mut app = focus_test_app();
    app.items.clear();
    app.measurements.clear();
    app.diagnostics.clear();
    app.selected_item = None;
    app.add_paths(vec![files[first].clone(), files[1 - first].clone()]);
    let context = egui::Context::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut offset = None;
    while app.imports.is_busy() {
      app.poll_imports(&context);
      if let Some(item) = app.items.first() {
        assert_eq!(*offset.get_or_insert(item.offset), item.offset);
      }
      assert!(std::time::Instant::now() < deadline);
      std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(app.errors.is_empty(), "{:?}", app.errors);
    assert_eq!(app.items.len(), 2);
    assert!(app.needs_fit);
    assert_eq!(app.items[first].bounds.max.y, 1_000_000.0);
    assert_eq!(app.items[first].canvas_bounds().max.y, 100.0);
    fit_square_pair(
      &mut app,
      Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 820.0)),
    );
    for (i, item) in app.items.iter().enumerate() {
      let visible = item.world_bounds(item.canvas_bounds());
      assert_eq!(visible.max.y, 0.0);
      assert_eq!(visible.min.x, i as f64 * 108.0);
    }
  }
}

#[test]
fn visible_layout_file_finding_uses_the_same_frame_for_focus_and_overlay() {
  use crate::diagnostics::IssueKind;
  let mut app = distant_hidden_app();
  app.items[0].units = Default::default();
  app.items[0].rotation = crate::geometry::Rotation::new(0.41);
  app.items[0].scale = 1.25;
  app.diagnostics.toggle(&app.items);
  let kind = IssueKind::UnknownUnits;
  app.diagnostics.set_filter(Some(kind));
  assert!(app.diagnostics.navigate(true));
  let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 820.0));
  app.focus_requested_finding(canvas);
  let item = &app.items[0];
  let bounds = item.world_bounds(item.canvas_bounds());
  assert!(distance(app.view_center, bounds.center()) < 1e-7);
  let view = app.transform(canvas);
  let expected = Rect::from_two_pos(
    view.world_to_screen(bounds.min),
    view.world_to_screen(bounds.max),
  );
  assert!((expected.height() - 0.65 * canvas.height()).abs() < 0.1);
  let report = &app.diagnostics.reports[0];
  let finding = app.diagnostics.selected.unwrap().finding;
  assert_eq!(
    report.findings[finding].marker.bounds(item),
    Some(item.canvas_bounds())
  );
  let mut output = egui::Context::default().run_ui(
    egui::RawInput {
      screen_rect: Some(canvas),
      ..Default::default()
    },
    |ui| {
      paint_report(ui.painter(), item, report, view, Some(kind));
      paint_selected_finding(
        ui.painter(),
        item,
        &report.findings[finding],
        finding,
        view,
        canvas,
      );
    },
  );
  output.textures_delta.clear();
  assert!(output.shapes.iter().any(|shape| {
    matches!(&shape.shape, egui::Shape::Rect(rect) if rect.rect == expected.expand(4.0))
  }));
  for corner in [
    expected.expand(12.0).left_top(),
    expected.expand(12.0).right_bottom(),
  ] {
    assert!(output.shapes.iter().any(|shape| {
      matches!(&shape.shape, egui::Shape::LineSegment { points, .. } if points[0].distance(corner) < 0.01)
    }));
  }
}

#[test]
fn visible_layout_skips_hidden_files_and_handles_an_empty_view() {
  let mut hidden = distant_hidden_app().items.remove(0);
  hidden.appearance.hidden = true;
  hidden.offset = Point::new(1_000_000.0, -1_000_000.0);
  let mut empty = imported("", CUT_SQUARE);
  empty.change_layers(0, LayerChange::All(false));
  let mut invisible = empty.items.remove(0);
  invisible.offset = Point::new(-5.0, 5.0);
  let mut items = [hidden, invisible];
  let before = items.each_ref().map(|item| item.offset);
  assert_eq!(arrange(&mut items, 1.0), None);
  assert_eq!(arrange(&mut [], 1.0), None);
  let mut next = distant_hidden_app().items.remove(0);
  next.scale = 1.5;
  next.rotation = crate::geometry::Rotation::new(-0.44);
  place_new_item(&mut next, &items);
  let bounds = next.world_bounds(next.canvas_bounds());
  assert!(
    bounds.min.x.abs() < 1e-7 && bounds.max.y.abs() < 1e-7,
    "{bounds:?}"
  );
  for item in &mut items {
    place_new_item(item, std::slice::from_ref(&next));
  }
  assert_eq!(items.each_ref().map(|item| item.offset), before);
}

#[test]
fn visible_layout_append_uses_only_the_rotated_visible_right_edge() {
  let mut first = distant_hidden_app().items.remove(0);
  first.rotation = crate::geometry::Rotation::new(-0.44);
  first.scale = 1.5;
  let original = first.offset;
  let occupied = first.world_bounds(first.canvas_bounds());
  let mut added = imported("", CUT_SQUARE).items.remove(0);
  place_new_item(&mut added, std::slice::from_ref(&first));
  let bounds = added.world_bounds(added.canvas_bounds());
  assert_eq!(first.offset, original);
  assert!((bounds.min.x - occupied.max.x - 8.0).abs() < 1e-7);
  assert!((bounds.max.y - occupied.max.y).abs() < 1e-7);
}

#[test]
fn visible_layout_area_cannot_select_only_invisible_aux() {
  let mut app = distant_hidden_app();
  app.items[0].units = Default::default();
  app.diagnostics.enabled = true;
  let aux = app.items[0].world_point(Point::new(15.0, 1_000_000.0));
  app.diagnostics.options.area = Some(crate::spatial::neighborhood(aux, 20.0));
  app.refresh_checks();
  wait_for_report(&mut app);
  assert!(app.diagnostics.reports[0].skipped);
  app.change_layers(0, LayerChange::All(true));
  wait_for_report(&mut app);
  assert!(!app.diagnostics.reports[0].skipped);
}

#[test]
fn visible_layout_respects_invisible_objects_and_inserts_on_visible_layers() {
  let blocks = concat!(
    "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nAUXBLOCK\n70\n0\n10\n0\n20\n0\n",
    "0\nLINE\n10\n10\n20\n0\n11\n20\n21\n0\n0\nENDBLK\n0\nENDSEC\n"
  );
  for extra in [
    "0\nLINE\n8\nAUX\n60\n1\n10\n10\n20\n1000000\n11\n20\n21\n1000000\n",
    "0\nINSERT\n8\nAUX\n60\n1\n2\nAUXBLOCK\n10\n0\n20\n1000000\n",
    "0\nTEXT\n8\nAUX\n60\n1\n10\n0\n20\n1000000\n40\n10\n1\nAUX\n",
    "0\nWIPEOUT\n8\nAUX\n60\n1\n10\n10\n20\n1000000\n13\n1\n23\n1\n70\n1\n280\n0\n",
    "0\nHATCH\n8\nAUX\n60\n1\n70\n1\n91\n1\n92\n2\n72\n0\n73\n1\n93\n3\n10\n0\n20\n1000000\n10\n10\n20\n1000000\n10\n0\n20\n1000010\n97\n0\n75\n0\n76\n1\n98\n0\n",
    "0\nHATCH\n8\nAUX\n60\n1\n70\n0\n91\n1\n92\n2\n72\n0\n73\n1\n93\n4\n10\n0\n20\n1000000\n10\n100\n20\n1000000\n10\n100\n20\n1010000\n10\n0\n20\n1010000\n97\n0\n75\n0\n78\n1\n53\n0\n43\n0\n44\n0\n45\n0\n46\n0.01\n79\n0\n",
  ] {
    let mut app = imported(blocks, &format!("{CUT_SQUARE}{extra}"));
    let item = &mut app.items[0];
    assert!(item.appearance.layers.iter().all(|layer| layer.visible));
    assert!(item.bounds.max.y >= 1_000_000.0, "{extra}");
    item.update_layer_bounds();
    assert_eq!(
      item.canvas_bounds().max,
      Point::new(100.0, 100.0),
      "{extra}"
    );
    assert_eq!(item.canvas_bounds().min, Point::default(), "{extra}");
    app.recalculate_world_bounds();
    app.fit_all(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 820.0)));
    assert!((app.zoom * 100.0 - 712.0).abs() < 0.1);
  }
}

#[test]
fn workspace_rotation_handle_and_pivot_use_visible_square_during_drag_and_undo() {
  let context = egui::Context::default();
  let mut app = distant_hidden_app();
  let original = app.items[0].offset;
  let center = app.view_center;
  let local_center = Point::new(50.0, 50.0);
  let frame = |app: &mut DxfCanvasApp, events| {
    let mut rect = Rect::NOTHING;
    let mut output = context.run_ui(
      egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
        events,
        ..Default::default()
      },
      |ui| {
        rect = ui.available_rect_before_wrap();
        app.draw_canvas(ui);
      },
    );
    output.textures_delta.clear();
    rect
  };
  let rect = frame(&mut app, vec![]);
  let view = app.transform(rect);
  let (edge, knob) = rotation_handle(&app.items[0], view);
  assert!(edge.distance(rect.center() + Vec2::new(155.0, 0.0)) < 0.01);
  assert!(knob.distance(rect.center() + Vec2::new(187.0, 0.0)) < 0.01);
  let button = |pos, pressed, modifiers| Event::PointerButton {
    pos,
    pressed,
    modifiers,
    button: PointerButton::Primary,
  };
  let _ = frame(
    &mut app,
    vec![
      Event::PointerMoved(knob),
      button(knob, true, Modifiers::NONE),
    ],
  );
  let angle = 37.0_f32.to_radians();
  let cursor = rect.center() + Vec2::new(angle.cos(), -angle.sin()) * 187.0;
  let _ = frame(&mut app, vec![Event::PointerMoved(cursor)]);
  assert!((app.items[0].rotation.radians().to_degrees() - 37.0).abs() < 0.001);
  assert!(distance(app.items[0].world_point(local_center), center) < 1e-8);
  let _ = frame(&mut app, vec![Event::ModifiersChanged(Modifiers::SHIFT)]);
  let _ = frame(&mut app, vec![button(cursor, false, Modifiers::SHIFT)]);
  let item = &app.items[0];
  assert!((item.rotation.radians().to_degrees() - 45.0).abs() < 0.001);
  assert_eq!(item.scale, 1.0);
  assert_eq!(item.units.factor(), 1.0);
  assert!(distance(item.world_point(local_center), center) < 1e-8);
  assert!(distance(app.world_bounds.unwrap().center(), center) < 1e-8);
  for point in item.canvas_bounds().corners() {
    assert!(distance(item.local_point(item.world_point(point)), point) < 1e-8);
  }
  assert_ne!(item.offset, original);
  app.undo_active_tool();
  assert_eq!(app.items[0].rotation.radians(), 0.0);
  assert_eq!(app.items[0].offset, original);
  assert_eq!(app.items[0].bounds.max.y, 1_000_000.0);
  assert_eq!(app.items[0].canvas_bounds().max.y, 100.0);
  app.undo_active_tool();
  assert_eq!(app.items[0].canvas_bounds().max.y, 1_000_000.0);
}

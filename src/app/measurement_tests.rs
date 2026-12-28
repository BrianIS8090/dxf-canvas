use super::*;
use crate::measurement::DimensionKind;
use crate::region::{RegionElevation, RegionMeasurement};
use dxf::{
  Drawing,
  entities::{Circle, Entity, EntityType, Line},
  enums::{AcadVersion, Units},
};
use std::f64::consts::PI;

fn shape(name: &str, build: impl FnOnce(&mut Drawing)) -> DrawingItem {
  let mut drawing = Drawing::new();
  drawing.header.version = AcadVersion::R2000;
  drawing.header.default_drawing_units = Units::Millimeters;
  build(&mut drawing);
  let dir = tempfile::tempdir().unwrap();
  let path = dir.path().join(name);
  drawing.save_file(&path).unwrap();
  crate::dxf_import::load_dxf(&path).unwrap()
}

fn line(d: &mut Drawing, a: (f64, f64), b: (f64, f64), z: f64) {
  d.add_entity(Entity::new(EntityType::Line(Line::new(
    dxf::Point::new(a.0, a.1, z),
    dxf::Point::new(b.0, b.1, z),
  ))));
}

fn square(d: &mut Drawing, x: f64, y: f64, size: f64, z: f64) {
  let corners = [(x, y), (x + size, y), (x + size, y + size), (x, y + size)];
  for i in 0..4 {
    line(d, corners[i], corners[(i + 1) % 4], z);
  }
}

fn circle(d: &mut Drawing, x: f64, y: f64, r: f64, z: f64) {
  d.add_entity(Entity::new(EntityType::Circle(Circle::new(
    dxf::Point::new(x, y, z),
    r,
  ))));
}

fn app_with(items: Vec<DrawingItem>, selected: Option<usize>) -> DxfCanvasApp {
  let mut app = super::tests::focus_test_app();
  app.items = items;
  app.selected_item = selected;
  app.diagnostics.clear();
  app.measurements.clear();
  app.measurements.set_tool(Tool::Region);
  app
}

fn view() -> ViewTransform {
  ViewTransform::new(4.0, Pos2::new(200.0, 500.0))
}

fn click(app: &mut DxfCanvasApp, x: f64, y: f64) {
  app.measurement_click(view(), view().world_to_screen(Point::new(x, y)));
}

fn result(app: &DxfCanvasApp) -> &RegionMeasurement {
  let Some(dimension) = app.measurements.completed.last() else {
    panic!("Размер не размещён. {:?}", app.measurements.notice)
  };
  let DimensionKind::Region(region) = &dimension.kind else {
    panic!("Ожидалось измерение площади")
  };
  region
}

fn no_preview(app: &DxfCanvasApp) {
  assert!(app.measurements.completed.is_empty());
  assert!(
    app
      .measurements
      .preview(&app.items, view(), Pos2::ZERO)
      .is_none()
  );
}

fn near(actual: f64, expected: f64) {
  assert!(
    (actual - expected).abs() < 1e-7,
    "{actual} вместо {expected}"
  );
}

fn crowded_square(extra_lines: usize) -> DrawingItem {
  let mut item = shape("layers.dxf", |drawing| {
    let corners = [(0., 0.), (100., 0.), (100., 100.), (0., 100.), (0., 0.)];
    for pair in corners.windows(2) {
      let [a, b] = [pair[0], pair[1]];
      let mut edge = Entity::new(EntityType::Line(Line::new(
        dxf::Point::new(a.0, a.1, 0.),
        dxf::Point::new(b.0, b.1, 0.),
      )));
      edge.common.layer = "CUT".into();
      drawing.add_entity(edge);
    }
    for _ in 0..extra_lines {
      line(drawing, (0., 0.), (100., 100.), 0.);
    }
    let mut aux = Entity::new(EntityType::Circle(Circle::new(
      dxf::Point::new(50., 50., 10.),
      100.,
    )));
    aux.common.layer = "AUX".into();
    drawing.add_entity(aux);
  });
  // Размножаем импортированную окружность в памяти, не записывая тяжёлый файл.
  let appearance = &mut item.appearance;
  let aux = item.primitives.len() - 1;
  let count = aux + 25_000;
  item.primitives.resize(count, item.primitives[aux].clone());
  appearance
    .styles
    .resize(count, appearance.styles[aux].clone());
  appearance
    .primitive_bounds
    .resize(count, appearance.primitive_bounds[aux]);
  let mut z = appearance.elevations[aux].clone();
  for i in aux + 1..count {
    z.primitives = i..i + 1;
    appearance.elevations.push(z.clone());
  }
  appearance.snap_index = Arc::new(crate::spatial::SpatialIndex::new(
    count,
    appearance.primitive_bounds.iter().copied().enumerate(),
  ));
  item
}

#[test]
fn region_neighbor_budget_ignores_hidden_circles_in_both_modes() {
  let item = crowded_square(0);
  let aux = item.appearance.styles[4].layer;
  let mut app = app_with(vec![item], Some(0));
  app.change_layers(0, crate::cad_render::LayerChange::Visible(aux, false));
  for contour_only in [false, true] {
    app.measurements.set_region_mode(&app.items, contour_only);
    click(&mut app, 40., 40.);
    assert!(
      app.measurements.has_draft(),
      "{:?}",
      app.measurements.notice
    );
    click(&mut app, 120., 120.);
    near(result(&app).area, 10_000.);
    near(result(&app).perimeter, 400.);
    assert_eq!(result(&app).contour_only, contour_only);
    assert_eq!(result(&app).elevation, RegionElevation::SinglePlane);
  }
}

#[test]
fn region_neighbor_budget_ignores_objects_on_another_level() {
  let item = crowded_square(0);
  for mode in [false, true] {
    let selection = RegionElevation::Level(0.);
    let Some(crate::region::RegionHit::Ready(region)) =
      crate::region::pick_region(&item, Point::new(40., 40.), mode, selection).unwrap()
    else {
      panic!("Нет площади на выбранном уровне")
    };
    near(region.area, 10_000.);
    near(region.perimeter, 400.);
    assert_eq!(region.elevation, selection);
  }
  let mut app = app_with(vec![item], Some(0));
  click(&mut app, 40., 40.);
  no_preview(&app);
  assert_eq!(
    app.measurements.pending_elevation().unwrap().1.levels,
    [0., 10.]
  );
  choose(&mut app, RegionElevation::Level(0.));
  click(&mut app, 120., 120.);
  near(result(&app).area, 10_000.);
  near(result(&app).perimeter, 400.);
}

#[test]
fn region_neighbor_budget_survives_a_switch_to_the_endpoint_index() {
  let mut item = crowded_square(512);
  let aux = item.appearance.styles.last().unwrap().layer;
  item.appearance.layers[aux].visible = false;
  item.update_layer_bounds();
  assert_dense_endpoints_rejected(item);
}

#[test]
fn region_neighbor_budget_still_limits_actual_dense_endpoints() {
  let drawing = shape("dense.dxf", |d| {
    for _ in 0..512 {
      line(d, (0., 0.), (100., 100.), 0.);
    }
  });
  assert_dense_endpoints_rejected(drawing);
}

fn assert_dense_endpoints_rejected(drawing: DrawingItem) {
  let mut app = app_with(vec![drawing], Some(0));
  for mode in [false, true] {
    app.measurements.set_region_mode(&app.items, mode);
    click(&mut app, 40., 40.);
    no_preview(&app);
    assert!(
      app
        .measurements
        .notice
        .as_deref()
        .is_some_and(|s| s.contains("Слишком плотная"))
    );
  }
}

#[test]
fn region_empty_bounds_do_not_occlude_a_square_in_either_order() {
  let plate = shape("square.dxf", |d| square(d, 10.0, 10.0, 80.0, 0.0));
  let corners = shape("corners.dxf", |d| {
    circle(d, 0.0, 0.0, 4.0, 0.0);
    circle(d, 100.0, 100.0, 4.0, 0.0);
  });
  assert_empty_bounds(&plate, &corners);
}

fn broken_plate(gap: f64, separate_lines: bool, units: Units) -> DrawingItem {
  shape("broken.dxf", |d| {
    d.header.default_drawing_units = units;
    let vertices = [(0., 0.), (100., 0.), (100., 100.), (0., 100.), (0., gap)];
    if separate_lines {
      for pair in vertices.windows(2) {
        line(d, pair[0], pair[1], 0.0);
      }
    } else {
      let mut path = dxf::entities::LwPolyline::default();
      for (x, y) in vertices {
        path.vertices.push(dxf::LwPolylineVertex {
          x,
          y,
          ..Default::default()
        });
      }
      d.add_entity(Entity::new(EntityType::LwPolyline(path)));
    }
  })
}

#[test]
fn region_open_plate_never_chooses_the_other_file_automatically() {
  let valid = shape("valid.dxf", |d| square(d, 0.0, 0.0, 80.0, 0.0));
  for separate_lines in [false, true] {
    for gap in [0.0101, 0.02, 0.096, 1.0] {
      let broken = broken_plate(gap, separate_lines, Units::Millimeters);
      for contour_only in [false, true] {
        for (x, y) in [(6., 5.), (40., 40.), (79., 70.), (40., gap / 2.)] {
          let mut app = app_with(vec![valid.clone(), broken.clone()], Some(1));
          app.measurements.contour_only = contour_only;
          click(&mut app, x, y);
          assert_eq!(
            app.measurements.region_target(),
            Some((1, 2)),
            "Линии {separate_lines}, зазор {gap}, режим {contour_only}, точка ({x}, {y})"
          );
          no_preview(&app);
          assert!(
            app
              .measurements
              .notice
              .as_deref()
              .is_some_and(|s| s.contains("Возможен разрыв"))
          );
          app.measurements.next_region_target();
          click(&mut app, 150.0, 150.0);
          near(result(&app).area, 6400.0);
          assert_eq!(app.measurements.completed[0].item, 0);
          assert_eq!(result(&app).contour_only, contour_only);
        }
      }
    }
  }
}

#[test]
fn region_open_lines_and_disjoint_gaps_leave_empty_bounds_clickable() {
  let plate = shape("square.dxf", |d| square(d, 10.0, 10.0, 80.0, 0.0));
  let line_only = shape("line.dxf", |d| line(d, (0., 0.), (100., 100.), 0.0));
  assert_empty_bounds(&plate, &line_only);
  let bent = shape("bent.dxf", |d| {
    line(d, (0., 100.), (0., 0.), 0.);
    line(d, (0., 0.), (100., 0.), 0.);
    line(d, (100., 0.), (100., 100.), 0.);
  });
  assert_empty_bounds(&plate, &bent);
  let concave = shape("concave.dxf", |d| {
    let vertices = [
      (0., 0.),
      (100., 0.),
      (100., 20.),
      (20., 20.),
      (20., 100.),
      (0., 100.),
      (0., 0.02),
    ];
    for pair in vertices.windows(2) {
      line(d, pair[0], pair[1], 0.);
    }
  });
  assert_empty_bounds(&plate, &concave);
  let separate = shape("separate.dxf", |d| {
    for x in [0., 90.] {
      line(d, (x, 0.), (x + 10., 0.), 0.);
      line(d, (x + 10., 0.), (x + 10., 100.), 0.);
      line(d, (x + 10., 100.), (x, 100.), 0.);
      line(d, (x, 100.), (x, 0.02), 0.);
    }
  });
  assert_empty_bounds(&plate, &separate);
}

#[test]
fn region_gap_hit_detection_never_changes_the_physical_join_tolerance() {
  for (units, gap, joined) in [
    (Units::Millimeters, 0.0099, true),
    (Units::Millimeters, 0.0101, false),
    (Units::Inches, 0.00039, true),
    (Units::Inches, 0.00040, false),
  ] {
    let mut broken = broken_plate(gap, false, units);
    broken.scale = 0.25;
    broken.rotation = crate::geometry::Rotation::new(0.25);
    let p = broken.world_point(Point::new(6.0, 5.0));
    for contour_only in [false, true] {
      let mut app = app_with(vec![broken.clone()], Some(0));
      app.measurements.contour_only = contour_only;
      click(&mut app, p.x, p.y);
      if joined {
        click(&mut app, 150.0, 150.0);
        near(result(&app).area, 10_000.0);
        assert!(result(&app).approximate);
      } else {
        no_preview(&app);
        assert!(
          app
            .measurements
            .notice
            .as_deref()
            .is_some_and(|s| s.contains("Возможен разрыв"))
        );
      }
    }
  }
}

fn assert_empty_bounds(plate: &DrawingItem, corners: &DrawingItem) {
  for selected in [Some(0), Some(1), None] {
    for index in 0..2 {
      for contour_only in [true, false] {
        let mut items = vec![plate.clone(), corners.clone()];
        items.swap(0, index);
        let mut app = app_with(items, selected);
        app.measurements.contour_only = contour_only;
        click(&mut app, 50.0, 50.0);
        assert_eq!(app.measurements.region_target(), Some((index, 1)));
        click(&mut app, 150.0, 150.0);
        near(result(&app).area, 6400.0);
        near(result(&app).perimeter, 320.0);
        assert_eq!(app.measurements.completed[0].item, index);
      }
    }
  }
}

#[test]
fn region_selected_file_wins_when_both_rings_cover_the_pointer() {
  let mut app = app_with(
    vec![
      shape("ring.dxf", |d| circle(d, 0.0, 0.0, 8.0, 0.0)),
      shape("ring.dxf", |d| circle(d, 0.0, 0.0, 20.0, 0.0)),
    ],
    Some(0),
  );
  click(&mut app, 0.0, 0.0);
  click(&mut app, 30.0, 30.0);
  near(result(&app).area, PI * 64.0);
}

#[test]
fn region_requires_a_level_before_preview_or_placement() {
  let mut app = app_with(
    vec![shape("levels.dxf", |d| {
      square(d, 0.0, 0.0, 100.0, 0.0);
      circle(d, 50.0, 50.0, 20.0, 10.0);
    })],
    Some(0),
  );
  click(&mut app, 20.0, 20.0);
  assert!(app.measurements.has_draft());
  no_preview(&app);
  click(&mut app, 20.0, 20.0);
  no_preview(&app);
}

fn choose(app: &mut DxfCanvasApp, elevation: RegionElevation) {
  app.measurements.choose_elevation(&app.items, elevation);
}

fn assert_levels(plate: DrawingItem) {
  for (choice, point, expected, holes, title) in [
    (
      RegionElevation::Level(0.0),
      20.0,
      10_000.0,
      0,
      "Уровень Z = 0 мм",
    ),
    (
      RegionElevation::Level(10.0),
      50.0,
      400.0 * PI,
      0,
      "Уровень Z = 10 мм",
    ),
    (
      RegionElevation::Projection,
      20.0,
      10_000.0 - 400.0 * PI,
      1,
      "Общая проекция",
    ),
  ] {
    let mut app = app_with(vec![plate.clone()], Some(0));
    click(&mut app, point, point);
    no_preview(&app);
    assert_eq!(
      app.measurements.pending_elevation().unwrap().1.levels,
      [0.0, 10.0]
    );
    choose(&mut app, choice);
    assert!(
      app.measurements.pending_elevation().is_none(),
      "{:?}",
      app.measurements.notice
    );
    let preview = app
      .measurements
      .preview(&app.items, view(), Pos2::ZERO)
      .unwrap();
    near(preview.value(), expected);
    assert!(preview.text(&app.items[0]).contains(title));
    click(&mut app, 130.0, 15.0);
    near(result(&app).area, expected);
    assert_eq!(result(&app).elevation, choice);
    assert_eq!(result(&app).holes, holes);
    assert_eq!(app.measurements.completed[0].label, Point::new(130.0, 15.0));
    click(&mut app, point, point);
    app.undo_active_tool();
    assert_eq!(app.measurements.completed.len(), 1);
    assert!(!app.measurements.has_draft());
    app.undo_active_tool();
    no_preview(&app);
  }
}

#[test]
fn region_local_z_choice_precedes_measurement_and_is_undoable() {
  let plate = shape("levels.dxf", |d| {
    square(d, 0.0, 0.0, 100.0, 0.0);
    circle(d, 50.0, 50.0, 20.0, 10.0);
    circle(d, 1000.0, 50.0, 20.0, 20.0);
    line(d, (-200.0, 10.0), (-10.0, 10.0), 30.0);
    d.add_entity(Entity::new(EntityType::Text(dxf::entities::Text {
      value: "Примечание".into(),
      location: dxf::Point::new(20.0, 20.0, 40.0),
      text_height: 2.5,
      ..Default::default()
    })));
  });
  assert_levels(plate.clone());
  let mut app = app_with(vec![plate], Some(0));
  click(&mut app, 20.0, 20.0);
  choose(&mut app, RegionElevation::Level(10.0));
  no_preview(&app);
  assert!(app.measurements.pending_elevation().is_some());
  assert!(
    app
      .measurements
      .notice
      .as_ref()
      .unwrap()
      .contains("нет замкнутого")
  );
  choose(&mut app, RegionElevation::Level(0.0));
  assert!(app.measurements.notice.is_none());
  app.undo_active_tool();
  assert!(!app.measurements.has_draft());
  no_preview(&app);
}

#[test]
fn region_coincident_projections_require_choice_even_when_combined_outline_is_invalid() {
  for circles in [false, true] {
    let plate = shape("double.dxf", |d| {
      for z in [10.0, 0.0] {
        if circles {
          circle(d, 50.0, 50.0, 50.0, z);
        } else {
          square(d, 0.0, 0.0, 100.0, z);
        }
      }
    });
    for z in [0.0, 10.0] {
      let mut app = app_with(vec![plate.clone()], Some(0));
      click(&mut app, 50.0, 50.0);
      no_preview(&app);
      assert_eq!(
        app.measurements.pending_elevation().unwrap().1.levels,
        [0.0, 10.0]
      );
      choose(&mut app, RegionElevation::Projection);
      no_preview(&app);
      assert!(app.measurements.notice.is_some());
      choose(&mut app, RegionElevation::Level(z));
      click(&mut app, 150.0, 50.0);
      near(
        result(&app).area,
        if circles { 2500.0 * PI } else { 10000.0 },
      );
      assert_eq!(result(&app).elevation, RegionElevation::Level(z));
    }
  }
}

#[test]
fn region_hidden_and_disjoint_objects_even_inside_bounds_do_not_create_levels() {
  use crate::cad_render::LayerChange;
  let plate = shape("levels.dxf", |d| {
    circle(d, 0.0, 0.0, 100.0, 0.0);
    circle(d, 90.0, 90.0, 2.0, 55.0);
    let mut hole = Entity::new(EntityType::Circle(Circle::new(
      dxf::Point::new(0.0, 0.0, 25.0),
      2.0,
    )));
    hole.common.layer = "CUT".into();
    d.add_entity(hole);
  });
  let outer_layer = plate.appearance.styles[0].layer;
  let mut app = app_with(vec![plate.clone(), plate], Some(0));
  app.change_files(history::FileChange::Isolate(0));
  click(&mut app, 10.0, 10.0);
  assert_eq!(app.measurements.region_target(), Some((0, 1)));
  assert_eq!(
    app.measurements.pending_elevation().unwrap().1.levels,
    [0.0, 25.0]
  );
  app.change_layers(0, LayerChange::Isolate(outer_layer));
  assert!(!app.measurements.has_draft());
  click(&mut app, 10.0, 10.0);
  click(&mut app, 20.0, 20.0);
  near(result(&app).area, 10_000.0 * PI);
  assert_eq!(result(&app).elevation, RegionElevation::SinglePlane);
}

#[test]
fn region_unsafe_selected_drawing_requires_explicit_switch() {
  for unsupported in [true, false] {
    let mut broken = shape("plate.dxf", |d| {
      square(d, 0.0, 0.0, 100.0, 0.0);
      if !unsupported {
        square(d, 10.0, 10.0, 20.0, 0.0);
        square(d, 30.0, 30.0, 20.0, 0.0);
      }
    });
    broken.unsupported_entities = usize::from(unsupported);
    assert_unsafe_above_valid(broken);
  }
}

fn assert_unsafe_above_valid(broken: DrawingItem) {
  let valid = shape("plate.dxf", |d| square(d, 0.0, 0.0, 80.0, 0.0));
  let mut app = app_with(vec![broken, valid], Some(0));
  click(&mut app, 6.0, 5.0);
  no_preview(&app);
  assert!(app.measurements.notice.is_some());
  assert_eq!(app.measurements.region_target(), Some((0, 2)));
  app.measurements.next_region_target();
  assert_eq!(app.measurements.region_target(), Some((1, 2)));
  click(&mut app, 100.0, 100.0);
  near(result(&app).area, 6400.0);
}

#[test]
fn region_does_not_guess_a_valid_file_behind_repeated_or_crossed_edges() {
  for duplicate in [true, false] {
    let broken = shape("broken.dxf", |d| {
      if duplicate {
        for _ in 0..2 {
          square(d, 0.0, 0.0, 100.0, 0.0);
        }
      } else {
        line(d, (0.0, 0.0), (100.0, 100.0), 0.0);
        line(d, (100.0, 100.0), (0.0, 100.0), 0.0);
        line(d, (0.0, 100.0), (100.0, 0.0), 0.0);
        line(d, (100.0, 0.0), (0.0, 0.0), 0.0);
      }
    });
    assert_unsafe_above_valid(broken);
  }
}

fn assert_radius_selection(smaller: &DrawingItem, larger: &DrawingItem) {
  for (index, expected) in [(0, 8.0), (1, 20.0)] {
    let mut app = app_with(vec![smaller.clone(), larger.clone()], Some(index));
    for contour_only in [false, true] {
      app.measurements.set_region_mode(&app.items, contour_only);
      click(&mut app, 0.0, 0.0);
      assert_eq!(app.measurements.region_target(), Some((index, 2)));
      let preview = app
        .measurements
        .preview(&app.items, view(), Pos2::ZERO)
        .unwrap();
      near(preview.value(), PI * expected * expected);
      app.measurements.next_region_target();
      click(&mut app, 100.0, 100.0);
      assert_eq!(app.measurements.completed.last().unwrap().item, 1 - index);
      near(result(&app).area, PI * (28.0 - expected).powi(2));
    }
    for tool in [Tool::Diameter, Tool::Radius] {
      app.measurements.set_tool(tool);
      let scale = ViewTransform::new(0.5, Pos2::ZERO);
      let other = scale.world_to_screen(Point::new(28.0 - expected, 0.0));
      assert_eq!(
        app
          .measurements
          .hover_round(&app.items, scale, other, app.visible_selection())
          .unwrap()
          .item,
        1 - index
      );
      let pointer = scale.world_to_screen(Point::new(14.0, 0.0));
      let hover = app
        .measurements
        .hover_round(&app.items, scale, pointer, app.visible_selection())
        .unwrap();
      assert_eq!(hover.item, index);
      app.measurement_click(scale, pointer);
      click(&mut app, 120.0, 120.0);
      let last = app.measurements.completed.last().unwrap();
      assert_eq!(last.item, index);
      near(
        last.value(),
        expected * if tool == Tool::Diameter { 2.0 } else { 1.0 },
      );
      click(&mut app, 28.0 - expected, 0.0);
      click(&mut app, 120.0, 120.0);
      assert_eq!(app.measurements.completed.last().unwrap().item, 1 - index);
    }
  }
}

#[test]
fn measurement_selected_geometry_matches_hover_and_allows_target_change() {
  assert_radius_selection(
    &shape("ring.dxf", |d| circle(d, 0.0, 0.0, 8.0, 0.0)),
    &shape("ring.dxf", |d| circle(d, 0.0, 0.0, 20.0, 0.0)),
  );
}

fn assert_overlaid_lines(plate: DrawingItem) {
  let mut app = app_with(vec![plate], Some(0));
  click(&mut app, 50.0, 50.0);
  no_preview(&app);
  assert_eq!(
    app.measurements.pending_elevation().unwrap().1.levels,
    [0.0, 10.0]
  );
  for choice in [
    RegionElevation::Projection,
    RegionElevation::Level(0.0),
    RegionElevation::Level(10.0),
  ] {
    choose(&mut app, choice);
    no_preview(&app);
    assert!(app.measurements.notice.is_some());
  }
  app.measurements.cancel();
  assert!(!app.measurements.has_draft());
  app.measurements.set_region_mode(&app.items, true);
  click(&mut app, 50.0, 50.0);
  click(&mut app, 0.0, 0.0);
  near(result(&app).area, 10_000.0);
  assert!(result(&app).contour_only);
}

#[test]
fn region_level_confirmation_cannot_suppress_a_real_open_cut() {
  assert_overlaid_lines(shape("lines.dxf", |d| {
    square(d, 0.0, 0.0, 100.0, 0.0);
    for z in [0.0, 10.0] {
      line(d, (10.0, 10.0), (30.0, 10.0), z);
    }
  }));
}

fn assert_slits(plate: DrawingItem) {
  let mut app = app_with(vec![plate], Some(0));
  click(&mut app, 10.0, 10.0);
  click(&mut app, 130.0, 130.0);
  let region = result(&app);
  near(region.area, 10_000.0 - PI * 25.0);
  near(region.perimeter, 402.0 + PI * 10.0);
  assert_eq!(
    (region.holes, region.slit_count, region.slit_length),
    (1, 2, 2.0)
  );
}

fn assert_rings(plate: DrawingItem) {
  let mut app = app_with(vec![plate], Some(0));
  for (mode, area, perimeter, holes) in [(false, 304.0, 64.0, 1), (true, 4.0, 4.0, 0)] {
    app.measurements.set_region_mode(&app.items, mode);
    click(&mut app, 0.0, 0.0);
    click(&mut app, 50.0, 0.0);
    let r = result(&app);
    near(r.area, area * PI);
    near(r.perimeter, perimeter * PI);
    assert_eq!(r.holes, holes);
    assert_eq!(r.contour_only, mode);
  }
}

#[test]
fn region_genuine_slits_and_islands_keep_independent_meaning() {
  assert_slits(shape("slits.dxf", |d| {
    square(d, 0.0, 0.0, 100.0, 0.0);
    circle(d, 50.0, 50.0, 5.0, 0.0);
    line(d, (0.0, 45.0), (1.0, 45.0), 0.0);
    line(d, (100.0, 45.0), (99.0, 45.0), 0.0);
  }));
  assert_rings(shape("rings.dxf", |d| {
    for radius in [20.0, 10.0, 2.0] {
      circle(d, 0.0, 0.0, radius, 0.0);
    }
  }));
}

#[test]
fn region_uses_source_units_for_level_tolerance_and_not_canvas_scale() {
  for (z, mixed) in [(0.0003, false), (0.0004, true)] {
    let mut item = shape("inch.dxf", |d| {
      d.header.default_drawing_units = Units::Inches;
      square(d, 0.0, 0.0, 1.0, 0.0);
      circle(d, 0.5, 0.5, 0.2, z);
    });
    item.scale = 5.0;
    item.rotation = crate::geometry::Rotation::new(0.45);
    let point = item.world_point(Point::new(0.5, 0.5));
    let mut app = app_with(vec![item], Some(0));
    click(&mut app, point.x, point.y);
    assert_eq!(app.measurements.pending_elevation().is_some(), mixed);
    if mixed {
      choose(&mut app, RegionElevation::Level(z));
      click(&mut app, 0.0, 0.0);
      near(result(&app).area, 0.04 * PI);
      assert!(
        app.measurements.completed[0]
          .text(&app.items[0])
          .contains("Z = 0,01016 мм")
      );
    } else {
      click(&mut app, 0.0, 0.0);
      near(result(&app).area, 1.0 - 0.04 * PI);
    }
  }
}

#[test]
fn region_varying_z_offers_projection_but_no_fabricated_flat_level() {
  let item = shape("tilted.dxf", |d| {
    d.add_entity(Entity::new(EntityType::Circle(Circle {
      radius: 20.0,
      normal: dxf::Vector::new(0.0, 0.6, 0.8),
      ..Default::default()
    })));
  });
  let mut app = app_with(vec![item], Some(0));
  click(&mut app, 0.0, 0.0);
  let choices = app.measurements.pending_elevation().unwrap().1;
  assert!(choices.levels.is_empty() && choices.varying);
  no_preview(&app);
  choose(&mut app, RegionElevation::Projection);
  click(&mut app, 50.0, 50.0);
  assert_eq!(result(&app).elevation, RegionElevation::Projection);
  assert!(result(&app).approximate);
  assert!((result(&app).area / (320.0 * PI) - 1.0).abs() < 0.001);
}

#[test]
#[ignore = "Нужна локальная папка примеров DXF_AUDIT_FIXTURES"]
fn region_audit_overlays_heights_slits_and_rings() {
  let base = PathBuf::from(std::env::var_os("DXF_AUDIT_FIXTURES").unwrap());
  let load = |file: &str| crate::dxf_import::load_dxf(&base.join(file)).unwrap();
  assert_levels(load("03-levels.dxf"));
  assert_empty_bounds(&load("05-square.dxf"), &load("05-corners.dxf"));
  assert_overlaid_lines(load("07-duplicate-z.dxf"));
  assert_slits(load("10-slits.dxf"));
  assert_radius_selection(&load("15-radius08.dxf"), &load("15-radius20.dxf"));
  assert_unsafe_above_valid(load("25-touch.dxf"));
  assert_rings(load("33-rings.dxf"));
}

fn frame(
  app: &mut DxfCanvasApp,
  ctx: &egui::Context,
  events: Vec<egui::Event>,
) -> egui::FullOutput {
  let mut output = ctx.run_ui(
    egui::RawInput {
      screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(980.0, 720.0))),
      events,
      ..Default::default()
    },
    |ui| {
      app.handle_shortcuts_and_drop(ctx);
      app.show_toolbar(ui);
      app.show_status(ui);
      egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ui, |ui| app.draw_canvas(ui));
      crate::measurement_ui::show_elevation_choice(ctx, &app.items, &mut app.measurements);
    },
  );
  output.textures_delta.clear();
  output
}

fn press(app: &mut DxfCanvasApp, ctx: &egui::Context, button: Option<&str>) {
  frame(app, ctx, vec![]);
  let output = frame(app, ctx, vec![]);
  let pos = if let Some(label) = button {
    output
      .shapes
      .iter()
      .rev()
      .find_map(|shape| match &shape.shape {
        egui::Shape::Text(text) if text.galley.text() == label => {
          Some(text.pos + text.galley.size() * 0.5)
        }
        _ => None,
      })
      .unwrap_or_else(|| panic!("Нет кнопки «{label}»"))
  } else {
    Pos2::new(490.0, 400.0)
  };
  for pressed in [true, false] {
    frame(
      app,
      ctx,
      vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {
          pos,
          button: PointerButton::Primary,
          pressed,
          modifiers: Modifiers::NONE,
        },
      ],
    );
  }
}

#[test]
fn measurement_ui_open_plate_requires_other_file_button_in_both_modes() {
  for contour_only in [false, true] {
    let context = egui::Context::default();
    configure_fonts_and_style(&context);
    let mut app = app_with(
      vec![
        broken_plate(0.02, false, Units::Millimeters),
        shape("valid.dxf", |d| square(d, 0., 0., 80., 0.)),
      ],
      Some(0),
    );
    app.view_center = Point::new(40., 40.);
    app.zoom = 4.;
    if contour_only {
      press(&mut app, &context, Some("Отдельный контур"));
    }
    press(&mut app, &context, None);
    no_preview(&app);
    assert_eq!(app.measurements.region_target(), Some((0, 2)));
    let warning = frame(&mut app, &context, vec![]);
    assert!(warning.shapes.iter().any(|shape| {
      matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text().contains("Возможен разрыв"))
    }));
    press(&mut app, &context, Some("Другой файл"));
    assert!(app.measurements.completed.is_empty());
    assert!(app.measurements.notice.is_none());
    assert_eq!(app.measurements.region_target(), Some((1, 2)));
    press(&mut app, &context, None);
    near(result(&app).area, 6400.);
    assert_eq!(result(&app).contour_only, contour_only);
    assert_eq!(app.measurements.completed[0].item, 1);
  }
}

#[test]
fn measurement_ui_dialog_does_not_place_labels_and_mode_switch_keeps_the_hit() {
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  let mut app = app_with(
    vec![
      shape("plate.dxf", |d| {
        square(d, 0.0, 0.0, 100.0, 0.0);
        circle(d, 50.0, 50.0, 20.0, 10.0);
      }),
      shape("plate.dxf", |d| circle(d, 50.0, 50.0, 40.0, 0.0)),
    ],
    Some(0),
  );
  app.view_center = Point::new(50.0, 50.0);
  app.zoom = 4.0;
  press(&mut app, &context, None);
  no_preview(&app);
  press(&mut app, &context, Some("Отмена"));
  assert!(!app.measurements.has_draft());
  assert_eq!(app.measurements.tool, Tool::Region);
  for (key, modifiers) in [
    (egui::Key::Escape, Modifiers::NONE),
    (egui::Key::Z, Modifiers::CTRL),
  ] {
    press(&mut app, &context, None);
    assert!(app.measurements.pending_elevation().is_some());
    for pressed in [true, false] {
      frame(
        &mut app,
        &context,
        vec![egui::Event::Key {
          key,
          physical_key: Some(key),
          pressed,
          repeat: false,
          modifiers,
        }],
      );
    }
    assert!(!app.measurements.has_draft());
    assert_eq!(app.measurements.tool, Tool::Region);
    no_preview(&app);
  }
  press(&mut app, &context, None);
  press(&mut app, &context, Some("Другой файл"));
  assert_eq!(app.measurements.region_target(), Some((1, 2)));
  assert!(app.measurements.pending_elevation().is_none());
  press(&mut app, &context, Some("Другой файл"));
  assert_eq!(app.measurements.region_target(), Some((0, 2)));
  press(&mut app, &context, Some("Z = 0 мм"));
  assert!(app.measurements.pending_elevation().is_none());
  assert!(app.measurements.completed.is_empty());
  press(&mut app, &context, Some("Отдельный контур"));
  assert!(app.measurements.contour_only && app.measurements.has_draft());
  assert!(app.measurements.completed.is_empty());
  let preview = app
    .measurements
    .preview(&app.items, view(), Pos2::ZERO)
    .unwrap();
  near(preview.value(), PI * 400.0);
  press(&mut app, &context, Some("Деталь с отверстиями"));
  assert!(app.measurements.pending_elevation().is_some());
  press(&mut app, &context, Some("Измерить общую проекцию XY"));
  assert!(app.measurements.completed.is_empty());
  press(&mut app, &context, None);
  assert_eq!(app.measurements.completed.len(), 1);
  near(result(&app).area, 10_000.0 - 400.0 * PI);
  assert_eq!(result(&app).elevation, RegionElevation::Projection);
  app.undo_active_tool();
  no_preview(&app);
}

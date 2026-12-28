use std::f64::consts::{PI, TAU};

use dxf::{
  Block, Point as Point3, Vector,
  entities::{Arc, Circle, Ellipse, Insert, Line},
  enums::{AcadVersion, Units},
};

use super::*;
use crate::{
  diagnostics::{IssueKind, analyze},
  planar::distance,
  region::{measure_contour, measure_region},
};

fn imported(entities: Vec<EntityType>, insert: Option<Insert>, units: Units) -> DrawingItem {
  let mut drawing = Drawing::new();
  drawing.header.version = AcadVersion::R2000;
  drawing.header.default_drawing_units = units;
  if let Some(insert) = insert {
    drawing.add_block(Block {
      name: insert.name.clone(),
      entities: entities.into_iter().map(Entity::new).collect(),
      ..Default::default()
    });
    drawing.add_entity(Entity::new(EntityType::Insert(insert)));
  } else {
    for entity in entities {
      drawing.add_entity(Entity::new(entity));
    }
  }
  let folder = tempfile::tempdir().unwrap();
  let path = folder.path().join("projection.dxf");
  drawing.save_file(&path).unwrap();
  load_dxf(&path).unwrap()
}

fn tilted() -> Insert {
  Insert {
    name: "Slope".into(),
    extrusion_direction: Vector::new(0.0, 0.6, 0.8),
    ..Default::default()
  }
}

fn ellipse(major: f64, ratio: f64, end: f64) -> EntityType {
  EntityType::Ellipse(Ellipse {
    major_axis: Vector::new(major, 0.0, 0.0),
    minor_axis_ratio: ratio,
    end_parameter: end,
    ..Default::default()
  })
}

fn path(item: &DrawingItem, index: usize) -> (&[Point], &[MeasureCurve]) {
  let Primitive::Path { points, curves, .. } = &item.primitives[index] else {
    panic!("Ожидался контур");
  };
  (points, curves)
}

fn near(a: Point, b: Point) {
  assert!(distance(a, b) < 1e-8, "{a:?} вместо {b:?}");
}

fn assert_tilted_lines(item: &DrawingItem) {
  for (index, y, z) in [(0, 0.0, 0.0), (1, 30.0, 40.0)] {
    let (points, curves) = path(item, index);
    let [MeasureCurve::Line { start, end }] = curves else {
      panic!("Ожидалась прямая");
    };
    near(*start, point(0.0, y));
    near(*end, point(-100.0, y));
    assert_eq!(points, [*start, *end]);
    let object = &item.appearance.elevations[index];
    near(object.bounds.center(), point(-50.0, y));
    let range = object.range.unwrap();
    assert_eq!((range.min, range.max), (z, z));
  }
  assert_eq!(analyze(item).count(IssueKind::Duplicate), 0);
}

#[test]
fn elevation_tilted_insert_separates_parallel_lines_in_projection() {
  let lines = [0.0, 50.0].map(|z| {
    EntityType::Line(Line::new(
      Point3::new(0.0, 0.0, z),
      Point3::new(100.0, 0.0, z),
    ))
  });
  assert_tilted_lines(&imported(lines.into(), Some(tilted()), Units::Millimeters));
}

#[test]
fn elevation_nested_tilts_keep_block_origin_array_rotation_and_mirrored_arc() {
  let mut drawing = Drawing::new();
  drawing.add_block(Block {
    name: "Inner".into(),
    base_point: Point3::new(2.0, 3.0, 4.0),
    entities: vec![Entity::new(EntityType::Arc(Arc {
      center: Point3::new(3.0, 4.0, 6.0),
      radius: 2.0,
      start_angle: 0.0,
      end_angle: 90.0,
      ..Default::default()
    }))],
    ..Default::default()
  });
  drawing.add_block(Block {
    name: "Slope".into(),
    entities: vec![Entity::new(EntityType::Insert(Insert {
      name: "Inner".into(),
      location: Point3::new(10.0, 20.0, 30.0),
      rotation: 90.0,
      x_scale_factor: -2.0,
      y_scale_factor: 2.0,
      z_scale_factor: -4.0,
      row_count: 2,
      row_spacing: 5.0,
      column_count: 2,
      column_spacing: 7.0,
      ..tilted()
    }))],
    ..Default::default()
  });
  drawing.add_entity(Entity::new(EntityType::Insert(tilted())));
  let (geometry, scene, unsupported) = crate::dxf_scene::extract(&drawing, &Default::default());
  assert_eq!((geometry.len(), unsupported), (4, 0));
  // Два одинаковых наклона вокруг оси X здесь взаимно компенсируются.
  for (index, primitive) in geometry.iter().enumerate() {
    let x = 8.0 - (index / 2) as f64 * 5.0;
    let y = 18.0 + (index % 2) as f64 * 7.0;
    let Primitive::Path { curves, points, .. } = primitive else {
      panic!()
    };
    let [MeasureCurve::Round(arc)] = curves.as_slice() else {
      panic!("После компенсации наклона должна остаться точная дуга");
    };
    near(arc.center, point(x, y));
    assert!(!arc.approximate);
    assert!((arc.radius - 4.0).abs() < 1e-9);
    assert!((arc.sweep + PI / 2.0).abs() < 1e-9);
    near(points[0], point(x, y - 4.0));
    near(*points.last().unwrap(), point(x - 4.0, y));
    near(scene.source_curves[&index].nodes[2].0, arc.center);
    let z = scene.elevations[index].range.unwrap();
    assert!((z.min - 22.0).abs() < 1e-9 && (z.max - 22.0).abs() < 1e-9);
  }
}

#[test]
fn elevation_projected_circle_and_spatial_ellipse_use_their_own_centers_and_axes() {
  let item = imported(
    vec![
      EntityType::Circle(Circle {
        center: Point3::new(10.0, 0.0, 50.0),
        radius: 5.0,
        ..Default::default()
      }),
      EntityType::Ellipse(Ellipse {
        center: Point3::new(30.0, 0.0, 50.0),
        major_axis: Vector::new(0.0, 0.0, 10.0),
        normal: Vector::new(0.0, 1.0, 0.0),
        minor_axis_ratio: 0.5,
        ..Default::default()
      }),
    ],
    Some(tilted()),
    Units::Millimeters,
  );
  let (circle, curves) = path(&item, 0);
  assert!(matches!(
    curves,
    [MeasureCurve::Polyline { closed: true, .. }]
  ));
  near(circle[0], point(-15.0, 30.0));
  near(
    item.appearance.source_curves[&0].nodes[0].0,
    point(-10.0, 30.0),
  );
  let (ellipse, _) = path(&item, 1);
  near(ellipse[0], point(-30.0, 36.0));
  near(ellipse[ellipse.len() / 4], point(-35.0, 30.0));
  near(
    item.appearance.source_curves[&1].nodes[2].0,
    point(-30.0, 30.0),
  );
  let z = item.appearance.elevations[1].range.unwrap();
  assert_eq!((z.min, z.max), (32.0, 48.0));
}

fn assert_open_ellipse(item: &DrawingItem, index: usize, gap: f64, center: Point) {
  let (points, curves) = path(item, index);
  let actual = distance(points[0], *points.last().unwrap()) * item.units.factor();
  assert!(
    (actual - gap).abs() < 1e-7,
    "Зазор {actual} мм вместо {gap} мм"
  );
  assert!(matches!(
    curves,
    [MeasureCurve::Polyline { closed: false, .. }]
  ));
  let source = &item.appearance.source_curves[&index];
  assert!(!source.closed && source.seam().is_none());
  near(source.nodes[0].0, points[0]);
  near(source.nodes[1].0, *points.last().unwrap());
  assert!(measure_contour(item, center).is_err());
  assert!(measure_region(item, center).is_err());
}

#[test]
fn elevation_tilt_compensated_by_scaling_does_not_create_a_flat_hole() {
  let insert = Insert {
    y_scale_factor: 1.25,
    ..tilted()
  };
  let item = imported(
    vec![EntityType::Circle(Circle {
      radius: 1000.0,
      ..Default::default()
    })],
    Some(insert),
    Units::Millimeters,
  );
  let z = item.appearance.elevations[0].range.unwrap();
  assert_eq!((z.min, z.max), (-750.0, 750.0));
  assert!(matches!(
    path(&item, 0).1,
    [MeasureCurve::Polyline { closed: true, .. }]
  ));
}

#[test]
fn ellipse_from_polyline_arcs_preserves_area_direction_and_original_vertices() {
  for classic in [false, true] {
    for sign in [-1.0, 1.0] {
      for (units, radius, scale) in [
        (Units::Millimeters, 500.0, 2.0),
        (Units::Inches, 500.0 / 25.4, -2.0),
      ] {
        let insert = Insert {
          name: "Halves".into(),
          x_scale_factor: scale,
          ..Default::default()
        };
        let item = imported(polyline_halves(classic, sign, radius), Some(insert), units);
        let result = measure_region(&item, Point::default()).unwrap();
        let area = result.area * item.units.factor().powi(2);
        assert!(
          (area / (PI * 1000.0 * 500.0) - 1.0).abs() <= 0.0001,
          "S = {area}"
        );
        assert!(result.approximate);
        for index in 0..2 {
          let (points, curves) = path(&item, index);
          let [
            MeasureCurve::Polyline {
              points: measured,
              closed: false,
            },
          ] = curves
          else {
            panic!("Ожидалась проекция дуги полилинии");
          };
          assert_eq!(points, measured);
          let source = &item.appearance.source_curves[&index];
          assert_eq!(source.nodes.len(), 2);
          assert_eq!(source.arc_segments, [0]);
          assert_eq!(points.first(), Some(&source.nodes[0].0));
          assert_eq!(points.last(), Some(&source.nodes[1].0));
          assert_eq!(points.len(), 373);
          let side = if index == 0 { -1.0 } else { 1.0 };
          near(points[0], point(side * scale * radius, 0.0));
          near(points[points.len() / 2], point(0.0, side * sign * radius));
        }
      }
    }
  }
}

fn polyline_halves(classic: bool, sign: f64, radius: f64) -> Vec<EntityType> {
  [-radius, radius]
    .into_iter()
    .map(|x| {
      let vertices = [(x, sign), (-x, 0.0)];
      if classic {
        let mut drawing = Drawing::new();
        let mut poly = dxf::entities::Polyline::default();
        for (x, bulge) in vertices {
          poly.add_vertex(
            &mut drawing,
            dxf::entities::Vertex {
              location: Point3::new(x, 0.0, 0.0),
              bulge,
              ..Default::default()
            },
          );
        }
        EntityType::Polyline(poly)
      } else {
        EntityType::LwPolyline(dxf::entities::LwPolyline {
          vertices: vertices
            .into_iter()
            .map(|(x, bulge)| dxf::LwPolylineVertex {
              x,
              bulge,
              ..Default::default()
            })
            .collect(),
          ..Default::default()
        })
      }
    })
    .collect()
}

#[test]
fn planar_polyline_arcs_stay_exact_with_normal_display_sampling() {
  for classic in [false, true] {
    for sign in [-1.0, 1.0] {
      let item = imported(
        polyline_halves(classic, sign, 500.0),
        None,
        Units::Millimeters,
      );
      let result = measure_region(&item, Point::default()).unwrap();
      assert!((result.area - PI * 500.0 * 500.0).abs() < 1e-6);
      assert!(!result.approximate);
      let (points, curves) = path(&item, 0);
      let [MeasureCurve::Round(arc)] = curves else {
        panic!()
      };
      assert_eq!(arc.sweep, sign * PI);
      assert_eq!(points.len(), 37);
      assert_eq!(points[0], point(-500.0, 0.0));
      assert_eq!(points[36], point(500.0, 0.0));
    }
  }
}

#[test]
fn ellipse_from_nonuniform_circle_has_the_same_area_accuracy() {
  let insert = Insert {
    name: "Projected".into(),
    rotation: 32.0,
    x_scale_factor: -2.0,
    ..Default::default()
  };
  let item = imported(
    vec![EntityType::Circle(Circle {
      radius: 500.0,
      ..Default::default()
    })],
    Some(insert),
    Units::Millimeters,
  );
  assert!(item.appearance.source_curves[&0].seam().is_none());
  let result = measure_region(&item, Point::default()).unwrap();
  assert!(result.approximate);
  assert!((result.area / (PI * 1000.0 * 500.0) - 1.0).abs() <= 0.0001);
}

#[test]
fn elevation_spatial_vertices_and_control_points_are_projected_with_individual_z() {
  let mut drawing = Drawing::new();
  let mut poly = dxf::entities::Polyline {
    flags: 8,
    ..Default::default()
  };
  let control_points = vec![
    Point3::new(0.0, 0.0, 10.0),
    Point3::new(5.0, 0.0, 30.0),
    Point3::new(10.0, 0.0, 10.0),
  ];
  for p in &control_points {
    poly.add_vertex(
      &mut drawing,
      dxf::entities::Vertex {
        location: p.clone(),
        ..Default::default()
      },
    );
  }
  let item = imported(
    vec![
      EntityType::Polyline(poly),
      EntityType::Spline(dxf::entities::Spline {
        degree_of_curve: 2,
        control_points,
        knot_values: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        ..Default::default()
      }),
    ],
    Some(tilted()),
    Units::Millimeters,
  );
  for index in 0..2 {
    let (points, _) = path(&item, index);
    near(points[0], point(0.0, 6.0));
    near(*points.last().unwrap(), point(-10.0, 6.0));
    near(
      points[points.len() / 2],
      point(-5.0, if index == 0 { 18.0 } else { 12.0 }),
    );
    near(
      item.appearance.source_curves[&index].nodes[1].0,
      point(-5.0, 18.0),
    );
  }
}

#[test]
fn ellipse_tiny_angular_gap_at_large_scale_stays_open_and_bounded() {
  // Писатель DXF округляет параметры до 12 знаков, поэтому передаём числа напрямую.
  let mut drawing = Drawing::new();
  drawing.header.default_drawing_units = Units::Millimeters;
  drawing.add_entity(Entity::new(ellipse(1e12, 0.8, TAU - 1e-13)));
  drawing.add_entity(Entity::new(ellipse(1e12, 0.8, TAU + 1e-13)));
  let (geometry, appearance, _) = crate::dxf_scene::extract(&drawing, &Default::default());
  assert_eq!(geometry.len(), 2);
  for (index, primitive) in geometry.iter().enumerate() {
    let Primitive::Path { points, .. } = primitive else {
      panic!()
    };
    assert!(distance(points[0], *points.last().unwrap()) > 0.01);
    assert!(points[points.len() / 2].x < -0.99e12);
    assert!(appearance.source_curves[&index].seam().is_none());
    assert!(points.len() <= 2049);
  }
}

#[test]
fn ellipse_angular_limits_preserve_wrapped_arcs_and_rounded_full_turns() {
  for (start, end, closed) in [
    (0.7, 0.7 + TAU, true),
    (0.0, (TAU * 1e12).round() / 1e12, true),
    (0.0, TAU - 3e-13, true),
    (0.0, 1e-13, false),
    (1.5 * PI, 0.5 * PI, false),
    (0.5, 0.5 - 0.00008, false),
  ] {
    let mut drawing = Drawing::new();
    drawing.header.default_drawing_units = Units::Millimeters;
    drawing.add_entity(Entity::new(EntityType::Ellipse(Ellipse {
      major_axis: Vector::new(1000.0, 0.0, 0.0),
      normal: Vector::new(0.0, 0.0, -1.0),
      minor_axis_ratio: 0.8,
      start_parameter: start,
      end_parameter: end,
      ..Default::default()
    })));
    let (geometry, appearance, _) = crate::dxf_scene::extract(&drawing, &Default::default());
    let Primitive::Path { points, .. } = &geometry[0] else {
      panic!()
    };
    let at = |angle: f64| point(1000.0 * angle.cos(), -800.0 * angle.sin());
    near(points[0], at(start));
    near(*points.last().unwrap(), at(end));
    assert_eq!(appearance.source_curves[&0].seam().is_some(), closed);
    if start == 1.5 * PI {
      near(points[points.len() / 2], point(1000.0, 0.0));
    }
    if end == 1e-13 {
      assert!(points.iter().all(|p| p.x > 999.99));
    }
  }
}

#[test]
fn ellipse_gaps_above_tolerance_and_nearby_line_do_not_create_a_seam() {
  for (angle, nearby) in [(0.00008, false), (0.00012, false), (0.00008, true)] {
    let mut entities = vec![ellipse(1000.0, 0.8, TAU - angle)];
    if nearby {
      entities.push(EntityType::Line(Line::new(
        Point3::new(1000.0, -0.3, 0.0),
        Point3::new(1000.0, -0.064, 0.0),
      )));
    }
    let item = imported(entities, None, Units::Millimeters);
    assert_open_ellipse(&item, 0, 800.0 * angle, Point::default());
    assert_eq!(analyze(&item).count(IssueKind::OpenContour), 2);
  }
}

#[test]
fn ellipse_endpoints_keep_physical_gap_after_scaling_rotation_and_units() {
  for (units, scale, open) in [
    (Units::Millimeters, -1.249, false),
    (Units::Millimeters, -1.251, true),
    (Units::Inches, -1.249, true),
  ] {
    let insert = Insert {
      name: "Oval".into(),
      x_scale_factor: 2.0,
      y_scale_factor: scale,
      rotation: 90.0,
      ..Default::default()
    };
    let mut item = imported(
      vec![ellipse(125.0, 0.8, TAU - 0.00008)],
      Some(insert),
      units,
    );
    item.scale = 30.0;
    let (points, _) = path(&item, 0);
    assert!((distance(points[0], *points.last().unwrap()) - 0.008 * scale.abs()).abs() < 1e-8);
    assert!(item.appearance.source_curves[&0].seam().is_none());
    assert_eq!(
      analyze(&item).count(IssueKind::OpenContour),
      if open { 2 } else { 0 }
    );
    let result = measure_region(&item, Point::default());
    assert_eq!(result.is_err(), open);
    if let Ok(result) = result {
      assert!(result.approximate);
    }
  }
}

fn assert_full_ellipse(item: &DrawingItem) {
  let source = &item.appearance.source_curves[&0];
  assert!(source.closed && source.seam().is_some());
  let result = measure_region(item, Point::default()).unwrap();
  let expected = PI * 1000.0 * 500.0;
  assert!(
    (result.area / expected - 1.0).abs() <= 0.0001,
    "S = {}",
    result.area
  );
  assert!(result.approximate);
  assert_eq!(result.holes, 0);
  assert_eq!(analyze(item).count(IssueKind::OpenContour), 0);
}

#[test]
fn ellipse_manual_units_remeasure_area_and_length_without_densifying_small_curves() {
  let declared = imported(vec![ellipse(1.0, 0.5, TAU)], None, Units::Meters);
  let expected = measure_region(&declared, Point::default()).unwrap();
  for radius in [1.0, 0.2] {
    let mut item = imported(vec![ellipse(radius, 0.5, TAU)], None, Units::Unitless);
    let before = path(&item, 0).0.len();
    assert!(before <= 73);
    for code in [6, 4, 1, 0, 6] {
      item.set_units_keeping_center(LengthUnit::from_dxf_code(code));
      let result = measure_region(&item, Point::default()).unwrap();
      assert!(result.approximate);
      let area = result.area / radius.powi(2);
      let perimeter = result.perimeter / radius;
      assert!((area - PI * 0.5).abs() < 1e-9, "S = {area}");
      assert!((perimeter - 4.844224110274).abs() < 1e-8, "P = {perimeter}");
      assert!((area - expected.area).abs() < 1e-9);
      assert!((perimeter - expected.perimeter).abs() < 1e-8);
      assert_eq!(path(&item, 0).0.len(), before);
    }
  }
}

#[test]
fn ellipse_manual_units_smaller_scale_keeps_internal_samples_separate_from_real_ends() {
  for ratio in [0.5, 0.1] {
    let mut item = imported(vec![ellipse(1.0, ratio, TAU)], None, Units::Meters);
    let original = measure_region(&item, Point::default()).unwrap();
    item.set_units_keeping_center(LengthUnit::from_dxf_code(4));
    let metric = measure_region(&item, Point::default()).unwrap();
    assert_eq!(analyze(&item).count(IssueKind::Intersection), 0);
    assert!((metric.area - PI * ratio).abs() < 1e-9);
    assert!((metric.perimeter - original.perimeter).abs() < 1e-9);
  }
}

#[test]
fn ellipse_manual_units_never_hide_crossings_gaps_or_collapsed_projections() {
  use crate::region::{RegionElevation, RegionHit, pick_region};
  let mut crossed = imported(
    vec![
      ellipse(1.0, 0.5, TAU),
      EntityType::Line(Line::new(
        Point3::new(-2.0, 0.1, 0.0),
        Point3::new(2.0, 0.1, 0.0),
      )),
    ],
    None,
    Units::Meters,
  );
  crossed.set_units_keeping_center(LengthUnit::from_dxf_code(4));
  assert!(analyze(&crossed).count(IssueKind::Intersection) >= 2);
  assert!(measure_region(&crossed, Point::default()).is_err());
  let mut broken = imported(vec![ellipse(1.0, 0.5, TAU - 0.05)], None, Units::Meters);
  broken.set_units_keeping_center(LengthUnit::from_dxf_code(4));
  assert_eq!(analyze(&broken).count(IssueKind::OpenContour), 2);
  assert!(measure_region(&broken, Point::default()).is_err());
  let collapsed = imported(
    vec![EntityType::Ellipse(Ellipse {
      major_axis: Vector::new(1.0, 0.0, 0.0),
      minor_axis_ratio: 0.5,
      normal: Vector::new(0.0, 1.0, 0.0),
      ..Default::default()
    })],
    None,
    Units::Unitless,
  );
  assert!(!matches!(
    pick_region(
      &collapsed,
      Point::default(),
      false,
      RegionElevation::Projection
    ),
    Ok(Some(RegionHit::Ready(_)))
  ));
}

#[test]
fn ellipse_manual_units_match_a_semicircle_stretched_into_an_arc_plus_its_chord() {
  let mut item = imported(
    vec![
      ellipse(1.0, 0.5, PI),
      EntityType::Line(Line::new(
        Point3::new(-1.0, 0.0, 0.0),
        Point3::new(1.0, 0.0, 0.0),
      )),
    ],
    None,
    Units::Unitless,
  );
  item.set_units_keeping_center(LengthUnit::from_dxf_code(6));
  let region = measure_region(&item, point(0.0, 0.2)).unwrap();
  assert!((region.area - PI * 0.25).abs() < 1e-9);
  assert!((region.perimeter - (2.0 + 4.844224110274 / 2.0)).abs() < 1e-8);
}

#[test]
fn ellipse_manual_units_extreme_axes_do_not_swallow_an_angular_rounding_gap() {
  let mut item = imported(vec![ellipse(1e8, 0.8, TAU - 8e-13)], None, Units::Unitless);
  item.set_units_keeping_center(LengthUnit::from_dxf_code(6));
  let (points, _) = path(&item, 0);
  assert!(distance(points[0], *points.last().unwrap()) * item.units.factor() > 0.01);
  assert!(item.appearance.source_curves[&0].seam().is_none());
  assert!(measure_region(&item, Point::default()).is_err());
}

#[test]
fn ellipse_manual_units_measure_each_orientation_of_a_composite_boundary() {
  for classic in [true, false] {
    for sign in [1.0, -1.0] {
      let mut halves = polyline_halves(classic, sign, 0.5);
      // Обе дуги идут из левой вершины в правую. Вторая проходится против своей записи.
      halves[1] = polyline_halves(classic, -sign, 0.5).remove(0);
      let mut item = imported(
        halves,
        Some(Insert {
          name: "Oval".into(),
          rotation: 32.0,
          x_scale_factor: -2.0,
          ..Default::default()
        }),
        Units::Unitless,
      );
      item.set_units_keeping_center(LengthUnit::from_dxf_code(6));
      let result = measure_region(&item, Point::default()).unwrap();
      assert!(result.approximate);
      assert!((result.area - PI * 0.5).abs() < 1e-9, "S = {}", result.area);
      assert!((result.perimeter - 4.844224110274).abs() < 1e-8);
    }
  }
}

#[test]
fn ellipse_manual_units_measure_inclined_circle_only_as_a_projection() {
  use crate::region::{RegionElevation, RegionHit, pick_region};
  let mut item = imported(
    vec![EntityType::Circle(Circle {
      radius: 1.0,
      ..Default::default()
    })],
    Some(tilted()),
    Units::Unitless,
  );
  item.set_units_keeping_center(LengthUnit::from_dxf_code(6));
  assert!(measure_region(&item, Point::default()).is_err());
  let Some(RegionHit::Ready(result)) =
    pick_region(&item, Point::default(), false, RegionElevation::Projection).unwrap()
  else {
    panic!("Ожидалась площадь проекции")
  };
  assert!(result.approximate);
  assert!((result.area - PI * 0.8).abs() < 1e-9, "S = {}", result.area);
  assert!((result.perimeter - 5.672333577795).abs() < 1e-8);
}

#[test]
fn ellipse_manual_units_keep_true_arc_endpoints_and_use_physical_join_tolerance() {
  let mut item = imported(
    vec![ellipse(1.0, 0.8, TAU - 0.00008)],
    None,
    Units::Unitless,
  );
  let endpoints = item.appearance.source_curves[&0].nodes.clone();
  for code in [4, 6, 4, 6] {
    item.set_units_keeping_center(LengthUnit::from_dxf_code(code));
    assert_eq!(item.appearance.source_curves[&0].nodes, endpoints);
    assert!(item.appearance.source_curves[&0].seam().is_none());
    if code == 6 {
      assert_open_ellipse(&item, 0, 0.064, Point::default());
      assert_eq!(analyze(&item).count(IssueKind::OpenContour), 2);
    } else {
      assert!(measure_region(&item, Point::default()).unwrap().approximate);
      assert_eq!(analyze(&item).count(IssueKind::OpenContour), 0);
    }
  }
}

#[test]
fn ellipse_full_turn_preserves_area_and_small_ellipses_use_fewer_points() {
  let large = imported(vec![ellipse(1000.0, 0.5, TAU)], None, Units::Millimeters);
  assert_full_ellipse(&large);
  let small = imported(vec![ellipse(1.0, 0.5, TAU)], None, Units::Millimeters);
  assert!(path(&small, 0).0.len() <= 73);
  assert!(path(&small, 0).0.len() < path(&large, 0).0.len());
}

#[test]
#[ignore = "Нужны два проверочных эллипса DXF_ELLIPSE_FIXTURES"]
fn ellipse_manual_units_verify_desktop_examples() {
  let folder = PathBuf::from(std::env::var_os("DXF_ELLIPSE_FIXTURES").unwrap());
  for (file, code) in [("ellipse-unknown.dxf", 0), ("ellipse-m.dxf", 6)] {
    let mut item = load_dxf(&folder.join(file)).unwrap();
    assert_eq!(item.units.dxf_code(), code);
    item.set_units_keeping_center(LengthUnit::from_dxf_code(6));
    let region = measure_region(&item, Point::default()).unwrap();
    eprintln!(
      "{file} S = {:.12} м², P = {:.12} м, точек {}",
      region.area,
      region.perimeter,
      path(&item, 0).0.len()
    );
    assert!((region.area - PI * 0.5).abs() < 1e-9);
    assert!((region.perimeter - 4.844224110274).abs() < 1e-8);
    assert!(region.approximate);
  }
}

#[test]
#[ignore = "Нужен локальный план DXF_HEAVY_FIXTURE"]
fn ellipse_manual_units_heavy_plan_keeps_original_edge_count() {
  let path = PathBuf::from(std::env::var_os("DXF_HEAVY_FIXTURE").unwrap());
  let mut item = load_dxf(&path).unwrap();
  let counts = |item: &DrawingItem| {
    let edges = crate::planar::drawing_edges(item);
    let projected = item
      .appearance
      .source_curves
      .values()
      .map(|s| s.ellipses.len())
      .sum::<usize>();
    let points = item
      .primitives
      .iter()
      .map(|p| match p {
        Primitive::Point(_) => 1,
        Primitive::Path { points, .. } => points.len(),
      })
      .sum::<usize>();
    (edges.values.len(), edges.limited, projected, points)
  };
  let original = counts(&item);
  assert_eq!(item.primitives.len(), 113_151);
  item.set_units_keeping_center(LengthUnit::from_dxf_code(6));
  assert_eq!(counts(&item), original);
  eprintln!(
    "Участков {}, ограничение {}, эллиптических дуг {}, точек {}",
    original.0, original.1, original.2, original.3
  );
}

#[test]
#[ignore = "Нужна локальная папка примеров DXF_AUDIT_FIXTURES"]
fn audit_elevation_and_ellipse_cases() {
  let base = PathBuf::from(std::env::var_os("DXF_AUDIT_FIXTURES").unwrap());
  let load = |file: &str| load_dxf(&base.join(file)).unwrap();
  assert_tilted_lines(&load("06-tilted-block.dxf"));
  assert_full_ellipse(&load("17-ellipse.dxf"));
  for (name, gap) in [
    ("04-open-ellipse.dxf", 0.064),
    ("34-open-control.dxf", 0.096),
    ("38-nearby.dxf", 0.064),
  ] {
    assert_open_ellipse(&load(name), 0, gap, Point::default());
  }
  let offset = load("37-offset.dxf");
  assert_open_ellipse(&offset, 2, 0.064, point(1030.0, 1000.0));
  let region = measure_region(&offset, point(20.0, 20.0)).unwrap();
  assert!((region.area - (10_000.0 - 100.0 * PI)).abs() < 1e-6);
  let slits = load("10-slits.dxf");
  let region = measure_region(&slits, point(20.0, 20.0)).unwrap();
  assert_eq!((region.slit_count, region.slit_length), (2, 2.0));
  assert!((region.perimeter - (402.0 + 10.0 * PI)).abs() < 1e-6);
}

use crate::{
  diagnostics::{DiagnosticReport, IssueKind, Marker, analyze},
  geometry::{Point, ViewTransform},
};
use eframe::egui;

fn draw_report(item: &crate::geometry::DrawingItem, report: &DiagnosticReport) -> usize {
  let context = egui::Context::default();
  let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0));
  let bounds = item.placed_bounds();
  let scale = (900.0 / bounds.width()).min(600.0 / bounds.height()) as f32;
  let view = ViewTransform::centered(scale, rect.center(), bounds.center());
  let mut output = context.run_ui(
    egui::RawInput {
      screen_rect: Some(rect),
      ..Default::default()
    },
    |ui| {
      crate::diagnostics_ui::paint_report(ui.painter(), item, report, view, None);
    },
  );
  let commands = output.shapes.len();
  let meshes = context.tessellate(std::mem::take(&mut output.shapes), output.pixels_per_point);
  let vertices: usize = meshes
    .iter()
    .map(|p| match &p.primitive {
      egui::epaint::Primitive::Mesh(mesh) => mesh.vertices.len(),
      _ => 0,
    })
    .sum();
  output.textures_delta.clear();
  assert!(
    vertices < 1_000_000,
    "Подсветка перегружает видеопамять: {vertices} вершин"
  );
  commands
}

#[test]
fn dense_diagnostic_markers_do_not_create_unbounded_drawing_commands() {
  let item = crate::dxf_import::load_dxf(
    &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/measurement_demo.dxf"),
  )
  .unwrap();
  let mut report = DiagnosticReport::default();
  for _ in 0..20_000 {
    report.add(
      IssueKind::OpenContour,
      Marker::Point(Point::new(10.0, 10.0)),
      "Плотные диагностические маркеры".into(),
    );
  }
  report.prepare(&item, None);
  let commands = draw_report(&item, &report);
  assert!(
    commands < 100,
    "Неограниченная подсветка: {commands} команд отрисовки"
  );
}

#[test]
fn synthetic_ceiling_diagnostics_preserve_twenty_hexagons_and_r500() {
  use dxf::{
    Drawing,
    entities::{Circle, Entity, EntityType, LwPolyline},
    enums::{AcadVersion, Units},
  };
  let mut drawing = Drawing::new();
  drawing.header.version = AcadVersion::R2000;
  drawing.header.default_drawing_units = Units::Millimeters;
  let centers: Vec<_> = (0..20)
    .map(|i| Point::new((i % 5) as f64 * 400., (i / 5) as f64 * 400.))
    .collect();
  for center in &centers {
    let mut hexagon = LwPolyline::default();
    for vertex in 0..6 {
      let angle = vertex as f64 * std::f64::consts::TAU / 6.;
      hexagon.vertices.push(dxf::LwPolylineVertex {
        x: center.x + 150. * angle.cos(),
        y: center.y + 150. * angle.sin(),
        ..Default::default()
      });
    }
    hexagon.set_is_closed(true);
    drawing.add_entity(Entity::new(EntityType::LwPolyline(hexagon)));
  }
  drawing.add_entity(Entity::new(EntityType::Circle(Circle {
    center: dxf::Point::new(-1000., 0., 0.),
    radius: 500.,
    ..Default::default()
  })));
  let directory = tempfile::tempdir().unwrap();
  let path = directory.path().join("ceiling.dxf");
  drawing.save_file(&path).unwrap();
  let item = crate::dxf_import::load_dxf(&path).unwrap();
  assert!(analyze(&item).findings.is_empty());
  for center in centers {
    let measurement = crate::region::measure_contour(&item, center).unwrap();
    assert!((measurement.area - 1.5 * 3_f64.sqrt() * 150_f64.powi(2)).abs() < 1e-6);
    assert!((measurement.perimeter - 900.).abs() < 1e-6);
  }
  let circle = crate::region::measure_contour(&item, Point::new(-1000., 0.)).unwrap();
  assert!((circle.area - std::f64::consts::PI * 500_f64.powi(2)).abs() < 1e-6);
  assert!((circle.perimeter - std::f64::consts::TAU * 500.).abs() < 1e-6);
}

#[test]
#[ignore = "Нужен локальный DXF_HEAVY_FIXTURE; производственный чертёж не публикуется"]
fn heavy_reference_diagnostics_have_a_bounded_render_frame() {
  let path = std::env::var_os("DXF_HEAVY_FIXTURE").expect("Не задан DXF_HEAVY_FIXTURE");
  let before = std::fs::read(&path).unwrap();
  let started = std::time::Instant::now();
  let item = crate::dxf_import::load_dxf(std::path::Path::new(&path)).unwrap();
  let report = analyze(&item);
  let commands = draw_report(&item, &report);
  println!(
    "Элементов: {}; замечаний: {}; команд: {commands}; время: {:?}",
    item.primitives.len(),
    report.findings.len(),
    started.elapsed()
  );
  assert!(
    commands < 20_000,
    "Превышен безопасный объём подсветки: {commands}"
  );
  assert_eq!(before, std::fs::read(path).unwrap());
}

#[test]
#[ignore = "Нужен локальный DXF_HEAVY_FIXTURE с эталонным планом потолков"]
fn heavy_reference_groups_navigation_and_hidden_layers() {
  use crate::diagnostics::{DiagnosticSelection, DiagnosticsState};
  let path = std::env::var_os("DXF_HEAVY_FIXTURE").expect("Не задан DXF_HEAVY_FIXTURE");
  let mut item = crate::dxf_import::load_dxf(std::path::Path::new(&path)).unwrap();
  let mut state = DiagnosticsState::default();
  state.toggle(std::slice::from_ref(&item));
  let report = &state.reports[0];
  let total = report.findings.len();
  let touches = report
    .findings
    .iter()
    .filter(|finding| {
      finding.kind == IssueKind::Intersection
        && finding.detail.starts_with("Касание замкнутых контуров")
    })
    .count();
  println!(
    "Сообщений: {total}, из них касаний в вершине: {touches}, прежних: {}",
    total - touches
  );
  assert_eq!(item.primitives.len(), 113_151);
  // В исходном DXF на одно сообщение больше, чем в копии после преобразования DWG.
  assert!(matches!(total - touches, 436_758 | 436_759));
  assert!(report.limited && report.incomplete());
  assert!(report.file_marker(IssueKind::IncompleteGeometry));
  for kind in IssueKind::ALL {
    for (row, (original, _)) in report
      .findings
      .iter()
      .enumerate()
      .filter(|(_, f)| f.kind == kind)
      .enumerate()
    {
      assert_eq!(report.row(Some(kind), row), Some(original));
    }
  }
  let short = Some(IssueKind::ShortSegment);
  let mut owners = std::collections::HashSet::new();
  let mut sum = 0;
  let mut longest = 0;
  for row in 0..report.objects.count(short) {
    let members = report.objects.members(short, row);
    let owner = report.sources[members[0]].unwrap();
    assert!(owners.insert(owner));
    for (within, &original) in members.iter().enumerate() {
      assert!(matches!(report.findings[original].marker,
        Marker::Curve { primitive, .. } if primitive == owner));
      assert_eq!(report.objects.locate(short, original), Some((row, within)));
    }
    sum += members.len();
    longest = longest.max(members.len());
  }
  println!(
    "Коротких участков {sum}, объектов {}, максимум в группе {longest}",
    owners.len()
  );
  assert_eq!((sum, owners.len(), longest), (336_803, 1_866, 721));
  assert_eq!(report.filtered_count(short), sum);
  for finding in 0..total {
    assert!(state.navigate(true));
    assert_eq!(
      state.take_focus_request(),
      Some(DiagnosticSelection { item: 0, finding })
    );
  }
  assert_eq!(state.navigation_position(), (total, total));
  assert!(state.navigate(true));
  assert_eq!(state.navigation_position(), (1, total));
  state.set_filter(short);
  state.clear_selection();
  for row in 0..sum {
    let source = state.reports[0].row(short, row).unwrap();
    assert!(state.navigate(true));
    assert_eq!(state.selected.unwrap().finding, source);
  }
  assert_eq!(state.navigation_position(), (sum, sum));
  state.clear_selection();
  // В счётчик слоя также входят подписи и оформление. Для проверки выбираем
  // именно слой с наибольшим числом диагностированных коротких участков.
  let mut per_layer = vec![0usize; item.appearance.layers.len()];
  for finding in &state.reports[0].findings {
    if finding.kind == IssueKind::ShortSegment
      && let Marker::Curve { primitive, .. } = finding.marker
    {
      per_layer[item.appearance.styles[primitive].layer] += 1;
    }
  }
  let (layer, hidden) = per_layer
    .into_iter()
    .enumerate()
    .max_by_key(|(_, count)| *count)
    .unwrap();
  assert!(hidden > 0);
  let short = state.reports[0].count(IssueKind::ShortSegment);
  item.appearance.layers[layer].visible = false;
  state.set_filter(Some(IssueKind::ShortSegment));
  state.refresh(std::slice::from_ref(&item));
  let reduced = &state.reports[0];
  println!(
    "После скрытия слоя с {hidden} короткими участками: {} сообщений, неполная проверка: {}",
    reduced.findings.len(),
    reduced.incomplete()
  );
  assert!(reduced.findings.len() < total);
  assert!(reduced.count(IssueKind::ShortSegment) <= short - hidden);
  assert_eq!(
    state.navigation_position(),
    (0, reduced.count(IssueKind::ShortSegment))
  );
  assert!(state.take_focus_request().is_none());
  item.appearance.layers[layer].visible = true;
  state.refresh(std::slice::from_ref(&item));
  assert_eq!(state.reports[0].findings.len(), total);
  assert!(state.reports[0].limited);
}

#[test]
#[ignore = "Нужен локальный DXF_HEAVY_FIXTURE; производственный чертёж не публикуется"]
fn heavy_reference_individual_elements_have_area_and_perimeter() {
  use crate::geometry::{MeasureCurve, Primitive};
  let path = std::env::var_os("DXF_HEAVY_FIXTURE").expect("Не задан DXF_HEAVY_FIXTURE");
  let before = std::fs::read(&path).unwrap();
  let item = crate::dxf_import::load_dxf(std::path::Path::new(&path)).unwrap();
  let (index, round) = item
    .primitives
    .iter()
    .enumerate()
    .find_map(|(index, p)| {
      if !item.appearance.primitive_diagnostic(index) {
        return None;
      }
      let Primitive::Path { curves, .. } = p else {
        return None;
      };
      match curves.as_slice() {
        [MeasureCurve::Round(r)]
          if r.is_full() && !r.approximate && (r.radius - 500.0).abs() < 1e-7 =>
        {
          Some((index, *r))
        }
        _ => None,
      }
    })
    .expect("Не найдена контрольная окружность R500");
  let started = std::time::Instant::now();
  let result = crate::region::measure_contour(&item, round.center).unwrap();
  println!(
    "Контур {index}: центр {:?}, R = {}; S = {}; P = {}; время {:?}",
    round.center,
    round.radius,
    result.area,
    result.perimeter,
    started.elapsed()
  );
  assert!((result.area - std::f64::consts::PI * round.radius.powi(2)).abs() < 1e-5);
  assert!((result.perimeter - std::f64::consts::TAU * round.radius).abs() < 1e-5);
  assert_eq!(before, std::fs::read(path).unwrap());
}

#[test]
#[ignore = "Нужен локальный DXF_HEAVY_FIXTURE; производственный чертёж не публикуется"]
fn heavy_reference_hexagonal_ceiling_elements_are_measurable() {
  use crate::geometry::Primitive;
  let path = std::env::var_os("DXF_HEAVY_FIXTURE").expect("Не задан DXF_HEAVY_FIXTURE");
  let item = crate::dxf_import::load_dxf(std::path::Path::new(&path)).unwrap();
  let mut hexagons = Vec::new();
  let mut errors = Vec::new();
  for (index, primitive) in item.primitives.iter().enumerate() {
    let Primitive::Path { points, closed, .. } = primitive else {
      continue;
    };
    if !*closed || !item.appearance.primitive_visible(index) {
      continue;
    }
    let points = if points.len() == 7 && points[0] == points[6] {
      &points[..6]
    } else {
      &points[..]
    };
    if points.len() != 6 {
      continue;
    }
    let center = Point::new(
      points.iter().map(|p| p.x).sum::<f64>() / 6.0,
      points.iter().map(|p| p.y).sum::<f64>() / 6.0,
    );
    let lengths: Vec<_> = (0..6)
      .map(|i| crate::planar::distance(points[i], points[(i + 1) % 6]))
      .collect();
    let low = lengths.iter().copied().fold(f64::INFINITY, f64::min);
    let high = lengths.iter().copied().fold(0.0, f64::max);
    if low < 100.0 || high / low > 1.01 {
      continue;
    }
    hexagons.push((index, points, center, lengths[0]));
  }
  let checked = 20;
  assert!(
    hexagons.len() >= checked,
    "Найдено менее 20 контрольных шестиугольников"
  );
  let started = std::time::Instant::now();
  for &(index, _, pick, _) in hexagons.iter().take(checked) {
    // В чертеже есть вложенные шестиугольники. Независимо находим меньший по шести полуплоскостям.
    let expected_side = hexagons
      .iter()
      .filter(|(_, points, _, _)| {
        let crosses: Vec<_> = (0..6)
          .map(|i| {
            let a = points[i];
            let b = points[(i + 1) % 6];
            (b.x - a.x) * (pick.y - a.y) - (b.y - a.y) * (pick.x - a.x)
          })
          .collect();
        crosses.iter().all(|v| *v >= -1e-6) || crosses.iter().all(|v| *v <= 1e-6)
      })
      .map(|(_, _, _, side)| *side)
      .min_by(f64::total_cmp)
      .unwrap();
    match crate::region::measure_contour(&item, pick) {
      Ok(result) => {
        let expected = 3.0 * 3.0_f64.sqrt() / 2.0 * expected_side.powi(2);
        if (result.area - expected).abs() > expected * 0.00001 {
          errors.push(format!(
            "{index}: неверная площадь {} вместо {expected}",
            result.area
          ));
        }
        let perimeter = expected_side * 6.0;
        if (result.perimeter - perimeter).abs() >= perimeter * 0.00001 {
          errors.push(format!(
            "{index}: неверный периметр {} вместо {perimeter}; точка {pick:?}",
            result.perimeter
          ));
        }
      }
      Err(error) => errors.push(format!(
        "{index}, центр {pick:?}, диагностический {}: {error}",
        item.appearance.primitive_diagnostic(index)
      )),
    }
  }
  println!(
    "Проверено шестиугольников: {checked}, отказов: {}; время расчётов {:?}",
    errors.len(),
    started.elapsed()
  );
  assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
#[ignore = "Нужен локальный DXF_HEAVY_FIXTURE, время зависит от компьютера"]
fn heavy_reference_checks_performance() {
  use std::time::Instant;
  let path = std::env::var_os("DXF_HEAVY_FIXTURE").expect("Не задан DXF_HEAVY_FIXTURE");
  let item = crate::dxf_import::load_dxf(std::path::Path::new(&path)).unwrap();
  let mut state = crate::diagnostics::DiagnosticsState::default();
  let started = Instant::now();
  state.toggle(std::slice::from_ref(&item));
  let report = &state.reports[0];
  println!(
    "Анализ {:?}, элементов {}, замечаний {}",
    started.elapsed(),
    item.primitives.len(),
    report.findings.len()
  );
  for kind in IssueKind::ALL {
    println!("  {kind:?} {}", report.count(kind));
  }
  let context = egui::Context::default();
  let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 820.));
  let bounds = item.placed_bounds();
  let scale = (980. / bounds.width()).min(750. / bounds.height()) as f32;
  let view = ViewTransform::centered(scale, egui::pos2(490., 410.), bounds.center());
  let filter = Some(IssueKind::ShortSegment);
  let largest = (0..report.objects.count(filter))
    .map(|row| report.objects.members(filter, row))
    .max_by_key(|group| group.len())
    .unwrap();
  let middle = largest[largest.len() / 2];
  // Повторяем замер 0.9.15 с подготовкой сеток на процессоре. Первые три кадра прогревают шрифты.
  for mode in [
    "чертёж",
    "подсветка",
    "панель",
    "вместе",
    "группы свёрнуты",
    "группа раскрыта",
  ] {
    if mode == "группы свёрнуты" {
      state.set_filter(filter);
    }
    if mode == "группа раскрыта" {
      assert!(state.select(0, middle));
    }
    let selected = state.selected.map(|selection| selection.finding);
    let mut times = Vec::new();
    for i in 0..15 {
      let started = Instant::now();
      let mut out = context.run_ui(
        egui::RawInput {
          screen_rect: Some(rect),
          ..Default::default()
        },
        |ui| {
          if matches!(mode, "чертёж" | "вместе") {
            crate::cad_render::paint(ui.painter(), &item, view);
          }
          if matches!(mode, "подсветка" | "вместе") {
            crate::diagnostics_ui::paint_report(ui.painter(), &item, &state.reports[0], view, None);
          }
          if matches!(
            mode,
            "панель" | "вместе" | "группы свёрнуты" | "группа раскрыта"
          ) {
            ui.set_width(280.);
            egui::ScrollArea::vertical().show(ui, |ui| {
              crate::diagnostics_ui::show_legend(ui, &mut state);
              crate::diagnostics_ui::show_file_report(
                ui,
                &state.reports[0],
                0,
                selected,
                state.filter,
              );
            });
          }
        },
      );
      out.textures_delta.clear();
      std::hint::black_box(context.tessellate(out.shapes, out.pixels_per_point));
      if i >= 3 {
        times.push(started.elapsed().as_secs_f64() * 1000.);
      }
    }
    times.sort_by(f64::total_cmp);
    println!(
      "{mode}: медиана {:.2} мс, максимум {:.2} мс",
      times[6], times[11]
    );
  }
}

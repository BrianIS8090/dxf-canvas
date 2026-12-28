use super::tests::{click_label, frame};
use super::*;
use crate::app::tests::focus_test_app;
use crate::diagnostics::CheckProfile;
use crate::geometry::LengthUnit;

fn example() -> DxfCanvasApp {
  let dir = tempfile::tempdir().unwrap();
  let path = dir.path().join("Пластина.dxf");
  std::fs::write(
    &path,
    concat!(
      "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1027\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n",
      "0\nSECTION\n2\nENTITIES\n",
      "0\nCIRCLE\n8\nCUT\n10\n0\n20\n0\n40\n50\n",
      "0\nCIRCLE\n8\nCUT\n10\n0\n20\n0\n40\n10\n",
      "0\nCIRCLE\n8\nCUT\n10\n200\n20\n0\n40\n50\n",
      "0\nCIRCLE\n8\nPAPER\n67\n1\n410\nСборка\n10\n0\n20\n0\n40\n20\n",
      "0\nENDSEC\n0\nEOF\n",
    ),
  )
  .unwrap();
  let mut app = focus_test_app();
  app.diagnostics.clear();
  app.items[0] = crate::dxf_import::load_dxf(&path).unwrap();
  app.recalculate_world_bounds();
  app
}

fn screen(app: &mut DxfCanvasApp, context: &egui::Context) -> Vec<String> {
  let _ = frame(app, context, 760.0, vec![]);
  frame(app, context, 760.0, vec![])
    .shapes
    .iter()
    .filter_map(|shape| {
      if let egui::Shape::Text(text) = &shape.shape {
        Some(text.galley.text().to_string())
      } else {
        None
      }
    })
    .collect()
}

fn region(app: &mut DxfCanvasApp, x: f64) {
  let view = ViewTransform::new(1.0, Pos2::ZERO);
  app.measurements.set_tool(Tool::Region);
  app.measurement_click(
    view,
    view.world_to_screen(app.items[0].world_point(Point::new(x, 0.0))),
  );
  app.measurement_click(view, Pos2::ZERO);
}

#[test]
fn inspector_switches_space_and_restores_only_its_measurements() {
  let mut app = example();
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  region(&mut app, 25.0);
  assert_eq!(app.measurements.completed.len(), 2);
  for (name, target, count) in [
    ("Модель", "Лист · Сборка", 1),
    ("Лист · Сборка", "Модель", 2),
  ] {
    click_label(&mut app, &context, 760.0, name);
    click_label(&mut app, &context, 760.0, target);
    assert_eq!(app.measurements.completed.len(), count);
  }
  assert_eq!(app.items[0].appearance.spaces.active, 0);
}

#[test]
fn inspector_units_require_consent_and_undo_recovers_both_spaces() {
  let mut app = example();
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  region(&mut app, 25.0);
  app.switch_space(0, 1).unwrap();
  region(&mut app, 10.0);
  let original = app.items[0].offset;
  for confirm in [false, true] {
    click_label(&mut app, &context, 760.0, "Единицы · мм");
    click_label(&mut app, &context, 760.0, "Дюймы");
    assert_eq!(app.items[0].units, LengthUnit::from_dxf_code(4));
    assert_eq!(app.measurements.completed.len(), 2);
    assert_eq!(app.dimensions_for_space(0, 0).count(), 1);
    click_label(
      &mut app,
      &context,
      760.0,
      if confirm {
        "Применить"
      } else {
        "Отмена"
      },
    );
  }
  assert_eq!(app.items[0].units, LengthUnit::from_dxf_code(1));
  assert_eq!(app.measurements.completed.len(), 1);
  assert_eq!(app.measurements.completed[0].item, 1);
  assert_eq!(app.dimensions_for_space(0, 0).count(), 0);
  click_label(&mut app, &context, 760.0, "Отменить");
  assert_eq!(app.items[0].units, LengthUnit::from_dxf_code(4));
  assert_eq!(app.items[0].offset, original);
  assert_eq!(app.measurements.completed.len(), 2);
  assert_eq!(app.dimensions_for_space(0, 0).count(), 1);
}

#[test]
fn inspector_check_profile_and_scope_trigger_a_new_report() {
  let mut app = example();
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  click_label(&mut app, &context, 760.0, "Проверка");
  click_label(&mut app, &context, 760.0, "План");
  assert_eq!(app.diagnostics.options.profile, CheckProfile::Plan);
  assert!(!app.checking.is_busy());
  click_label(&mut app, &context, 760.0, "Запустить проверку");
  assert!(app.checking.is_busy());
  assert!(app.diagnostics.enabled);
  app.checking.cancel();
  app.diagnostics.refresh(&app.items);
  click_label(&mut app, &context, 760.0, "Деталь");
  assert!(app.diagnostics.reports.is_empty());
  assert!(app.checking.is_busy());
  app.checking.cancel();
}

#[test]
fn inspector_shows_only_the_picked_detail_and_labels_the_cut_length() {
  let mut app = example();
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  click_label(&mut app, &context, 760.0, "Свойства");
  assert!(
    screen(&mut app, &context)
      .iter()
      .all(|s| !s.contains("мм²"))
  );
  click_label(&mut app, &context, 760.0, "Измерить область");
  assert_eq!(app.measurements.tool, Tool::Region);
  region(&mut app, 25.0);
  let text = screen(&mut app, &context).join("\n");
  assert!(
    text.contains("Последняя деталь") && text.contains("Длина реза"),
    "{text}"
  );
  assert!(
    text.contains("Отверстий 1") && text.contains("Прорезей 0"),
    "{text}"
  );
  assert!(text.contains("7 539") || text.contains("7539"), "{text}");
  assert!(!text.contains("15393"), "{text}");
}

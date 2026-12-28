use super::tests::{click_label, frame};
use super::*;
use crate::app::tests::focus_test_app;
use crate::diagnostics::CheckProfile;
use crate::geometry::LengthUnit;

fn example() -> DxfCanvasApp {
  plate(
    4,
    concat!(
      "0\nCIRCLE\n8\nCUT\n10\n0\n20\n0\n40\n50\n",
      "0\nCIRCLE\n8\nCUT\n10\n0\n20\n0\n40\n10\n",
      "0\nCIRCLE\n8\nCUT\n10\n200\n20\n0\n40\n50\n",
      "0\nCIRCLE\n8\nPAPER\n67\n1\n410\nСборка\n10\n0\n20\n0\n40\n20\n",
    ),
  )
}

fn plate(units: i16, entities: &str) -> DxfCanvasApp {
  let dir = tempfile::tempdir().unwrap();
  let path = dir.path().join("Пластина.dxf");
  std::fs::write(
    &path,
    format!("0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1027\n9\n$INSUNITS\n70\n{units}\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n{entities}0\nENDSEC\n0\nEOF\n"),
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
      .all(|s| !s.contains("Площадь S"))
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
  assert!(text.contains("0,00753982 м²"), "{text}");
  assert!(!text.contains("0,015393"), "{text}");
}

const LOW: Vec2 = Vec2::new(760.0, 520.0);

fn press(app: &mut DxfCanvasApp, context: &egui::Context, key: egui::Key, modifiers: Modifiers) {
  for pressed in [true, false] {
    let _ = tests::render(
      app,
      context,
      LOW,
      vec![
        egui::Event::ModifiersChanged(modifiers),
        egui::Event::Key {
          key,
          physical_key: Some(key),
          pressed,
          repeat: false,
          modifiers,
        },
      ],
      true,
    );
  }
}

#[test]
fn inspector_scope_stays_in_world_coordinates_until_explicit_update() {
  let mut app = example();
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  app.needs_fit = true;
  let click = |app: &mut DxfCanvasApp, label| tests::click_in(app, &context, LOW, label, true);
  click(&mut app, "Проверка");
  let view = app.workspace.current_view.unwrap();
  click(&mut app, "Область на экране");
  assert_eq!(app.diagnostics.options.area, Some(view));
  app.zoom *= 2.0;
  app.view_center.x += 7.0;
  let _ = tests::render(&mut app, &context, LOW, vec![], true);
  let zoomed = app.workspace.current_view.unwrap();
  assert_ne!(view, zoomed);
  assert_eq!(app.diagnostics.options.area, Some(view));
  click(&mut app, "Обновить область");
  assert_eq!(app.diagnostics.options.area, Some(zoomed));
  click(&mut app, "Целиком");
  assert_eq!(app.diagnostics.options.area, None);
  click(&mut app, "Все видимые файлы");
  click(&mut app, "2. target.dxf");
  assert_eq!(app.diagnostics.options.file, Some(1));
}

#[test]
fn inspector_unit_change_keeps_visible_pivot_and_rechecks_visible_layers() {
  let mut app = crate::app::visibility_tests::distant_hidden_app();
  app.items[0].rotation = crate::geometry::Rotation::new(0.49);
  app.items[0].scale = 1.35;
  let pivot = app.items[0].canvas_bounds().center();
  let before = app.items[0].world_point(pivot);
  let placement = app.items[0].offset;
  app.diagnostics.toggle(&app.items);
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  for label in ["Единицы · мм", "Дюймы", "Применить"] {
    tests::click_in(&mut app, &context, LOW, label, true);
  }
  assert_eq!(app.items[0].units.factor(), 25.4);
  assert_eq!(app.items[0].scale, 1.35);
  assert!(distance(before, app.items[0].world_point(pivot)) < 1e-7);
  assert!(app.diagnostics.reports.is_empty() && app.checking.is_busy());
  assert!(distance(before, app.world_bounds.unwrap().center()) < 1e-7);
  app.checking.cancel();
  app.undo_active_tool();
  assert!(app.checking.is_busy());
  assert_eq!(app.items[0].offset, placement);
  assert_eq!(app.items[0].units.factor(), 1.0);
  app.checking.cancel();
}

#[test]
fn inspector_keyboard_search_and_help_do_not_trigger_canvas_commands() {
  use egui::Key;
  let mut app = example();
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  let tools = [
    (Key::M, Tool::Align),
    (Key::V, Tool::Select),
    (Key::L, Tool::Linear),
    (Key::D, Tool::Diameter),
    (Key::R, Tool::Radius),
    (Key::G, Tool::Angle),
    (Key::A, Tool::Region),
  ];
  tests::click_in(&mut app, &context, LOW, "Найти файл по названию", true);
  let _ = tests::render(
    &mut app,
    &context,
    LOW,
    vec![egui::Event::Text("пластина".into())],
    true,
  );
  assert_eq!(app.workspace.file_filter, "пластина");
  for (key, _) in tools {
    press(&mut app, &context, key, Modifiers::NONE);
    assert_eq!(app.measurements.tool, Tool::Linear);
  }
  press(&mut app, &context, Key::Z, Modifiers::CTRL);
  assert_eq!(app.measurements.completed.len(), 1);
  press(&mut app, &context, Key::Escape, Modifiers::NONE);
  assert_eq!(app.measurements.tool, Tool::Linear);
  for (key, tool) in tools {
    press(&mut app, &context, key, Modifiers::NONE);
    assert_eq!(app.measurements.tool, tool);
  }
  press(&mut app, &context, Key::F1, Modifiers::NONE);
  assert!(app.workspace.help_open);
  press(&mut app, &context, Key::F1, Modifiers::NONE);
  assert!(!app.workspace.help_open);
  assert_eq!(app.measurements.tool, Tool::Region);
  press(&mut app, &context, Key::Escape, Modifiers::NONE);
  assert_eq!(app.measurements.tool, Tool::Select);
}

#[test]
fn inspector_project_menu_accessible_on_an_empty_canvas_in_each_theme() {
  for dark in [false, true] {
    let mut app = example();
    app.items.clear();
    app.measurements.clear();
    app.selected_item = None;
    let context = egui::Context::default();
    configure_fonts_and_style(&context);
    crate::theme::apply(&context, dark);
    tests::click_in(&mut app, &context, LOW, "Холст", true);
    let output = tests::render(&mut app, &context, LOW, vec![], true);
    for label in [
      "Открыть проект…",
      "Сохранить проект",
      "Сохранить проект как…",
      "Восстановить последний сеанс…",
    ] {
      let rect = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
          egui::Shape::Text(text) if text.galley.text() == label => {
            Some(Rect::from_min_size(text.pos, text.galley.size()))
          }
          _ => None,
        })
        .unwrap_or_else(|| panic!("В меню потерялась команда «{label}»"));
      assert!(
        rect.top() > 0.0 && rect.bottom() < LOW.y && rect.right() < LOW.x,
        "{label} — {rect:?}"
      );
    }
  }
}

#[test]
fn inspector_region_preview_and_projected_height_are_specific_to_the_active_file() {
  let mut app = example();
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  app.workspace.properties_open = true;
  app.measurements.set_tool(Tool::Region);
  app.measurement_click(ViewTransform::new(1.0, Pos2::ZERO), Pos2::new(25.0, 0.0));
  let preview = screen(&mut app, &context).join("\n");
  assert!(
    preview.contains("Выбранная деталь") && preview.contains("0,00753982 м²"),
    "{preview}"
  );
  app.measurement_click(ViewTransform::new(1.0, Pos2::ZERO), Pos2::ZERO);
  let crate::measurement::DimensionKind::Region(region) =
    &mut app.measurements.completed.last_mut().unwrap().kind
  else {
    panic!()
  };
  std::sync::Arc::make_mut(region).elevation = crate::region::RegionElevation::Projection;
  app.items[0].scale = 2.5;
  app.items[0].rotation = crate::geometry::Rotation::new(std::f64::consts::FRAC_PI_4);
  let recorded = screen(&mut app, &context).join("\n");
  assert!(
    recorded.contains("Общая проекция XY")
      && recorded.contains("0,00753982 м²")
      && recorded.contains("Поворот 45°"),
    "{recorded}"
  );
  app.selected_item = Some(1);
  assert!(
    !screen(&mut app, &context)
      .join("\n")
      .contains("0,00753982 м²")
  );
}

#[test]
fn inspector_region_units_match_canvas_for_square_hole_inch_and_slit() {
  let hole = concat!(
    "0\nLWPOLYLINE\n8\nCUT\n90\n4\n70\n1\n",
    "10\n-50\n20\n-50\n10\n50\n20\n-50\n10\n50\n20\n50\n10\n-50\n20\n50\n",
    "0\nCIRCLE\n8\nCUT\n10\n0\n20\n0\n40\n10\n",
  );
  let slit = concat!(
    "0\nLWPOLYLINE\n8\nCUT\n90\n4\n70\n1\n",
    "10\n0\n20\n-0.5\n10\n1\n20\n-0.5\n10\n1\n20\n0.5\n10\n0\n20\n0.5\n",
    "0\nLINE\n8\nCUT\n10\n0\n20\n0.1\n11\n0.2\n21\n0.1\n",
  );
  for (code, entities, x, area, length, slit_length) in [
    (4, hole, 25.0, "0,00968584 м²", "0,462832 м", None),
    (
      1,
      slit,
      0.25,
      "0,00064516 м²",
      "0,10668 м",
      Some("0,00508 м"),
    ),
    (
      0,
      slit,
      0.25,
      "1 ед. DXF²",
      "4,2 ед. DXF",
      Some("0,2 ед. DXF"),
    ),
  ] {
    let mut app = plate(code, entities);
    let context = egui::Context::default();
    configure_fonts_and_style(&context);
    app.workspace.properties_open = true;
    region(&mut app, x);
    let canvas = app
      .measurements
      .completed
      .last()
      .unwrap()
      .text(&app.items[0]);
    let props = screen(&mut app, &context).join("\n");
    for value in [Some(area), Some(length), slit_length]
      .into_iter()
      .flatten()
    {
      assert!(
        canvas.contains(value) && props.contains(value),
        "{value}\n{canvas}\n{props}"
      );
    }
  }
}

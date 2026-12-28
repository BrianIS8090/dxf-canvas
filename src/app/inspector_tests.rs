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
fn visible_layout_file_list_restores_all_hidden_layers_with_other_files_present() {
  let mut app = example();
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  app.items[0].offset = Point::new(93.0, -1.25);
  let offset = app.items[0].offset;
  app.change_layers(0, crate::cad_render::LayerChange::All(false));
  assert_eq!(app.visible_file_indices().collect::<Vec<_>>(), [1]);
  app.selected_item = Some(1);
  tests::click_in(&mut app, &context, LOW, "Открыть слои", true);
  assert!(app.workspace.tab == InspectorTab::Layers);
  assert_eq!(app.workspace.layer_owner, Some(0));
  tests::click_in(&mut app, &context, LOW, "Все", true);
  assert_eq!(app.visible_file_indices().collect::<Vec<_>>(), [0, 1]);
  assert_eq!(app.selected_item, Some(0));
  assert_eq!(app.items[0].offset, offset);
}

#[test]
fn visible_layout_properties_count_masks_and_dense_hatches_once_per_space() {
  let mask = "0\nWIPEOUT\n8\nAUX\n13\n1\n23\n1\n70\n1\n280\n0\n";
  let dense = concat!(
    "0\nHATCH\n8\nHATCH\n67\n1\n410\nШтриховка\n70\n0\n91\n1\n92\n2\n72\n0\n73\n1\n93\n4\n",
    "10\n0\n20\n0\n10\n100\n20\n0\n10\n100\n20\n10000\n10\n0\n20\n10000\n97\n0\n",
    "75\n0\n78\n1\n53\n0\n43\n0\n44\n0\n45\n0\n46\n0.01\n79\n0\n",
  );
  let mixed = concat!(
    "0\nLINE\n8\nCUT\n10\n0\n20\n0\n11\n10\n21\n100\n",
    "0\nTEXT\n8\nAUX\n10\n2\n20\n2\n40\n1\n1\nAUX\n",
    "0\nHATCH\n8\nHATCH\n70\n1\n91\n1\n92\n2\n72\n0\n73\n1\n93\n3\n10\n0\n20\n0\n10\n10\n20\n0\n10\n0\n20\n10\n97\n0\n75\n0\n76\n1\n98\n0\n"
  );
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  let mut app = plate(4, &format!("{mask}{mixed}{dense}"));
  app.workspace.properties_open = true;
  for (space, expected) in [(1, 1), (0, 4)] {
    app.switch_space(0, space).unwrap();
    let appearance = &app.items[0].appearance;
    assert_eq!(appearance.pattern_hatches.len(), space);
    assert_eq!(appearance.masks.len(), 1 - space);
    assert_eq!(appearance.draw_steps.len(), expected);
    assert_eq!(
      appearance
        .layers
        .iter()
        .map(|layer| layer.count)
        .sum::<usize>(),
      expected
    );
    let props = screen(&mut app, &context).join("\n");
    assert!(
      props.contains(&format!("Элементов {expected} ·")),
      "{props}"
    );
  }
}

#[test]
fn inspector_undo_space_restores_distant_model_view_and_prevents_empty_session() {
  let mut app = plate(
    4,
    concat!(
      "0\nLWPOLYLINE\n8\nCUT\n90\n4\n70\n1\n",
      "10\n1000000\n20\n0\n10\n1000100\n20\n0\n10\n1000100\n20\n100\n10\n1000000\n20\n100\n",
      "0\nCIRCLE\n8\nPAPER\n67\n1\n410\nСборка\n10\n0\n20\n0\n40\n10\n",
    ),
  );
  app.items.truncate(1);
  app.measurements.clear();
  app.measurements.set_tool(Tool::Select);
  app.view_center = Point::new(1_000_047.125, 56.05);
  app.zoom = 2.25;
  app.recalculate_world_bounds();
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  let previous = (app.view_center, app.zoom);
  for label in ["Модель", "Лист · Сборка"] {
    tests::click_in(&mut app, &context, LOW, label, true);
  }
  assert_eq!(app.items[0].appearance.spaces.active, 1);
  assert_eq!(app.view_center, Point::default());
  assert_ne!(app.zoom, previous.1);
  press(&mut app, &context, egui::Key::Z, Modifiers::CTRL);
  assert_eq!(app.items[0].appearance.spaces.active, 0);
  assert_eq!((app.view_center, app.zoom), previous);
  assert!(app.workspace.focus_bounds.is_none() && !app.needs_fit);
  let visible = app.workspace.current_view.unwrap();
  let bounds = app.items[0].world_bounds(app.items[0].canvas_bounds());
  assert!(visible.min.x < bounds.min.x && visible.max.x > bounds.max.x);
  assert!(visible.min.y < bounds.min.y && visible.max.y > bounds.max.y);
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
fn inspector_complete_toolbar_and_active_card_are_reachable_without_resizing() {
  for size in [LOW, Vec2::new(1280.0, 820.0)] {
    let mut app = example();
    let context = egui::Context::default();
    configure_fonts_and_style(&context);
    app.needs_fit = true;
    let click = |app: &mut DxfCanvasApp, label| tests::click_in(app, &context, size, label, true);
    let controls = |app: &mut DxfCanvasApp, labels: &[&str]| {
      let _ = tests::render(app, &context, size, vec![], true);
      let output = tests::render(app, &context, size, vec![], true);
      for &label in labels {
        let point = context
          .data_mut(|data| data.get_temp::<Rect>(egui::Id::new(("control", label))))
          .map(|rect| rect.center())
          .or_else(|| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
              egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.pos + text.galley.size() * 0.5)
              }
              _ => None,
            })
          })
          .unwrap_or_else(|| panic!("В окне {size:?} потерялась команда «{label}»"));
        assert!(
          Rect::from_min_size(Pos2::ZERO, size).contains(point),
          "{label} — {point:?}"
        );
        eprintln!("{size:?} · {label} — {point:?}");
      }
    };
    controls(
      &mut app,
      &[
        "Холст",
        "Добавить файлы",
        "Вписать всё",
        "Разложить",
        "Площадь",
        "Отменить",
        "Размеры: 1",
        "Боковая панель",
        "Проверить",
        "Файлы",
        "Слои",
        "Проверка",
        "Модель",
        "Свойства",
        "Единицы · мм",
      ],
    );
    click(&mut app, "Свойства");
    controls(&mut app, &["Измерить область"]);
    click(&mut app, "Измерить область");
    assert_eq!(app.measurements.tool, Tool::Region);
    click(&mut app, "Отдельный контур");
    assert!(app.measurements.contour_only);
    click(&mut app, "Выбор");
    assert_eq!(app.measurements.tool, Tool::Select);
    click(&mut app, "Проверка");
    controls(
      &mut app,
      &[
        "Деталь",
        "План",
        "Все видимые файлы",
        "Целиком",
        "Область на экране",
        "Запустить проверку",
      ],
    );
  }
}

#[test]
fn inspector_disabled_model_keeps_its_reason_and_never_replaces_a_sheet() {
  let mut app = plate(
    4,
    concat!(
      "0\nCIRCLE\n8\nPAPER\n67\n1\n410\nСборка\n10\n0\n20\n0\n40\n20\n",
      "0\nVIEWPORT\n67\n1\n410\nВид\n",
    ),
  );
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  assert_eq!(app.items[0].appearance.spaces.active, 1);
  click_label(&mut app, &context, 760.0, "Лист · Сборка");
  let menu = screen(&mut app, &context).join("\n");
  assert!(
    menu.contains("Модель · недоступна") && menu.contains("Лист · Вид · недоступен"),
    "{menu}"
  );
  click_label(&mut app, &context, 760.0, "Модель · недоступна");
  assert_eq!(app.items[0].appearance.spaces.active, 1);
  assert!(
    app.items[0].appearance.spaces.items[0]
      .warnings
      .iter()
      .any(|s| s.contains("геометрии"))
  );
}

#[test]
fn inspector_small_dimensions_and_missing_geometry_remain_legible() {
  let mut app = plate(
    4,
    concat!(
      "0\nLWPOLYLINE\n8\nCUT\n90\n4\n70\n1\n",
      "10\n0\n20\n0\n10\n0.02\n20\n0\n10\n0.02\n20\n100\n10\n0\n20\n100\n",
    ),
  );
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  let before = screen(&mut app, &context).join("\n");
  assert!(before.contains("0.02 × 100.0 мм"), "{before}");
  app.items[0].unsupported_entities = 2;
  app.workspace.properties_open = true;
  app.diagnostics.toggle(&app.items);
  app.diagnostics.options.area = Some(app.items[0].placed_bounds());
  app
    .diagnostics
    .set_filter(Some(crate::diagnostics::IssueKind::Duplicate));
  assert_eq!(app.diagnostics.navigation_position().1, 0);
  let count = app.diagnostics.reports[0].findings.len();
  assert!(count > 0);
  let text = screen(&mut app, &context).join("\n");
  assert!(
    text.contains(&format!("Проверка неполная · замечаний {count}")),
    "{text}"
  );
  assert!(
    text.contains("закреплённая область") && text.contains("Не показано сущностей"),
    "{text}"
  );
}

#[test]
fn inspector_dimension_menu_clears_and_restores_all_spaces_in_a_low_window() {
  let mut app = example();
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  region(&mut app, 25.0);
  app.switch_space(0, 1).unwrap();
  for label in ["Размеры: 1", "Убрать все размеры…", "Очистить"] {
    tests::click_in(&mut app, &context, LOW, label, true);
  }
  assert!(app.measurements.completed.is_empty());
  assert!(app.inactive_dimensions.is_empty());
  tests::click_in(&mut app, &context, LOW, "Отменить", true);
  assert_eq!(app.measurements.completed.len(), 1);
  assert_eq!(app.dimensions_for_space(0, 0).count(), 1);
  for label in ["Холст", "Очистить холст…"] {
    tests::click_in(&mut app, &context, LOW, label, true);
  }
  assert!(app.workspace.clear_target.is_some());
  press(&mut app, &context, egui::Key::Escape, Modifiers::NONE);
  assert!(app.workspace.clear_target.is_none());
  assert_eq!(app.items.len(), 2);
}

#[test]
fn inspector_card_and_check_fit_with_long_space_names_in_both_themes() {
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  for dark in [false, true] {
    crate::theme::apply(&context, dark);
    let mut app = example();
    app.switch_space(0, 1).unwrap();
    let long = "ОченьДлинноеНазваниеБезПробелов".repeat(8);
    app.items[0].name.clone_from(&long);
    app.items[0].appearance.spaces.items[1]
      .name
      .clone_from(&long);
    region(&mut app, 10.0);
    app.workspace.properties_open = true;
    app.diagnostics.toggle(&app.items);
    app.diagnostics.options.file = Some(0);
    for tab in [InspectorTab::Files, InspectorTab::Check] {
      for width in [240.0, 280.0, 440.0] {
        let mut used = 0.0;
        let mut output = context.run_ui(
          egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 1800.0))),
            ..Default::default()
          },
          |ui| {
            ui.set_width(width);
            if tab == InspectorTab::Check {
              app.check_panel(ui);
            } else {
              app.files_panel(ui);
            }
            used = ui.min_rect().width();
          },
        );
        output.textures_delta.clear();
        assert!(
          used <= width + 1.0,
          "Ширина {width} выросла до {used}, проверка {}, тема {dark}",
          tab == InspectorTab::Check
        );
      }
    }
  }
}

#[test]
fn inspector_layer_isolation_recovery_and_search_keys_work_at_minimum_size() {
  let mut app = crate::app::visibility_tests::distant_hidden_app();
  let context = egui::Context::default();
  configure_fonts_and_style(&context);
  let click = |app: &mut DxfCanvasApp, label| tests::click_in(app, &context, LOW, label, true);
  click(&mut app, "Слои");
  click(&mut app, "Поиск слоя");
  let _ = tests::render(
    &mut app,
    &context,
    LOW,
    vec![egui::Event::Text("CUT".into())],
    true,
  );
  assert_eq!(app.layer_filter, "CUT");
  press(&mut app, &context, egui::Key::A, Modifiers::NONE);
  assert_eq!(app.measurements.tool, Tool::Select);
  press(&mut app, &context, egui::Key::Escape, Modifiers::NONE);
  click(&mut app, "Только");
  assert!(app.items[0].appearance.layer_isolation.is_some());
  click(&mut app, "Выйти из изоляции слоя");
  assert!(app.items[0].appearance.layer_isolation.is_none());
  click(&mut app, "Ни одного");
  assert!(app.world_bounds.is_none());
  click(&mut app, "Боковая панель");
  click(&mut app, "Открыть слои");
  assert!(app.workspace.inspector_visible && app.workspace.tab == InspectorTab::Layers);
  click(&mut app, "Все");
  assert!(app.world_bounds.is_some());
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

use std::{
  fs,
  path::{Path, PathBuf},
  sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
  },
};

use super::{
  Job, Operation, Outcome, Prompt, Request,
  model::Workspace,
  storage::{self, Kind},
};
use crate::{
  app::{DxfCanvasApp, history::FileChange, tests::focus_test_app},
  cad_render::LayerChange,
  geometry::{LengthUnit, Point, Rotation, RoundCurve},
  measurement::{Dimension, DimensionKind, Tool},
  region::RegionElevation,
};
use eframe::egui::{self, Event, Key, Modifiers};

fn drawing(directory: &Path, subfolder: &str, radius: u32) -> PathBuf {
  let folder = directory.join(subfolder);
  fs::create_dir_all(&folder).unwrap();
  let path = folder.join("Пластина.dxf");
  fs::write(
    &path,
    format!(
      concat!(
        "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1027\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n",
        "0\nSECTION\n2\nENTITIES\n",
        "0\nCIRCLE\n8\nCUT\n10\n30\n20\n30\n40\n{}\n",
        "0\nLINE\n8\nAUX\n10\n0\n20\n50\n11\n30\n21\n50\n",
        "0\nCIRCLE\n8\nPAPER\n67\n1\n410\nФасад\n10\n50\n20\n50\n40\n10\n",
        "0\nENDSEC\n0\nEOF\n",
      ),
      radius
    ),
  )
  .unwrap();
  path
}

fn workspace(directory: &Path) -> DxfCanvasApp {
  let mut app = focus_test_app();
  app.diagnostics.clear();
  app.items = [
    drawing(directory, "Юг", 20),
    drawing(directory, "Север", 15),
  ]
  .into_iter()
  .map(|path| crate::dxf_import::load_dxf(&path).unwrap())
  .collect();
  app.items[0].units = LengthUnit::from_dxf_code(1);
  app.items[0].scale = 1.4;
  app.items[0].rotation = Rotation::new(-1.2345);
  app.items[0].offset = Point::new(357.15, -218.5);
  app.items[0].name = "Верхняя пластина".into();
  let cut = app.items[0]
    .appearance
    .layers
    .iter()
    .position(|layer| layer.name == "CUT")
    .unwrap();
  app.change_layers(0, LayerChange::Isolate(cut));
  let center = Point::new(30.0, 30.0);
  let mut region = crate::region::measure_contour(&app.items[0], center).unwrap();
  region.elevation = RegionElevation::Level(20.5);
  app.measurements.completed.push(Dimension {
    item: 0,
    kind: DimensionKind::Region(Arc::new(region)),
    label: center,
    approximate: false,
  });
  app.switch_space(0, 1).unwrap();
  let curve = RoundCurve {
    center: Point::new(50.0, 50.0),
    radius: 10.0,
    start: 0.0,
    sweep: std::f64::consts::TAU,
    approximate: false,
  };
  for diameter in [true, false] {
    app.measurements.completed.push(Dimension {
      item: 0,
      kind: DimensionKind::Round { curve, diameter },
      label: center,
      approximate: false,
    });
  }
  app.measurements.completed.push(Dimension {
    item: 1,
    label: center,
    approximate: true,
    kind: DimensionKind::Angle {
      first: Point::new(5.0, 0.0),
      vertex: Point::default(),
      last: Point::new(0.0, 12.0),
    },
  });
  app.change_files(FileChange::Isolate(0));
  app.view_center = Point::new(77.3, -1000.0);
  app.zoom = 7.75;
  app.label_font_size = 19.0;
  app.measurements.contour_only = true;
  app
}

fn save(app: &DxfCanvasApp, path: &Path) -> Result<u32, String> {
  storage::write(
    path,
    Kind::Project,
    None,
    Workspace::capture(app)?,
    &AtomicBool::new(false),
    |_| {},
  )
}

fn restore(app: &mut DxfCanvasApp, path: &Path) -> Result<(), String> {
  let loaded = storage::load(path, &AtomicBool::new(false), |_| {})?;
  loaded.scene.activate(loaded.workspace, app);
  Ok(())
}

#[test]
fn ellipse_manual_units_remeasure_active_and_inactive_spaces_after_project_restore() {
  let directory = tempfile::tempdir().unwrap();
  let drawing = directory.path().join("Два овала.dxf");
  let project = directory.path().join("Овалы.dxfcanvas");
  let curve = "10\n0\n20\n0\n11\n1\n21\n0\n40\n0.5\n41\n0\n42\n6.283185307179586\n";
  fs::write(
    &drawing,
    format!(
      "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1027\n9\n$INSUNITS\n70\n0\n0\nENDSEC\n\
       0\nSECTION\n2\nENTITIES\n0\nELLIPSE\n{curve}\
       0\nELLIPSE\n67\n1\n410\nФасад\n{curve}0\nENDSEC\n0\nEOF\n"
    ),
  )
  .unwrap();
  let mut app = focus_test_app();
  app.items = vec![crate::dxf_import::load_dxf(&drawing).unwrap()];
  app.measurements.completed.clear();
  app.selected_item = Some(0);
  app.workspace.layer_owner = Some(0);
  app.change_units(0, LengthUnit::from_dxf_code(6));
  app.switch_space(0, 1).unwrap();
  save(&app, &project).unwrap();
  let mut reopened = focus_test_app();
  restore(&mut reopened, &project).unwrap();
  assert_eq!(reopened.items[0].appearance.spaces.active, 1);
  for space in [1, 0, 1] {
    reopened.switch_space(0, space).unwrap();
    let item = &reopened.items[0];
    assert_eq!(item.units.dxf_code(), 6);
    assert_eq!(item.appearance.spaces.source_units.dxf_code(), 0);
    let result = crate::region::measure_contour(item, Point::default()).unwrap();
    assert!(
      (result.area - std::f64::consts::FRAC_PI_2).abs() < 1e-9,
      "S = {}",
      result.area
    );
    assert!((result.perimeter - 4.844224110274).abs() < 1e-8);
    assert!(result.approximate);
  }
}

#[test]
fn roundtrip_preserves_names_placement_masks_source_units_and_dimensions_of_each_sheet() {
  let directory = tempfile::tempdir().unwrap();
  let path = directory.path().join("Вид.dxfcanvas");
  let app = workspace(directory.path());
  save(&app, &path).unwrap();
  let data = fs::read_to_string(&path).unwrap();
  for key in [
    "primitives",
    "boundaries",
    "slits",
    "history",
    "draft",
    "warnings",
  ] {
    assert!(!data.contains(&format!("\"{key}\"")));
  }
  let mut reopened = focus_test_app();
  reopened.needs_layout = true;
  reopened.needs_fit = true;
  reopened.workspace.focus_bounds = Some(reopened.items[0].bounds);
  restore(&mut reopened, &path).unwrap();
  assert!(
    !reopened.needs_layout && !reopened.needs_fit && reopened.workspace.focus_bounds.is_none()
  );
  assert!(reopened.diagnostics.reports.is_empty());
  assert_eq!(reopened.measurements.tool, Tool::Select);
  assert_eq!(
    serde_json::to_vec(&Workspace::capture(&app).unwrap()).unwrap(),
    serde_json::to_vec(&Workspace::capture(&reopened).unwrap()).unwrap()
  );
  assert_eq!(reopened.items[0].appearance.spaces.active, 1);
  assert_eq!(reopened.items[0].units.dxf_code(), 1);
  assert_eq!(
    reopened.items[0].appearance.spaces.source_units.dxf_code(),
    4
  );
  assert_eq!(reopened.items[0].path, app.items[0].path);
  assert_eq!(reopened.items[1].path, app.items[1].path);
  assert_ne!(reopened.items[0].path, reopened.items[1].path);
  assert!(reopened.items[1].appearance.hidden);
  let active = &reopened.measurements.completed;
  assert_eq!(
    active.iter().map(|d| d.item).collect::<Vec<_>>(),
    [1, 0, 0, 1]
  );
  assert_eq!(active[1].value(), 20.0);
  assert_eq!(active[2].value(), 10.0);
  assert_eq!(active[3].value(), 90.0);
  reopened.change_files(FileChange::Restore);
  assert!(reopened.items[1].is_visible());
  reopened.switch_space(0, 0).unwrap();
  assert!(reopened.items[0].appearance.layer_isolation.is_some());
  let DimensionKind::Region(result) = &reopened.dimensions_for_space(0, 0).next().unwrap().kind
  else {
    panic!("Ожидался размер площади");
  };
  assert_eq!(result.elevation, RegionElevation::Level(20.5));
  assert!(result.contour_only && result.area > 1200.0);
  assert_eq!(reopened.dimensions_for_space(0, 1).count(), 2);
}

#[test]
fn missing_or_changed_second_source_never_replaces_active_workspace_or_previous_project() {
  let directory = tempfile::tempdir().unwrap();
  let path = directory.path().join("Проект.dxfcanvas");
  let app = workspace(directory.path());
  save(&app, &path).unwrap();
  let saved = fs::read(&path).unwrap();
  let mut live = focus_test_app();
  let source = &app.items[1].path;
  let metadata = source.metadata().unwrap();
  drawing(directory.path(), "Север", 19);
  fs::OpenOptions::new()
    .write(true)
    .open(source)
    .unwrap()
    .set_modified(metadata.modified().unwrap())
    .unwrap();
  assert_eq!(
    source.metadata().unwrap().modified().unwrap(),
    metadata.modified().unwrap()
  );
  assert_eq!(source.metadata().unwrap().len(), metadata.len());
  let error = restore(&mut live, &path).unwrap_err();
  assert!(
    error.contains("Север") && error.contains("Изменился"),
    "{error}"
  );
  assert!(save(&app, &path).is_err());
  fs::remove_file(source).unwrap();
  let error = restore(&mut live, &path).unwrap_err();
  assert!(
    error.contains("Север") && error.contains("недоступен"),
    "{error}"
  );
  assert_eq!(live.items[0].name, "other.dxf");
  assert_eq!(live.measurements.completed.len(), 1);
  assert!(live.diagnostics.enabled);
  assert!(save(&app, &path).is_err());
  assert_eq!(saved, fs::read(&path).unwrap());
}

#[test]
fn cancellation_during_second_drawing_discards_the_entire_first_drawing() {
  let directory = tempfile::tempdir().unwrap();
  let path = directory.path().join("Проект.dxfcanvas");
  save(&workspace(directory.path()), &path).unwrap();
  let cancel = AtomicBool::new(false);
  let result = storage::load(&path, &cancel, |status| {
    if status.contains("Файл 2 из 2") && status.contains("Чтение DXF") {
      cancel.store(true, Ordering::Relaxed);
    }
  });
  assert!(cancel.load(Ordering::Relaxed));
  assert!(result.is_err_and(|error| error.contains("отменено")));
}

#[test]
fn opening_project_prompts_before_replacing_or_reading_current_canvas() {
  let directory = tempfile::tempdir().unwrap();
  let path = directory.path().join("Проект.dxfcanvas");
  std::fs::write(&path, b"{}").unwrap();
  let mut app = focus_test_app();
  app.add_paths(vec![path]);
  assert!(
    app.workspace_dialog_open(),
    "Перед заменой холста нужно подтверждение. Получено {:?}",
    app.errors
  );
  assert_eq!(app.items.len(), 2);
  assert_eq!(app.measurements.completed.len(), 1);
  assert!(app.errors.is_empty());
}

#[test]
fn corruption_version_bad_numbers_and_recursive_projects_are_rejected_without_mutation() {
  let dir = tempfile::tempdir().unwrap();
  let path = dir.path().join("Просмотр.dxfcanvas");
  let saved = workspace(dir.path());
  save(&saved, &path).unwrap();
  let original: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
  let mut live = focus_test_app();
  let before = live.items[1].primitives.as_ptr();
  for (pointer, value, reason) in [
    ("/version", serde_json::json!(99), "Версия"),
    (
      "/workspace/center/x",
      serde_json::json!(32),
      "контрольная сумма",
    ),
    ("/workspace/zoom", serde_json::json!(0.0), "параметры вида"),
    (
      "/workspace/files/0/scale",
      serde_json::json!(-2),
      "положение",
    ),
    (
      "/workspace/files/1/units",
      serde_json::json!(123),
      "единицы",
    ),
    (
      "/workspace/files/0/path",
      serde_json::json!(path),
      "DXF или DWG",
    ),
    ("/workspace/selection", serde_json::json!(20), "ссылка"),
    (
      "/workspace/files/0/spaces/1/active",
      serde_json::json!(false),
      "активная вкладка",
    ),
    (
      "/workspace/files/0/spaces/1/measurements/0/kind/Round/curve/radius",
      serde_json::json!(-1),
      "размер",
    ),
  ] {
    let mut altered = original.clone();
    *altered.pointer_mut(pointer).unwrap() = value;
    fs::write(&path, serde_json::to_vec(&altered).unwrap()).unwrap();
    let error = restore(&mut live, &path).unwrap_err();
    assert!(error.contains(reason), "{pointer}, {error}");
  }
  for invalid in [b"{".as_slice(), b"[]", b"{\"format\":1e999}"] {
    fs::write(&path, invalid).unwrap();
    assert!(restore(&mut live, &path).is_err());
  }
  assert_eq!(live.items[1].primitives.as_ptr(), before);
  assert_eq!(live.measurements.completed.len(), 1);
}

#[test]
fn invalid_values_drawing_targets_and_foreign_formats_never_overwrite_anything() {
  let dir = tempfile::tempdir().unwrap();
  let mut app = workspace(dir.path());
  let target = dir.path().join("Вид.dxfcanvas");
  save(&app, &target).unwrap();
  let original = fs::read(&target).unwrap();
  let inactive = app.inactive_dimensions.remove(&(0, 0)).unwrap();
  app.inactive_dimensions.insert((0, 123), inactive);
  assert!(save(&app, &target).is_err());
  let inactive = app.inactive_dimensions.remove(&(0, 123)).unwrap();
  app.inactive_dimensions.insert((0, 0), inactive);
  let dxf = &app.items[0].path;
  let before = fs::read(dxf).unwrap();
  assert!(save(&app, dxf).is_err());
  assert_eq!(fs::read(dxf).unwrap(), before);
  for name in [
    "Старый.DWG",
    "Данные.txt",
    "Другое.dxfcanvas",
    "Без расширения",
  ] {
    let path = dir.path().join(name);
    fs::write(&path, b"AC1032").unwrap();
    assert!(save(&app, &path).is_err());
    assert_eq!(fs::read(path).unwrap(), b"AC1032");
  }
  let old = app.view_center;
  app.view_center.x = f64::NAN;
  assert!(save(&app, &target).is_err());
  app.view_center = old;
  let DimensionKind::Region(region) =
    &mut app.inactive_dimensions.get_mut(&(0, 0)).unwrap()[0].kind
  else {
    panic!("Ожидалось измерение площади");
  };
  Arc::make_mut(region).elevation = RegionElevation::Level(f64::INFINITY);
  assert!(save(&app, &target).is_err());
  assert_eq!(fs::read(target).unwrap(), original);
}

#[test]
fn external_project_update_and_different_session_role_prevent_replacement() {
  let dir = tempfile::tempdir().unwrap();
  let path = dir.path().join("Две копии.dxfcanvas");
  let mut app = workspace(dir.path());
  let checksum = save(&app, &path).unwrap();
  app.zoom *= 2.0;
  save(&app, &path).unwrap();
  let before = fs::read(&path).unwrap();
  for (kind, expected) in [(Kind::Project, Some(checksum)), (Kind::Session, None)] {
    let result = storage::write(
      &path,
      kind,
      expected,
      Workspace::capture(&app).unwrap(),
      &AtomicBool::new(false),
      |_| {},
    );
    assert!(result.is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
  }
}

fn wait_job(app: &mut DxfCanvasApp, context: &egui::Context) {
  let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
  while app.project.has_worker() || app.project.pending.is_some() {
    app.poll_project(context);
    assert!(std::time::Instant::now() < limit);
    std::thread::sleep(std::time::Duration::from_millis(2));
  }
}

fn empty(session: PathBuf) -> DxfCanvasApp {
  assert!(super::State::local().session.is_none());
  let mut app = focus_test_app();
  app.project.session = Some(session);
  app.items.clear();
  app.selected_item = None;
  app.diagnostics.clear();
  app.measurements = Default::default();
  app
}

fn key(key: Key, modifiers: Modifiers) -> Event {
  Event::Key {
    key,
    physical_key: None,
    pressed: true,
    repeat: false,
    modifiers,
  }
}

fn frame(app: &mut DxfCanvasApp, context: &egui::Context, events: Vec<Event>) -> egui::FullOutput {
  let mut output = context.run_ui(
    egui::RawInput {
      screen_rect: Some(egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(760.0, 520.0),
      )),
      events,
      ..Default::default()
    },
    |ui| {
      app.handle_shortcuts_and_drop(context);
      if app.project.modal() {
        ui.disable();
      }
      app.show_project_dialogs(context);
      app.poll_project(context);
    },
  );
  output.textures_delta.clear();
  output
}

fn click(app: &mut DxfCanvasApp, context: &egui::Context, text: &str) {
  let _ = frame(app, context, vec![]);
  let _ = frame(app, context, vec![]);
  let output = frame(app, context, vec![]);
  let pos = output
    .shapes
    .iter()
    .find_map(|shape| match &shape.shape {
      egui::Shape::Text(label) if label.galley.text() == text => {
        Some(label.pos + label.galley.size() * 0.5)
      }
      _ => None,
    })
    .unwrap_or_else(|| panic!("Не найдена кнопка «{text}»"));
  for pressed in [true, false] {
    let _ = frame(
      app,
      context,
      vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
          pos,
          button: egui::PointerButton::Primary,
          pressed,
          modifiers: Modifiers::NONE,
        },
      ],
    );
  }
}

fn request_close(app: &mut DxfCanvasApp, context: &egui::Context) {
  let mut input = egui::RawInput::default();
  let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
  viewport.minimized = Some(true);
  viewport.events.push(egui::ViewportEvent::Close);
  let output = context.run_logic(&input, |ctx| app.project_close(ctx));
  assert!(
    output.viewport_commands[&egui::ViewportId::ROOT].contains(&egui::ViewportCommand::CancelClose)
  );
}

#[test]
fn closing_minimized_window_keeps_manual_copy_and_offers_opt_in_recovery_before_loading() {
  let dir = tempfile::tempdir().unwrap();
  let manual = dir.path().join("Заказ.dxfcanvas");
  let session = dir.path().join("Снимки/сеанс.dxfcanvas");
  let mut app = workspace(dir.path());
  app.project.session = Some(session.clone());
  app.project.current = Some((manual.clone(), save(&app, &manual).unwrap()));
  let original = fs::read(&manual).unwrap();
  app.zoom = 16.0;
  let context = egui::Context::default();
  request_close(&mut app, &context);
  wait_job(&mut app, &context);
  assert!(app.project.exit_approved);
  assert_eq!(fs::read(&manual).unwrap(), original);
  assert!(session.is_file());
  let mut skipped = empty(session.clone());
  skipped.startup_paths(vec![]);
  assert!(matches!(skipped.project.prompt, Some(Prompt::Restore)));
  assert!(!skipped.project.has_worker());
  click(&mut skipped, &egui::Context::default(), "Пропустить");
  assert!(!skipped.project.modal() && skipped.items.is_empty());
  let snapshot = fs::read(&session).unwrap();
  let mut close_input = egui::RawInput::default();
  close_input
    .viewports
    .get_mut(&egui::ViewportId::ROOT)
    .unwrap()
    .events
    .push(egui::ViewportEvent::Close);
  let _ = egui::Context::default().run_logic(&close_input, |ctx| skipped.project_close(ctx));
  assert!(!skipped.project.has_worker());
  assert_eq!(fs::read(&session).unwrap(), snapshot);
  let mut restored = empty(session.clone());
  restored.startup_paths(vec![]);
  let ctx = egui::Context::default();
  click(&mut restored, &ctx, "Восстановить");
  wait_job(&mut restored, &ctx);
  assert_eq!(restored.zoom, 16.0);
  assert!(restored.project.current.is_none());
  assert_eq!(
    restored.measurements.completed.len(),
    app.measurements.completed.len()
  );
  assert_eq!(restored.inactive_dimensions.len(), 1);
  let mut launched = empty(session);
  launched.startup_paths(vec![manual, app.items[1].path.clone()]);
  assert!(!launched.project.modal());
  assert_eq!(launched.imports.progress().unwrap().0, app.items[1].path);
}

#[cfg(windows)]
#[test]
fn failed_atomic_replace_keeps_previous_session_and_does_not_force_exit() {
  use std::os::windows::fs::OpenOptionsExt;
  let dir = tempfile::tempdir().unwrap();
  let session = dir.path().join("Снимки/сеанс.dxfcanvas");
  let mut app = workspace(dir.path());
  app.project.session = Some(session.clone());
  storage::write(
    &session,
    Kind::Session,
    None,
    Workspace::capture(&app).unwrap(),
    &AtomicBool::new(false),
    |_| {},
  )
  .unwrap();
  let original = fs::read(&session).unwrap();
  // Разрешаем чтение, но запрещаем замену открытого файла в Windows.
  let lock = fs::OpenOptions::new()
    .read(true)
    .share_mode(1)
    .open(&session)
    .unwrap();
  app.zoom *= 2.0;
  let ctx = egui::Context::default();
  request_close(&mut app, &ctx);
  wait_job(&mut app, &ctx);
  assert!(!app.project.exit_approved);
  assert!(
    matches!(&app.project.prompt, Some(Prompt::SaveFailed(message)) if message.contains("завершить запись"))
  );
  assert_eq!(fs::read(&session).unwrap(), original);
  assert_eq!(fs::read_dir(session.parent().unwrap()).unwrap().count(), 1);
  click(&mut app, &ctx, "Вернуться на холст");
  assert!(!app.project.modal());
  assert_eq!(app.items.len(), 2);
  drop(lock);
  request_close(&mut app, &ctx);
  wait_job(&mut app, &ctx);
  assert!(app.project.exit_approved);
  assert_ne!(fs::read(&session).unwrap(), original);
}

#[test]
fn escape_wins_over_a_complete_late_result_then_open_and_ctrl_s_work_normally() {
  let dir = tempfile::tempdir().unwrap();
  let path = dir.path().join("Проект.dxfcanvas");
  let saved = workspace(dir.path());
  save(&saved, &path).unwrap();
  let mut app = focus_test_app();
  let ctx = egui::Context::default();
  let (sender, result) = std::sync::mpsc::channel();
  let value = storage::load(&path, &AtomicBool::new(false), |_| {}).unwrap();
  sender.send(Ok(Outcome::Opened(Box::new(value)))).unwrap();
  app.project.job = Some(Job {
    request: Request {
      path: path.clone(),
      operation: Operation::Open,
    },
    progress: Arc::default(),
    cancel: Arc::default(),
    result,
  });
  let _ = frame(&mut app, &ctx, vec![key(Key::Escape, Modifiers::NONE)]);
  assert_eq!(app.items[0].name, "other.dxf");
  assert_eq!(app.measurements.completed.len(), 1);
  assert!(app.project.current.is_none());
  app.add_paths(vec![path.clone()]);
  click(&mut app, &ctx, "Заменить холст");
  wait_job(&mut app, &ctx);
  assert_eq!(&app.project.current.as_ref().unwrap().0, &path);
  app.zoom = 13.0;
  let _ = frame(
    &mut app,
    &ctx,
    vec![
      Event::ModifiersChanged(Modifiers::CTRL),
      key(Key::S, Modifiers::CTRL),
    ],
  );
  wait_job(&mut app, &ctx);
  assert!(app.project_message().is_some());
  let mut verified = focus_test_app();
  restore(&mut verified, &path).unwrap();
  assert_eq!(verified.zoom, 13.0);
}

#[test]
fn finished_projection_and_level_survive_while_pending_elevation_remains_a_draft() {
  use crate::geometry::ViewTransform;
  let dir = tempfile::tempdir().unwrap();
  let drawing = dir.path().join("Уровни.dxf");
  fs::write(
    &drawing,
    concat!(
      "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1027\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n",
      "0\nSECTION\n2\nENTITIES\n",
      "0\nCIRCLE\n8\nCUT\n10\n50\n20\n50\n30\n0\n40\n40\n",
      "0\nCIRCLE\n8\nCUT\n10\n50\n20\n50\n30\n10\n40\n5\n",
      "0\nENDSEC\n0\nEOF\n",
    ),
  )
  .unwrap();
  let mut app = empty(dir.path().join("Сеанс.dxfcanvas"));
  app
    .items
    .push(crate::dxf_import::load_dxf(&drawing).unwrap());
  app.measurements.set_tool(Tool::Region);
  let view = ViewTransform::new(4.0, egui::pos2(100.0, 500.0));
  let position = view.world_to_screen(Point::new(30.0, 50.0));
  let choices = [RegionElevation::Level(0.0), RegionElevation::Projection];
  for choice in choices {
    app.measurement_click(view, position);
    assert!(app.measurements.pending_elevation().is_some());
    app.measurements.choose_elevation(&app.items, choice);
    app.measurement_click(view, view.world_to_screen(Point::new(100.0, 100.0)));
  }
  app.measurement_click(view, position);
  assert!(app.measurements.pending_elevation().is_some());
  let path = dir.path().join("Расчёт.dxfcanvas");
  save(&app, &path).unwrap();
  assert!(app.measurements.pending_elevation().is_some());
  restore(&mut app, &path).unwrap();
  assert!(!app.measurements.has_draft());
  assert_eq!(app.measurements.completed.len(), choices.len());
  for (dimension, choice) in app.measurements.completed.iter().zip(choices) {
    let DimensionKind::Region(result) = &dimension.kind else {
      panic!("Ожидалась площадь");
    };
    assert_eq!(result.elevation, choice);
    assert_eq!(
      result.holes,
      usize::from(choice == RegionElevation::Projection)
    );
    let expected = std::f64::consts::PI * (1600.0 - 25.0 * result.holes as f64);
    assert!((result.area - expected).abs() < 1e-7);
  }
}

#[cfg(all(windows, feature = "dwg"))]
#[test]
fn dwg_reopens_both_sheets_by_source_path_without_temporary_dxf() {
  use std::{os::windows::process::CommandExt, process::Command};
  let dir = tempfile::tempdir().unwrap();
  let source = dir.path().join("Листы.dwg");
  assert!(
    Command::new(Path::new(env!("OUT_DIR")).join("dwg-converter.exe"))
      .arg("--write-test-layouts-dwg")
      .arg(&source)
      .creation_flags(0x0800_0000)
      .status()
      .unwrap()
      .success()
  );
  let before = fs::read(&source).unwrap();
  let mut app = workspace(dir.path());
  app
    .items
    .push(crate::dwg_import::load_drawing(&source, |_| {}).unwrap());
  app.switch_space(2, 1).unwrap();
  let first = Dimension::linear(
    2,
    Point::default(),
    Point::new(20.0, 0.0),
    Point::new(10.0, 30.0),
  );
  app.measurements.completed.push(first);
  app.switch_space(2, 2).unwrap();
  app.measurements.completed.push(Dimension::linear(
    2,
    Point::default(),
    Point::new(35.0, 0.0),
    Point::new(10.0, 40.0),
  ));
  let project = dir.path().join("Листы.dxfcanvas");
  save(&app, &project).unwrap();
  restore(&mut app, &project).unwrap();
  assert_eq!(app.items[2].path, source);
  assert_eq!(app.items[2].appearance.spaces.active, 2);
  assert_eq!(app.dimensions_for_space(2, 2).next().unwrap().value(), 35.0);
  app.switch_space(2, 1).unwrap();
  assert_eq!(app.dimensions_for_space(2, 1).next().unwrap().value(), 20.0);
  assert_eq!(fs::read(&source).unwrap(), before);
}

#[test]
#[cfg(all(windows, feature = "dwg"))]
#[ignore = "Нужна локальная папка искусственных примеров DXF_AUDIT_FIXTURES"]
fn project_roundtrip_public_drawings_with_mixed_formats_and_large_coordinates() {
  let fixtures = PathBuf::from(std::env::var_os("DXF_AUDIT_FIXTURES").unwrap());
  let dir = tempfile::tempdir().unwrap();
  let session = dir.path().join("сеанс.dxfcanvas");
  let mut app = empty(session.clone());
  for name in [
    "01-plate.dwg",
    "01-plate.dxf",
    "02-inch.dxf",
    "02-mm.dxf",
    "03-levels.dxf",
    "10-slits.dxf",
    "11-sheet.dxf",
    "12-paper.dxf",
    "15-radius08.dxf",
    "15-radius20.dxf",
    "29-layer-lower.dxf",
    "30-block-upper.dxf",
    "31-large-coordinates.dxf",
    "39-layer-case.dxf",
  ] {
    let copy = dir.path().join(name);
    fs::copy(fixtures.join(name), &copy).unwrap();
    let mut item = crate::dwg_import::load_drawing(&copy, |_| {}).unwrap();
    crate::layout::place_new_item(&mut item, &app.items);
    app.items.push(item);
  }
  app.items[2].rotation = Rotation::new(0.25);
  app.items[3].scale = 0.5;
  app.change_files(FileChange::Hide(8));
  app.switch_space(7, 1).unwrap();
  app.view_center = Point::new(1_000_000.123, 1_000_000.456);
  app.zoom = 1000.0;
  let path = dir.path().join("Смешанный набор.dxfcanvas");
  save(&app, &path).unwrap();
  let mut reopened = empty(session);
  reopened.startup_paths(vec![path]);
  wait_job(&mut reopened, &egui::Context::default());
  assert!(reopened.errors.is_empty(), "{:?}", reopened.errors);
  assert_eq!(reopened.items.len(), app.items.len());
  assert_eq!(reopened.view_center, app.view_center);
  for (before, after) in app.items.iter().zip(&reopened.items) {
    assert_eq!(before.path, after.path);
    assert_eq!(
      before.appearance.spaces.active,
      after.appearance.spaces.active
    );
    assert_eq!(before.units, after.units);
    assert_eq!(before.rotation.radians(), after.rotation.radians());
    assert_eq!(before.offset, after.offset);
    assert_eq!(before.scale, after.scale);
    assert_eq!(before.appearance.hidden, after.appearance.hidden);
    assert_eq!(before.primitives.len(), after.primitives.len());
  }
}

// Воспроизводим очередь и горячую клавишу так же, как при работе в окне.
fn import_drawings(app: &mut DxfCanvasApp, paths: Vec<PathBuf>) {
  app.add_paths(paths);
  wait_for_background(app);
  assert!(app.errors.is_empty(), "{:?}", app.errors);
}

fn wait_for_background(app: &mut DxfCanvasApp) {
  let context = egui::Context::default();
  let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
  while app.imports.is_busy() || app.checking.is_busy() {
    if !app.checking.is_busy() {
      app.poll_imports(&context);
    }
    if let Some(result) = app.checking.poll(&context, &app.items) {
      app.diagnostics.reports = result.unwrap();
    }
    assert!(std::time::Instant::now() < deadline);
    std::thread::sleep(std::time::Duration::from_millis(1));
  }
}

fn ctrl_z(app: &mut DxfCanvasApp, context: &egui::Context) {
  let _ = frame(
    app,
    context,
    vec![
      Event::ModifiersChanged(Modifiers::CTRL),
      key(Key::Z, Modifiers::CTRL),
    ],
  );
  let _ = frame(
    app,
    context,
    vec![
      Event::Key {
        key: Key::Z,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::CTRL,
      },
      Event::ModifiersChanged(Modifiers::NONE),
    ],
  );
  wait_for_background(app);
}

fn captured(app: &DxfCanvasApp) -> Vec<u8> {
  serde_json::to_vec(&Workspace::capture(app).unwrap()).unwrap()
}

fn verify_reopened(app: &DxfCanvasApp, dir: &Path) {
  let expected = captured(app);
  for (name, kind) in [
    ("Сохранённый.dxfcanvas", Kind::Project),
    ("Сеанс.dxfcanvas", Kind::Session),
  ] {
    let path = dir.join(name);
    storage::write(
      &path,
      kind,
      None,
      Workspace::capture(app).unwrap(),
      &AtomicBool::new(false),
      |_| {},
    )
    .unwrap();
    let mut opened = empty(dir.join("Сеанс.dxfcanvas"));
    restore(&mut opened, &path).unwrap();
    wait_for_background(&mut opened);
    assert_eq!(captured(&opened), expected);
  }
}

#[test]
fn project_reimport_undo_returns_one_original_with_both_spaces_and_remaps_neighbors() {
  let context = egui::Context::default();
  for (original, selected_after, expected) in [
    (0, None, 0),
    (1, None, 1),
    (1, Some(1), 2),
    (0, Some(2), 0),
    (0, Some(3), 3),
  ] {
    let dir = tempfile::tempdir().unwrap();
    let mut app = workspace(dir.path());
    let source = app.items[0].path.clone();
    let neighbor = app.items[1].path.clone();
    let initial = app.items[0].primitives.as_ptr();
    let offset = app.items[0].offset;
    let rotation = app.items[0].rotation.radians();
    let label = app.items[0].name.clone();
    let added = drawing(dir.path(), "Восток", 11);
    let last = drawing(dir.path(), "Запад", 13);
    app.diagnostics.enabled = true;
    app.diagnostics.options.file = Some(original);
    app.remove_item(0);
    wait_for_background(&mut app);
    let same = source.parent().unwrap().join(".").join("Пластина.dxf");
    #[cfg(windows)]
    let same = same.with_file_name("пластина.DXF");
    import_drawings(
      &mut app,
      vec![added.clone(), same, source.clone(), last.clone()],
    );
    assert_eq!(app.items.len(), 4);
    if let Some(index) = selected_after {
      app.diagnostics.options.file = Some(index);
    }
    ctrl_z(&mut app, &context);
    assert_eq!(
      app.items.len(),
      4,
      "Повторная загрузка не должна оставлять дубль"
    );
    assert_eq!(
      app.items.iter().map(|item| &item.path).collect::<Vec<_>>(),
      [&source, &neighbor, &added, &last]
    );
    assert_eq!(app.items[0].primitives.as_ptr(), initial);
    assert_eq!(app.items[0].name, label);
    assert_eq!(app.items[0].offset, offset);
    assert_eq!(app.items[0].rotation.radians(), rotation);
    assert_eq!(app.items[0].scale, 1.4);
    assert_eq!(app.items[0].units.dxf_code(), 1);
    assert_eq!(app.items[0].appearance.spaces.active, 1);
    assert!(
      app.items[0]
        .space_appearance(0)
        .unwrap()
        .layer_isolation
        .is_some()
    );
    assert_eq!(app.dimensions_for_space(0, 0).count(), 1);
    assert_eq!(app.dimensions_for_space(0, 1).count(), 2);
    assert_eq!(
      app
        .measurements
        .completed
        .iter()
        .map(|d| d.item)
        .collect::<Vec<_>>(),
      [1, 0, 0, 1]
    );
    assert_eq!(app.diagnostics.options.file, Some(expected));
    assert_eq!(app.selected_item, Some(0));
    assert_eq!(app.visible_file_indices().collect::<Vec<_>>(), [0]);
    verify_reopened(&app, dir.path());
    // У предыдущего действия прежняя нумерация. Отмена изоляции не затрагивает размеры.
    ctrl_z(&mut app, &context);
    assert_eq!(app.visible_file_indices().count(), 4);
    assert_eq!(app.diagnostics.reports.len(), 4);
    for (index, report) in app.diagnostics.reports.iter().enumerate() {
      assert_eq!(report.skipped, index != expected);
    }
    assert_eq!(app.dimensions_for_space(0, 0).count(), 1);
    assert_eq!(app.dimensions_for_space(0, 1).count(), 2);
  }
}

#[test]
fn project_reimport_multiple_removals_and_repeated_source_undo_in_reverse_order() {
  let dir = tempfile::tempdir().unwrap();
  let mut app = workspace(dir.path());
  let initial = captured(&app);
  let first = app.items[0].path.clone();
  let second = app.items[1].path.clone();
  app.remove_item(0);
  app.remove_item(0);
  import_drawings(&mut app, vec![first.clone(), second.clone()]);
  app.remove_item(0);
  import_drawings(&mut app, vec![first.clone()]);
  let context = egui::Context::default();
  for expected in [[&first, &second], [&second, &first], [&first, &second]] {
    ctrl_z(&mut app, &context);
    assert_eq!(
      app.items.iter().map(|item| &item.path).collect::<Vec<_>>(),
      expected
    );
    verify_reopened(&app, dir.path());
  }
  assert_eq!(captured(&app), initial);
}

#[test]
fn project_reimport_changed_source_keeps_current_revision_and_stops_earlier_undo() {
  let dir = tempfile::tempdir().unwrap();
  let mut app = workspace(dir.path());
  let path = app.items[0].path.clone();
  let prior_stamp = app.items[0].appearance.spaces.source;
  let old = path.metadata().unwrap();
  app.remove_item(0);
  drawing(dir.path(), "Юг", 17);
  fs::OpenOptions::new()
    .write(true)
    .open(&path)
    .unwrap()
    .set_modified(old.modified().unwrap())
    .unwrap();
  assert_eq!(old.len(), path.metadata().unwrap().len());
  assert_eq!(
    old.modified().unwrap(),
    path.metadata().unwrap().modified().unwrap()
  );
  let added = drawing(dir.path(), "Восток", 11);
  import_drawings(&mut app, vec![added, path.clone()]);
  let stamp = app.items[2].appearance.spaces.source;
  assert_ne!(prior_stamp, stamp);
  assert_eq!(
    stamp,
    Some(crate::source_stamp::SourceStamp::read(&path, &AtomicBool::new(false)).unwrap())
  );
  app.diagnostics.options.file = Some(2);
  let current = captured(&app);
  let vertices = app.items[2].primitives.as_ptr();
  let context = egui::Context::default();
  ctrl_z(&mut app, &context);
  assert_eq!(app.items.len(), 3);
  assert_eq!(app.items[2].primitives.as_ptr(), vertices);
  assert_eq!(app.items[2].appearance.spaces.source, stamp);
  let view = crate::geometry::ViewTransform::new(2.0, egui::Pos2::ZERO);
  let pointer = view.world_to_screen(app.items[2].world_point(Point::new(47.0, 30.0)));
  let circle = crate::measurement::pick_round(&app.items, view, pointer, true).unwrap();
  assert_eq!(circle.item, 2);
  assert_eq!(circle.curve.radius, 17.0);
  assert!(app.errors.iter().any(|error| error.contains("измен")
    && error.contains("размер")
    && error.contains("Пластина")));
  assert!(!app.can_undo());
  for _ in 0..3 {
    ctrl_z(&mut app, &context);
    assert_eq!(captured(&app), current);
  }
  assert_eq!(app.dimensions_for_space(2, 0).count(), 0);
  assert_eq!(app.dimensions_for_space(2, 1).count(), 0);
  assert_eq!(app.dimensions_for_space(0, 0).count(), 2);
  app.change_files(FileChange::Hide(2));
  assert!(app.can_undo());
  ctrl_z(&mut app, &context);
  assert_eq!(captured(&app), current);
  assert!(!app.can_undo());
  verify_reopened(&app, dir.path());
}

#[test]
fn project_reimport_duplicate_path_is_still_rejected_before_activation() {
  let dir = tempfile::tempdir().unwrap();
  let app = workspace(dir.path());
  let file = dir.path().join("Повтор.dxfcanvas");
  save(&app, &file).unwrap();
  let mut document: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
  let duplicate = app.items[0]
    .path
    .parent()
    .unwrap()
    .join(".")
    .join("Пластина.dxf");
  #[cfg(windows)]
  let duplicate = duplicate.with_file_name("пластина.DXF");
  document["workspace"]["files"][1]["path"] = serde_json::json!(duplicate);
  fs::write(&file, serde_json::to_vec(&document).unwrap()).unwrap();
  let mut current = focus_test_app();
  let before = current.items[1].primitives.as_ptr();
  let error = restore(&mut current, &file).unwrap_err();
  assert!(error.contains("указан дважды"), "{error}");
  assert_eq!(current.items[1].primitives.as_ptr(), before);
}

#[test]
fn project_reimport_loaded_baseline_survives_ctrl_z_after_manual_or_session_restore() {
  for kind in [Kind::Project, Kind::Session] {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Сцена.dxfcanvas");
    let source = workspace(dir.path());
    storage::write(
      &path,
      kind,
      None,
      Workspace::capture(&source).unwrap(),
      &AtomicBool::new(false),
      |_| {},
    )
    .unwrap();
    let context = egui::Context::default();
    let mut app = empty(path.clone());
    if kind == Kind::Session {
      app.startup_paths(vec![]);
      click(&mut app, &context, "Восстановить");
    } else {
      app.startup_paths(vec![path]);
    }
    wait_job(&mut app, &context);
    assert!(app.errors.is_empty());
    let initial = captured(&source);
    assert_eq!(captured(&app), initial);
    ctrl_z(&mut app, &context);
    assert_eq!(
      app.measurements.completed.len(),
      4,
      "Отменён размер прошлого сеанса"
    );
    assert!(!app.can_undo());
    assert!(app.measurements.notice.is_none());
    assert_eq!(captured(&app), initial);
    app.measurements.set_tool(Tool::Diameter);
    let view = crate::geometry::ViewTransform::new(1.0, egui::Pos2::ZERO);
    let edge = view.world_to_screen(app.items[0].world_point(Point::new(60.0, 50.0)));
    app.measurement_click(view, edge);
    assert!(app.measurements.has_draft() && app.can_undo());
    ctrl_z(&mut app, &context);
    assert!(!app.measurements.has_draft() && !app.can_undo());
    assert_eq!(captured(&app), initial);
    app.measurement_click(view, edge);
    app.measurement_click(view, edge + egui::vec2(8.0, 15.0));
    assert_eq!(app.measurements.completed.len(), 5);
    assert!(app.can_undo());
    ctrl_z(&mut app, &context);
    assert_eq!(app.measurements.completed.len(), 4);
    assert!(!app.can_undo());
    ctrl_z(&mut app, &context);
    assert_eq!(captured(&app), initial);
    app.clear_dimensions();
    assert!(app.measurements.completed.is_empty() && app.inactive_dimensions.is_empty());
    ctrl_z(&mut app, &context);
    assert!(!app.can_undo());
    ctrl_z(&mut app, &context);
    assert_eq!(captured(&app), initial);
  }
}

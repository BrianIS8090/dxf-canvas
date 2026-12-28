use std::{
  fs::{self, File},
  io::Read,
  path::Path,
  process::{Child, Command, Stdio},
  sync::atomic::{AtomicBool, Ordering},
  time::{Duration, Instant},
};

use crate::{dxf_import::load_dxf, geometry::DrawingItem};

const CONVERTER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/dwg-converter.exe"));
const TIMEOUT: Duration = Duration::from_secs(180);

pub fn is_dwg(path: &Path) -> bool {
  path
    .extension()
    .is_some_and(|extension| extension.eq_ignore_ascii_case("dwg"))
}

#[cfg(test)]
pub fn load_drawing(path: &Path, phase: impl Fn(&str)) -> Result<DrawingItem, String> {
  load_cancellable(path, phase, &AtomicBool::new(false))
}

pub fn load_cancellable(
  path: &Path,
  phase: impl Fn(&str),
  cancelled: &AtomicBool,
) -> Result<DrawingItem, String> {
  let check_cancel = || {
    if cancelled.load(Ordering::Relaxed) {
      Err("Загрузка отменена.".to_owned())
    } else {
      Ok(())
    }
  };
  check_cancel()?;
  if !is_dwg(path) {
    phase("Чтение DXF и подготовка чертежа…");
    return load_dxf(path).map_err(|error| error.to_string());
  }
  let mut header = [0_u8; 6];
  File::open(path)
    .and_then(|mut file| file.read_exact(&mut header))
    .map_err(|error| format!("Не удалось прочитать DWG: {error}"))?;
  validate_version(&header)?;
  if CONVERTER.is_empty() {
    return Err(
      "В этой сборке нет DWG-конвертера. Используйте полную Windows x64 версию приложения.".into(),
    );
  }
  let source = crate::source_stamp::SourceStamp::read(path, cancelled)?;
  let directory = tempfile::Builder::new()
    .prefix("dxf-canvas-dwg-")
    .tempdir()
    .map_err(|error| format!("Не удалось создать временную папку: {error}"))?;
  let executable = directory.path().join("converter.exe");
  let converted = directory.path().join("drawing.dxf");
  fs::write(&executable, CONVERTER).map_err(|error| error.to_string())?;
  // Виртуальные диски могут читать файл, но не поддерживать запрос физического пути тома.
  // Конвертеру достаточно абсолютного пути, без canonicalize и обращения к драйверу тома.
  let input = std::path::absolute(path)
    .map_err(|error| format!("Не удалось определить полный путь DWG: {error}"))?;
  let output =
    File::create(directory.path().join("report.json")).map_err(|error| error.to_string())?;
  let errors =
    File::create(directory.path().join("error.txt")).map_err(|error| error.to_string())?;
  let mut command = Command::new(&executable);
  command
    .arg(&input)
    .arg(&converted)
    .current_dir(directory.path())
    .stdin(Stdio::null())
    .stdout(output)
    .stderr(errors);
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000);
  }
  check_cancel()?;
  let mut child = ChildGuard(
    command
      .spawn()
      .map_err(|error| format!("Не удалось запустить DWG-конвертер: {error}"))?,
  );
  #[cfg(windows)]
  let _job = WindowsJob::attach(&child.0)?;
  phase("Преобразование DWG → DXF…");
  let started = Instant::now();
  let status = loop {
    // ChildGuard завершает только созданный здесь процесс и ждёт его выхода.
    check_cancel()?;
    if let Some(status) = child.0.try_wait().map_err(|error| error.to_string())? {
      break status;
    }
    if started.elapsed() >= TIMEOUT {
      return Err("Преобразование DWG остановлено: превышено время ожидания 3 минуты.".into());
    }
    std::thread::sleep(Duration::from_millis(25));
  };
  if !status.success() {
    let detail = bounded_text(&directory.path().join("error.txt"), 16_000)?;
    return Err(format!("Не удалось преобразовать DWG ({status}). {detail}"));
  }
  // JSON может экранировать каждый символ предупреждения шестью ASCII-байтами.
  let report = bounded_text(&directory.path().join("report.json"), 640_000)?;
  let warnings = conversion_warnings(&report)?;
  phase("Чтение преобразованного DXF и подготовка чертежа…");
  check_cancel()?;
  let mut item = load_dxf(&converted)
    .map_err(|error| format!("Не удалось открыть результат DWG-конвертации: {error}"))?;
  // Холст сохраняет имя и путь исходного DWG, а не временного DXF.
  source.check_metadata(path)?;
  item.appearance.spaces.source = Some(source);
  item.path = path.to_path_buf();
  item.name = path
    .file_stem()
    .ok_or("Не удалось определить имя DWG")?
    .to_string_lossy()
    .trim()
    .to_owned();
  item.appearance.add_file_warnings(&warnings);
  // Конвертер уже закончил работу, поэтому временные данные удаляются вместе с directory.
  Ok(item)
}

fn validate_version(header: &[u8; 6]) -> Result<(), String> {
  if [
    b"AC1014", b"AC1015", b"AC1018", b"AC1021", b"AC1024", b"AC1027", b"AC1032",
  ]
  .contains(&header)
  {
    Ok(())
  } else {
    Err(format!(
      "Неподдерживаемый или повреждённый DWG (заголовок {}). Поддерживаются R14–2018/AC1032; для старого файла сохраните DXF в CAD-системе.",
      String::from_utf8_lossy(header)
    ))
  }
}

fn bounded_text(path: &Path, limit: u64) -> Result<String, String> {
  let mut bytes = Vec::new();
  File::open(path)
    .and_then(|file| file.take(limit).read_to_end(&mut bytes))
    .map_err(|error| error.to_string())?;
  Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn conversion_warnings(report: &str) -> Result<Vec<String>, String> {
  let report: serde_json::Value = serde_json::from_str(report)
    .map_err(|error| format!("Некорректный отчёт DWG-конвертера: {error}"))?;
  if report["engine"] != "ACadSharp 3.8.35" {
    return Err("Неожиданная версия встроенного DWG-конвертера".into());
  }
  let coverage = &report["proxy_conversion"];
  let source = coverage["source_count"]
    .as_u64()
    .ok_or("Нет числа исходных объектов DWG")?;
  let replaced = coverage["replaced_count"]
    .as_u64()
    .ok_or("Нет числа графических замен DWG")?;
  let generated = coverage["generated_count"]
    .as_u64()
    .ok_or("Нет числа элементов сохранённой графики")?;
  if coverage["verified"] != true
    || coverage["duplicate_representations"].as_u64() != Some(0)
    || replaced > source
    || (replaced == 0 && generated != 0)
  {
    return Err(
      "Проверка состава DWG не пройдена: обнаружен пропуск или повторное представление объекта."
        .into(),
    );
  }
  let count = report["warning_count"]
    .as_u64()
    .ok_or("В отчёте конвертера нет числа предупреждений")?;
  let details = report["warnings"]
    .as_array()
    .ok_or("В отчёте конвертера нет предупреждений")?;
  if count < details.len() as u64
    || details
      .iter()
      .any(|v| v.as_str().is_none_or(|s| s.trim().is_empty()))
  {
    return Err("Неверный состав предупреждений DWG-конвертера".into());
  }
  let mut warnings = Vec::new();
  if replaced > 0 {
    warnings.push(format!("Преобразование сложных объектов DWG: {replaced} объектов представлены {generated} элементами. Состав замен проверен после записи DXF; исходные DWG не изменены."));
  }
  if count > 0 {
    warnings.push(format!("DWG преобразован с предупреждениями: {count}. Проверьте результат по исходному чертежу; подробности конвертера ниже."));
    warnings.extend(
      details
        .iter()
        .filter_map(|value| value.as_str())
        .map(str::to_owned),
    );
    if count > details.len() as u64 {
      warnings.push(format!(
        "Ещё {} предупреждений не показано (предел подробного отчёта — 100).",
        count - details.len() as u64
      ));
    }
  }
  Ok(warnings)
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
  fn drop(&mut self) {
    let _ = self.0.kill();
    let _ = self.0.wait();
  }
}

#[cfg(windows)]
struct WindowsJob(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl WindowsJob {
  fn attach(child: &Child) -> Result<Self, String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::JobObjects::*;
    // Windows завершает дочерний конвертер при закрытии основного приложения.
    unsafe {
      let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
      if handle.is_null() {
        return Err(std::io::Error::last_os_error().to_string());
      }
      let job = Self(handle);
      let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
      limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
      if SetInformationJobObject(
        handle,
        JobObjectExtendedLimitInformation,
        (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
        std::mem::size_of_val(&limits) as u32,
      ) == 0
        || AssignProcessToJobObject(handle, child.as_raw_handle()) == 0
      {
        return Err(format!(
          "Не удалось изолировать процесс конвертера: {}",
          std::io::Error::last_os_error()
        ));
      }
      Ok(job)
    }
  }
}

#[cfg(windows)]
impl Drop for WindowsJob {
  fn drop(&mut self) {
    unsafe {
      windows_sys::Win32::Foundation::CloseHandle(self.0);
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  #[ignore = "Нужен DWG_ACCEPTANCE_FILES с JSON-массивом путей; частные чертежи не публикуются"]
  fn acceptance_dwg_files_open_without_skipping_proxy_objects() {
    let files: Vec<String> = serde_json::from_str(
      &std::env::var("DWG_ACCEPTANCE_FILES").expect("Не задан DWG_ACCEPTANCE_FILES"),
    )
    .unwrap();
    assert!(!files.is_empty());
    let mut failures = Vec::new();
    for (index, file) in files.iter().enumerate() {
      let path = Path::new(file);
      let before = fs::read(path).unwrap();
      match load_drawing(path, |_| {}) {
        Ok(item) => {
          println!(
            "Файл {}: геометрия {}, тексты {}, заливки {}, маски {}, параметрические штриховки {}, слои {}, неподдерживаемые {}",
            index + 1,
            item.primitives.len(),
            item.appearance.texts.len(),
            item.appearance.fills.len(),
            item.appearance.masks.len(),
            item.appearance.pattern_hatches.len(),
            item.appearance.layers.len(),
            item.unsupported_entities
          );
          assert!(!item.primitives.is_empty());
          assert!(item.bounds.is_valid());
          let context = eframe::egui::Context::default();
          let mut fonts = eframe::egui::FontDefinitions::default();
          crate::cad_text::fonts::install(&mut fonts);
          context.set_fonts(fonts);
          let rect = eframe::egui::Rect::from_min_size(
            eframe::egui::Pos2::ZERO,
            eframe::egui::vec2(1280.0, 820.0),
          );
          let bounds = item.placed_bounds();
          let scale = (1180.0 / bounds.width()).min(720.0 / bounds.height()) as f32;
          let view =
            crate::geometry::ViewTransform::centered(scale, rect.center(), bounds.center());
          let mut output = context.run_ui(
            eframe::egui::RawInput {
              screen_rect: Some(rect),
              ..Default::default()
            },
            |ui| {
              crate::cad_render::paint(ui.painter(), &item, view);
            },
          );
          output.textures_delta.clear();
          let meshes = context.tessellate(output.shapes, output.pixels_per_point);
          assert!(!meshes.is_empty(), "Пустой кадр файла {}", index + 1);
          for (mesh_index, mesh) in meshes.into_iter().enumerate() {
            if let eframe::egui::epaint::Primitive::Mesh(mesh) = mesh.primitive {
              let invalid = mesh
                .vertices
                .iter()
                .filter(|v| !v.pos.x.is_finite() || !v.pos.y.is_finite())
                .count();
              if invalid > 0 {
                failures.push(format!(
                  "Файл {}: сетка {mesh_index}, некорректных вершин {invalid}/{}; границы {:?}",
                  index + 1,
                  mesh.vertices.len(),
                  item.bounds
                ));
              }
            }
          }
          for warning in &item.appearance.warnings {
            if !warning.starts_with("Warning:") && !warning.starts_with("NotImplemented:") {
              println!("Файл {}: {}", index + 1, warning);
            }
            if (warning.contains("Неподдерживаемый тип") || warning.contains("Не отображается"))
              && [
                "MULTILEADER",
                "ACAD_TABLE",
                "AEC_",
                "WIPEOUT",
                "MLINE",
                "REGION",
              ]
              .iter()
              .any(|kind| warning.contains(kind))
            {
              failures.push(format!("Файл {}: {warning}", index + 1));
            }
            if warning.contains("Не удалось восстановить все границы штриховки")
              || warning.contains("Слишком много штрихов в одной штриховке")
            {
              failures.push(format!("Файл {}: потеря штриховки: {warning}", index + 1));
            }
          }
        }
        Err(error) => failures.push(format!("Файл {}: {error}", index + 1)),
      }
      assert_eq!(
        before,
        fs::read(path).unwrap(),
        "Изменён исходник {}",
        index + 1
      );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
  }

  #[test]
  fn versions_and_extensions_are_checked_before_conversion() {
    assert!(is_dwg(Path::new("русское имя.DWG")));
    assert!(!is_dwg(Path::new("a.dxf")));
    for version in [
      b"AC1014", b"AC1015", b"AC1018", b"AC1021", b"AC1024", b"AC1027", b"AC1032",
    ] {
      assert!(validate_version(version).is_ok());
    }
    for version in [b"AC1009", b"AC1020", b"AC9999", b"broken", b"ac1032"] {
      assert!(validate_version(version).is_err());
    }
  }

  #[test]
  fn conversion_warnings_are_not_silently_discarded() {
    assert!(
      conversion_warnings(r#"{"engine":"ACadSharp 3.8.35","warning_count":0,"warnings":[],"proxy_conversion":{"source_count":1,"replaced_count":0,"generated_count":0,"verified":true,"duplicate_representations":0}}"#)
        .unwrap()
        .is_empty()
    );
    let warnings = conversion_warnings(
      r#"{"engine":"ACadSharp 3.8.35","warning_count":2,"warnings":["Unknown object"],"proxy_conversion":{"source_count":1,"replaced_count":0,"generated_count":0,"verified":true,"duplicate_representations":0}}"#,
    )
    .unwrap();
    assert_eq!(warnings.len(), 3);
    assert!(warnings[1].contains("Unknown object"));
    assert!(conversion_warnings("not json").is_err());
    for (count, details) in [(0, r#"["Unknown object"]"#), (1, "[null]"), (1, r#"[""]"#)] {
      let report = format!(
        r#"{{"engine":"ACadSharp 3.8.35","warning_count":{count},"warnings":{details},"proxy_conversion":{{"source_count":1,"replaced_count":0,"generated_count":0,"verified":true,"duplicate_representations":0}}}}"#
      );
      assert!(conversion_warnings(&report).is_err());
    }
  }

  #[test]
  fn incomplete_or_duplicated_proxy_coverage_is_rejected() {
    for coverage in [
      r#"{"source_count":5,"replaced_count":2,"generated_count":4,"verified":false,"duplicate_representations":0}"#,
      r#"{"source_count":5,"replaced_count":2,"generated_count":4,"verified":true,"duplicate_representations":1}"#,
      r#"{"source_count":5,"replaced_count":6,"generated_count":4,"verified":true,"duplicate_representations":0}"#,
    ] {
      let report = format!(
        r#"{{"engine":"ACadSharp 3.8.35","warning_count":0,"warnings":[],"proxy_conversion":{coverage}}}"#
      );
      assert!(
        conversion_warnings(&report).is_err(),
        "Принят неполный отчёт {coverage}"
      );
    }
  }

  #[test]
  fn damaged_input_is_not_changed() {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("повреждённый.dwg");
    fs::write(&input, b"broken").unwrap();
    assert!(load_drawing(&input, |_| {}).is_err());
    assert_eq!(fs::read(input).unwrap(), b"broken");
  }

  #[test]
  #[cfg(all(windows, feature = "dwg"))]
  fn loading_cancel_after_start_stops_only_own_converter_and_leaves_input_unchanged() {
    let directory = tempfile::tempdir().unwrap();
    let generator = directory.path().join("generator.exe");
    fs::write(&generator, CONVERTER).unwrap();
    let input = directory.path().join("искусственный.dwg");
    assert!(
      Command::new(generator)
        .arg("--write-test-dwg")
        .arg(&input)
        .status()
        .unwrap()
        .success()
    );
    let before = fs::read(&input).unwrap();
    let cancelled = AtomicBool::new(false);
    let result = load_cancellable(
      &input,
      |phase| {
        if phase.starts_with("Преобразование DWG") {
          cancelled.store(true, Ordering::Relaxed);
        }
      },
      &cancelled,
    );
    assert_eq!(result.unwrap_err(), "Загрузка отменена.");
    assert_eq!(fs::read(&input).unwrap(), before);
    assert!(load_drawing(&input, |_| {}).is_ok());
  }

  #[test]
  #[cfg(all(windows, feature = "dwg"))]
  fn embedded_converter_preserves_geometry_text_layers_and_source_name() {
    let directory = tempfile::tempdir().unwrap();
    let generator = directory.path().join("generator.exe");
    fs::write(&generator, CONVERTER).unwrap();
    let input = directory.path().join("Пластина 160 х 100.dwg");
    let status = Command::new(&generator)
      .arg("--write-test-dwg")
      .arg(&input)
      .status()
      .unwrap();
    assert!(status.success());
    let before = fs::read(&input).unwrap();
    let mut phases = Vec::new();
    let phases = std::sync::Mutex::new(&mut phases);
    let item = load_drawing(&input, |phase| {
      phases.lock().unwrap().push(phase.to_owned())
    })
    .unwrap();
    assert_eq!(item.path, input);
    assert_eq!(item.name, "Пластина 160 х 100");
    assert_eq!(item.primitives.len(), 5);
    assert_eq!(item.unsupported_entities, 0);
    assert_eq!(item.appearance.spaces.active, 0);
    assert_eq!(item.appearance.spaces.items.len(), 2);
    let sheet = &item.appearance.spaces.items[1];
    assert_eq!(sheet.name, "Layout1");
    assert!(!sheet.available);
    assert_eq!(sheet.unsupported_entities, 1);
    assert!(
      sheet
        .warnings
        .iter()
        .any(|warning| warning.contains("VIEWPORT"))
    );
    assert!(
      !item
        .appearance
        .warnings
        .iter()
        .any(|warning| warning.contains("VIEWPORT"))
    );
    let plate =
      crate::region::measure_region(&item, crate::geometry::Point::new(20.0, 30.0)).unwrap();
    assert_eq!(plate.holes, 1);
    assert!((plate.area - (16_000.0 - 25.0 * std::f64::consts::PI)).abs() < 1e-6);
    assert!(
      item
        .appearance
        .layers
        .iter()
        .any(|layer| layer.name == "Контур")
    );
    assert_eq!(item.appearance.texts[0].text, "Тест DWG");
    assert!((item.bounds.width() - 160.0).abs() < 1.0e-6);
    assert!((item.bounds.height() - 100.0).abs() < 1.0e-6);
    assert_eq!(fs::read(input).unwrap(), before);
    assert_eq!(phases.lock().unwrap().len(), 2);

    let broken = directory.path().join("повреждённый AC1032.dwg");
    fs::write(&broken, b"AC1032\0\0\0\0").unwrap();
    let error = load_drawing(&broken, |_| {}).unwrap_err();
    assert!(error.contains("Не удалось преобразовать DWG"), "{error}");
    assert_eq!(fs::read(&broken).unwrap(), b"AC1032\0\0\0\0");
  }

  #[test]
  #[cfg(all(windows, feature = "dwg"))]
  fn dwg_two_sheets_survive_removal_of_the_intermediate_dxf() {
    use crate::cad_scene::select_space;
    let directory = tempfile::tempdir().unwrap();
    let generator = directory.path().join("generator.exe");
    fs::write(&generator, CONVERTER).unwrap();
    let path = directory.path().join("Два листа.dwg");
    assert!(
      Command::new(generator)
        .arg("--write-test-layouts-dwg")
        .arg(&path)
        .status()
        .unwrap()
        .success()
    );
    let mut item = load_drawing(&path, |_| {}).unwrap();
    let before = item.primitives.as_ptr();
    let warnings = item.appearance.warnings.clone();
    assert_eq!(
      item
        .appearance
        .spaces
        .items
        .iter()
        .map(|s| s.name.as_str())
        .collect::<Vec<_>>(),
      ["Модель", "Layout1", "Узел"]
    );
    assert_eq!(item.unsupported_entities, 0);
    directory.close().unwrap();
    for (index, width, height) in [(2, 35.0, 25.0), (1, 20.0, 20.0)] {
      select_space(&mut item, index).unwrap();
      assert_eq!(item.appearance.spaces.active, index);
      assert_eq!(item.path, path);
      assert_eq!(item.name, "Два листа");
      assert_eq!(item.primitives.len(), 1);
      assert_eq!(item.unsupported_entities, 1);
      assert!(item.appearance.texts.is_empty());
      assert!((item.bounds.width() - width).abs() < 1e-6);
      assert!((item.bounds.height() - height).abs() < 1e-6);
      assert!(
        item
          .appearance
          .warnings
          .iter()
          .any(|w| w.contains("VIEWPORT"))
      );
      assert_eq!(
        item.appearance.warnings,
        item.appearance.spaces.items[index].warnings
      );
      for warning in warnings
        .iter()
        .filter(|w| w.starts_with("DWG ") || w.starts_with("Warning:"))
      {
        assert!(item.appearance.warnings.contains(warning));
      }
    }
    select_space(&mut item, 0).unwrap();
    assert_eq!(item.primitives.as_ptr(), before);
    assert_eq!(item.primitives.len(), 5);
    assert_eq!(item.appearance.texts[0].text, "Тест DWG");
    assert_eq!(item.unsupported_entities, 0);
    assert_eq!(item.appearance.warnings, warnings);
  }

  #[test]
  #[ignore = "Нужны локальные DWG_REFERENCE_FIXTURE и DXF_REFERENCE_FIXTURE"]
  fn reference_dwg_matches_reference_dxf() {
    let input = std::env::var_os("DWG_REFERENCE_FIXTURE").expect("Не задан DWG_REFERENCE_FIXTURE");
    let reference =
      std::env::var_os("DXF_REFERENCE_FIXTURE").expect("Не задан DXF_REFERENCE_FIXTURE");
    let started = Instant::now();
    let actual = load_drawing(Path::new(&input), |_| {}).unwrap();
    let expected = load_dxf(Path::new(&reference)).unwrap();
    assert_eq!(actual.units.is_known(), expected.units.is_known());
    assert_eq!(actual.units.factor(), expected.units.factor());
    assert_eq!(actual.primitives.len(), expected.primitives.len());
    assert_eq!(
      actual.appearance.texts.len(),
      expected.appearance.texts.len()
    );
    assert_eq!(
      actual.appearance.fills.len(),
      expected.appearance.fills.len()
    );
    assert_eq!(actual.unsupported_entities, 0);
    let layers = |item: &DrawingItem| {
      let mut layers: Vec<_> = item
        .appearance
        .layers
        .iter()
        .map(|layer| (layer.name.clone(), layer.color, layer.initial_visible))
        .collect();
      layers.sort_by(|a, b| a.0.cmp(&b.0));
      layers
    };
    assert_eq!(layers(&actual), layers(&expected));
    let text = |item: &DrawingItem| {
      let mut strings: Vec<_> = item
        .appearance
        .texts
        .iter()
        .map(|text| text.text.clone())
        .collect();
      strings.sort();
      strings
    };
    assert_eq!(text(&actual), text(&expected));
    let delta = (actual.bounds.min.x - expected.bounds.min.x)
      .abs()
      .max((actual.bounds.min.y - expected.bounds.min.y).abs())
      .max((actual.bounds.max.x - expected.bounds.max.x).abs())
      .max((actual.bounds.max.y - expected.bounds.max.y).abs());
    assert!(delta < 0.02, "Изменились общие габариты: {delta}");
    let mut matched = vec![false; expected.primitives.len()];
    for (index, bounds) in actual.appearance.primitive_bounds.iter().enumerate() {
      let candidates = expected
        .appearance
        .render_index
        .query(crate::spatial::neighborhood(
          bounds.center(),
          bounds.width().max(bounds.height()) * 0.5 + 0.02,
        ));
      let found = candidates.into_iter().find(|&i| {
        if matched[i] {
          return false;
        }
        let other = expected.appearance.primitive_bounds[i];
        (bounds.min.x - other.min.x).abs() < 0.02
          && (bounds.min.y - other.min.y).abs() < 0.02
          && (bounds.max.x - other.max.x).abs() < 0.02
          && (bounds.max.y - other.max.y).abs() < 0.02
          && same_display_geometry(&actual.primitives[index], &expected.primitives[i])
          && actual.appearance.styles[index].color == expected.appearance.styles[i].color
          && actual.appearance.layers[actual.appearance.styles[index].layer].name
            == expected.appearance.layers[expected.appearance.styles[i].layer].name
      });
      let i =
        found.unwrap_or_else(|| panic!("Не найден соответствующий элемент {index}: {bounds:?}"));
      matched[i] = true;
    }
    println!(
      "DWG: {} примитивов, {} текстов, {} заливок, {} слоёв; разница габаритов {delta:.9}; проверка {:?}",
      actual.primitives.len(),
      actual.appearance.texts.len(),
      actual.appearance.fills.len(),
      actual.appearance.layers.len(),
      started.elapsed()
    );
  }

  #[test]
  #[ignore = "Нужен локальный DWG_LAYER_FIXTURE; производственный файл не публикуется"]
  fn bath_hall_dwg_preserves_cyrillic_layers() {
    let path = std::env::var_os("DWG_LAYER_FIXTURE").expect("Задайте DWG_LAYER_FIXTURE");
    let item = load_drawing(Path::new(&path), |_| {}).unwrap();
    assert_eq!(item.appearance.layers.len(), 84);
    assert!(
      item
        .appearance
        .layers
        .iter()
        .any(|layer| layer.name.starts_with("Новый_"))
    );
    assert!(
      item
        .appearance
        .layers
        .iter()
        .all(|layer| !layer.name.chars().any(|ch| ('À'..='ÿ').contains(&ch))),
      "Остались искажённые названия слоёв"
    );
    assert!(
      item
        .appearance
        .layers
        .iter()
        .any(|layer| layer.name.chars().any(|ch| ('А'..='я').contains(&ch))),
      "Вместо кириллицы в слоях: {:?}",
      item
        .appearance
        .layers
        .iter()
        .take(20)
        .map(|layer| &layer.name)
        .collect::<Vec<_>>()
    );
    println!(
      "Проверено слоёв: {}; примеры: {:?}",
      item.appearance.layers.len(),
      item
        .appearance
        .layers
        .iter()
        .take(4)
        .map(|layer| &layer.name)
        .collect::<Vec<_>>()
    );
  }

  #[test]
  #[ignore = "Нужен доступный DWG_VIRTUAL_FIXTURE на подключённом виртуальном диске"]
  fn virtual_drive_dwg_opens_without_modifying_source() {
    let path = std::env::var_os("DWG_VIRTUAL_FIXTURE").expect("Задайте DWG_VIRTUAL_FIXTURE");
    let path = Path::new(&path);
    let before = fs::read(path).expect("Не удалось прочитать исходный файл");
    let result = load_drawing(path, |_| {});
    assert_eq!(fs::read(path).unwrap(), before);
    let item = result.expect("Файл читается с диска, но импорт DWG завершается ошибкой");
    assert_eq!(item.path, path);
    assert_eq!(
      item.name,
      path.file_stem().unwrap().to_string_lossy().trim()
    );
    assert!(!item.primitives.is_empty());
  }

  fn same_display_geometry(a: &crate::geometry::Primitive, b: &crate::geometry::Primitive) -> bool {
    use crate::geometry::{Point, Primitive};
    let near = |a: &Point, b: &Point| (a.x - b.x).hypot(a.y - b.y) < 0.0001;
    match (a, b) {
      (Primitive::Point(a), Primitive::Point(b)) => near(a, b),
      (
        Primitive::Path {
          points: a,
          closed: ac,
          ..
        },
        Primitive::Path {
          points: b,
          closed: bc,
          ..
        },
      ) => ac == bc && a.len() == b.len() && a.iter().zip(b).all(|(a, b)| near(a, b)),
      _ => false,
    }
  }
}

use std::{
  collections::{HashSet, VecDeque},
  path::{Path, PathBuf},
  sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
  },
};

use eframe::egui;

use crate::{
  diagnostics::{DiagnosticReport, analyze},
  dwg_import::{is_dwg, load_cancellable},
  geometry::DrawingItem,
};

pub struct LoadedDrawing {
  pub item: DrawingItem,
  pub report: Option<DiagnosticReport>,
}

type ImportResult = Result<Box<LoadedDrawing>, String>;

struct ActiveImport {
  path: PathBuf,
  result: Receiver<ImportResult>,
  phase: Arc<Mutex<String>>,
  cancelled: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct ImportQueue {
  pending: VecDeque<PathBuf>,
  active: Option<ActiveImport>,
  total: usize,
  completed: usize,
}

impl Drop for ImportQueue {
  fn drop(&mut self) {
    self.cancel();
  }
}

impl ImportQueue {
  fn running(&self) -> Option<&ActiveImport> {
    self
      .active
      .as_ref()
      .filter(|job| !job.cancelled.load(Ordering::Relaxed))
  }

  pub fn is_busy(&self) -> bool {
    self.running().is_some() || !self.pending.is_empty()
  }

  pub fn has_reader(&self) -> bool {
    self.active.is_some()
  }

  pub fn cancel(&mut self) {
    self.pending.clear();
    if let Some(active) = &self.active {
      // Чтение DXF внутри библиотеки неделимо. До выхода потока не начинаем следующий файл.
      active.cancelled.store(true, Ordering::Relaxed);
    }
    self.total = 0;
    self.completed = 0;
  }

  pub fn enqueue(&mut self, paths: Vec<PathBuf>, items: &[DrawingItem]) -> Vec<String> {
    if !self.is_busy() {
      self.total = 0;
      self.completed = 0;
    }
    let mut existing: HashSet<_> = items
      .iter()
      .map(|item| path_key(&item.path))
      .chain(self.pending.iter().map(|path| path_key(path)))
      .chain(self.running().map(|active| path_key(&active.path)))
      .collect();
    let mut errors = Vec::new();
    for path in paths {
      if !is_supported_drawing(&path) {
        errors.push(format!(
          "{}: поддерживаются только файлы .dxf и .dwg",
          path.display()
        ));
      } else if existing.insert(path_key(&path)) {
        self.pending.push_back(path);
        self.total += 1;
      }
    }
    errors
  }

  pub fn progress(&self) -> Option<(&Path, usize, usize)> {
    let path = self
      .running()
      .map(|job| &job.path)
      .or(self.pending.front())?;
    Some((path, self.completed + 1, self.total))
  }

  fn phase(&self) -> String {
    if self.active.is_some() && self.running().is_none() {
      return "Завершение предыдущей загрузки…".into();
    }
    self
      .running()
      .and_then(|active| active.phase.lock().ok().map(|text| text.clone()))
      .filter(|text| !text.is_empty())
      .unwrap_or_else(|| "Подготовка загрузки…".into())
  }

  pub fn poll(&mut self, context: &egui::Context, diagnostics: bool) -> Option<ImportResult> {
    if let Some(active) = &self.active {
      let result = match active.result.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => Err(format!(
          "{}: фоновая загрузка неожиданно завершилась",
          active.path.display()
        )),
      };
      let cancelled = active.cancelled.load(Ordering::Relaxed);
      self.active = None;
      context.request_repaint();
      if cancelled {
        // Игнорируем даже ответ, который успел прийти до нажатия «Отменить».
        return None;
      }
      self.completed += 1;
      return Some(result);
    }
    let path = self.pending.pop_front()?;
    let worker_path = path.clone();
    let wake = context.clone();
    let (sender, result) = mpsc::channel();
    let phase = Arc::new(Mutex::new(String::new()));
    let worker_phase = phase.clone();
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = cancelled.clone();
    // Один файл за раз: большие DXF не загружаются одновременно и не умножают расход памяти.
    match std::thread::Builder::new()
      .name("dxf-import".into())
      .spawn(move || {
        let update_phase = |text: &str| {
          if let Ok(mut phase) = worker_phase.lock() {
            *phase = text.to_owned();
          }
          wake.request_repaint();
        };
        let loaded = load_cancellable(&worker_path, update_phase, &worker_cancelled)
          .map(|mut item| {
            if !worker_cancelled.load(Ordering::Relaxed) {
              item.update_layer_bounds();
            }
            let report = (diagnostics && !worker_cancelled.load(Ordering::Relaxed)).then(|| {
              update_phase("Проверка геометрии чертежа…");
              if item.is_visible() {
                analyze(&item)
              } else {
                DiagnosticReport::skipped()
              }
            });
            Box::new(LoadedDrawing { item, report })
          })
          .map_err(|error| format!("{}: {error}", worker_path.display()));
        if !worker_cancelled.load(Ordering::Relaxed) {
          let _ = sender.send(loaded);
        }
        wake.request_repaint();
      }) {
      Ok(_) => {
        self.active = Some(ActiveImport {
          path,
          result,
          phase,
          cancelled,
        });
        None
      }
      Err(error) => {
        self.completed += 1;
        context.request_repaint();
        Some(Err(format!(
          "{}: не удалось запустить загрузку: {error}",
          path.display()
        )))
      }
    }
  }
}

pub fn show_loading(context: &egui::Context, queue: &ImportQueue) -> bool {
  let Some((path, index, total)) = queue.progress() else {
    return false;
  };
  let mut cancel = false;
  egui::Modal::new(egui::Id::new("dxf_loading"))
    .backdrop_color(egui::Color32::from_black_alpha(45))
    .show(context, |ui| {
      ui.set_width(360.0_f32.min((context.content_rect().width() - 50.0).max(100.0)));
      ui.horizontal(|ui| {
        ui.add(egui::Spinner::new().size(28.0));
        ui.heading(if is_dwg(path) {
          "Загрузка DWG…"
        } else {
          "Загрузка DXF…"
        });
      });
      ui.add_space(8.0);
      ui.label(format!("Файл {index} из {total}"));
      ui.add(
        egui::Label::new(
          path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy(),
        )
        .wrap(),
      );
      ui.add_space(6.0);
      ui.label(egui::RichText::new(queue.phase()).weak());
      ui.add_space(8.0);
      ui.horizontal(|ui| {
        cancel = ui.button("Отменить загрузку").clicked();
        ui.weak("Esc");
      });
    });
  // Обновление также позволяет обнаружить аварийно завершившийся поток без сигнала от него.
  context.request_repaint_after(std::time::Duration::from_millis(16));
  cancel
}

pub fn is_dxf(path: &Path) -> bool {
  path
    .extension()
    .and_then(|extension| extension.to_str())
    .is_some_and(|extension| extension.eq_ignore_ascii_case("dxf"))
}

pub fn is_supported_drawing(path: &Path) -> bool {
  is_dxf(path) || is_dwg(path)
}

// Ключ должен совпадать при импорте, возврате после удаления и проверке файла проекта.
// Обращение к диску здесь задерживало бы интерфейс на сетевых путях.
pub(crate) fn absolute_path_key(path: &Path) -> std::io::Result<PathBuf> {
  let absolute = std::path::absolute(path)?;
  #[cfg(windows)]
  let absolute = PathBuf::from(absolute.to_string_lossy().to_lowercase());
  Ok(absolute)
}

pub(crate) fn path_key(path: &Path) -> PathBuf {
  absolute_path_key(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn mixed_dwg_dxf_queue_accepts_both_formats_and_tracks_conversion_phase() {
    let mut queue = ImportQueue::default();
    assert!(
      queue
        .enqueue(vec!["первый.DWG".into(), "второй.dxf".into()], &[])
        .is_empty()
    );
    assert_eq!(queue.progress(), Some((Path::new("первый.DWG"), 1, 2)));
    let (_sender, result) = mpsc::channel();
    queue.active = Some(ActiveImport {
      path: queue.pending.pop_front().unwrap(),
      cancelled: Arc::default(),
      result,
      phase: Arc::new(Mutex::new("Преобразование DWG → DXF…".into())),
    });
    assert_eq!(queue.phase(), "Преобразование DWG → DXF…");
    assert!(is_supported_drawing(Path::new("чертёж.DWG")));
    assert!(!is_supported_drawing(Path::new("чертёж.bak")));
  }

  #[test]
  fn queued_and_active_files_are_not_added_twice() {
    let mut queue = ImportQueue::default();
    let path = PathBuf::from("первая.dxf");
    let errors = queue.enqueue(
      vec![path.clone(), path.clone(), "не чертёж.txt".into()],
      &[],
    );
    assert_eq!(errors.len(), 1);
    assert_eq!(queue.progress(), Some((path.as_path(), 1, 1)));
    let (_sender, result) = mpsc::channel();
    queue.active = Some(ActiveImport {
      path: queue.pending.pop_front().unwrap(),
      cancelled: Arc::default(),
      result,
      phase: Arc::default(),
    });
    queue.enqueue(vec![path, "вторая.DXF".into()], &[]);
    assert_eq!(queue.total, 2);
    assert_eq!(queue.pending.len(), 1);
  }

  #[test]
  fn waiting_is_non_blocking_and_failure_keeps_the_next_file() {
    let context = egui::Context::default();
    let mut queue = ImportQueue::default();
    queue.enqueue(vec!["первая.dxf".into(), "вторая.dxf".into()], &[]);
    let (sender, result) = mpsc::channel();
    queue.active = Some(ActiveImport {
      path: queue.pending.pop_front().unwrap(),
      cancelled: Arc::default(),
      result,
      phase: Arc::default(),
    });
    // Отправитель жив и ещё не отправил результат: опрос не должен ждать чтения DXF.
    assert!(queue.poll(&context, false).is_none());
    assert!(queue.is_busy());
    sender.send(Err("Повреждённый DXF".into())).unwrap();
    assert!(queue.poll(&context, false).unwrap().is_err());
    assert_eq!(queue.progress(), Some((Path::new("вторая.dxf"), 2, 2)));
    assert!(queue.is_busy());
  }

  #[test]
  fn disconnected_worker_clears_spinner_and_allows_retry() {
    let context = egui::Context::default();
    let mut queue = ImportQueue::default();
    queue.enqueue(vec!["повтор.dxf".into()], &[]);
    let (sender, result) = mpsc::channel();
    queue.active = Some(ActiveImport {
      path: queue.pending.pop_front().unwrap(),
      cancelled: Arc::default(),
      result,
      phase: Arc::default(),
    });
    drop(sender);
    assert!(queue.poll(&context, false).unwrap().is_err());
    assert!(!queue.is_busy());
    assert!(queue.progress().is_none());
    queue.enqueue(vec!["повтор.dxf".into()], &[]);
    assert_eq!(queue.progress(), Some((Path::new("повтор.dxf"), 1, 1)));
  }

  #[test]
  fn real_worker_reports_missing_file_and_finishes() {
    let context = egui::Context::default();
    let mut queue = ImportQueue::default();
    queue.enqueue(
      vec![std::env::temp_dir().join(format!("missing-{}-dxf-canvas.dxf", std::process::id()))],
      &[],
    );
    assert!(queue.poll(&context, false).is_none());
    let result = queue
      .active
      .as_ref()
      .unwrap()
      .result
      .recv_timeout(std::time::Duration::from_secs(5))
      .unwrap();
    assert!(result.is_err());
  }

  #[test]
  fn cancel_discards_success_or_error_and_waits_for_previous_reader_before_retry() {
    let context = egui::Context::default();
    for late_error in [true, false] {
      let mut queue = ImportQueue::default();
      let path = PathBuf::from("examples/measurement_demo.dxf");
      queue.enqueue(vec![path.clone(), "вторая.dwg".into()], &[]);
      let (sender, result) = mpsc::channel();
      let cancelled = Arc::new(AtomicBool::new(false));
      queue.active = Some(ActiveImport {
        path: queue.pending.pop_front().unwrap(),
        result,
        phase: Arc::default(),
        cancelled: cancelled.clone(),
      });
      queue.cancel();
      assert!(cancelled.load(Ordering::Relaxed));
      assert!(!queue.is_busy());
      assert!(queue.progress().is_none());
      queue.enqueue(vec![path.clone()], &[]);
      assert_eq!(queue.progress(), Some((path.as_path(), 1, 1)));
      assert!(queue.poll(&context, true).is_none());
      assert_eq!(queue.pending.len(), 1);
      assert!(queue.running().is_none());
      let response = if late_error {
        Err("Старая ошибка".into())
      } else {
        Ok(Box::new(LoadedDrawing {
          item: crate::dxf_import::load_dxf(&path).unwrap(),
          report: Some(Default::default()),
        }))
      };
      sender.send(response).unwrap();
      assert!(queue.poll(&context, true).is_none());
      assert_eq!(queue.completed, 0);
      assert_eq!(queue.pending.len(), 1);
      assert!(queue.poll(&context, false).is_none());
      assert!(queue.running().is_some());
      let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
      loop {
        if let Some(result) = queue.poll(&context, false) {
          assert_eq!(result.unwrap().item.path, path);
          break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(1));
      }
      assert!(!queue.is_busy());
      assert_eq!(queue.completed, 1);
    }
  }

  #[test]
  fn modal_cancels_when_parent_panel_is_disabled() {
    let context = egui::Context::default();
    let mut queue = ImportQueue::default();
    queue.enqueue(vec!["первый.dwg".into(), "второй.dxf".into()], &[]);
    let mut frame = |events| {
      let mut output = context.run_ui(
        egui::RawInput {
          events,
          screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 600.0),
          )),
          ..Default::default()
        },
        |ui| {
          ui.disable();
          if show_loading(&context, &queue) {
            queue.cancel();
          }
        },
      );
      output.textures_delta.clear();
      output
    };
    let _ = frame(vec![]);
    let _ = frame(vec![]);
    let output = frame(vec![]);
    let pos = output
      .shapes
      .iter()
      .find_map(|shape| match &shape.shape {
        egui::Shape::Text(text) if text.galley.text() == "Отменить загрузку" => {
          Some(text.pos + text.galley.size() * 0.5)
        }
        _ => None,
      })
      .unwrap();
    for pressed in [true, false] {
      let _ = frame(vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {
          pos,
          button: egui::PointerButton::Primary,
          pressed,
          modifiers: egui::Modifiers::NONE,
        },
      ]);
    }
    assert!(!queue.is_busy());
  }

  #[test]
  fn modal_shows_file_name_and_counter_only_while_busy() {
    let context = egui::Context::default();
    let mut queue = ImportQueue::default();
    queue.enqueue(vec!["длинное имя файла.dxf".into()], &[]);
    for _ in 0..2 {
      let mut output = context.run_ui(Default::default(), |_| {
        show_loading(&context, &queue);
      });
      output.textures_delta.clear();
      let text = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
          egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
          _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ");
      if !text.is_empty() {
        assert!(text.contains("Загрузка DXF"));
        assert!(text.contains("Файл 1 из 1"));
        assert!(text.contains("длинное имя файла.dxf"));
        assert!(text.contains("Отменить загрузку"));
        return;
      }
    }
    panic!("Окно загрузки не отрисовано");
  }
}

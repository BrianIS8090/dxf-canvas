use std::{
  path::{Path, PathBuf},
  sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
  },
  time::{Duration, Instant},
};

use super::DxfCanvasApp;
use eframe::egui;
use model::Workspace;
use storage::{Kind, Loaded};

mod model;
mod storage;
mod ui;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct State {
  session: Option<PathBuf>,
  current: Option<(PathBuf, u32)>,
  prompt: Option<Prompt>,
  pending: Option<Request>,
  job: Option<Job>,
  message: Option<(Instant, String)>,
  exit_approved: bool,
  close_after_save: bool,
}

enum Prompt {
  Open(PathBuf),
  Restore,
  SaveFailed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Operation {
  Open,
  Save,
  Close,
}

struct Request {
  path: PathBuf,
  operation: Operation,
}

enum Outcome {
  Opened(Box<Loaded>),
  Saved(u32),
}

struct Job {
  request: Request,
  progress: Arc<Mutex<String>>,
  cancel: Arc<AtomicBool>,
  result: Receiver<Result<Outcome, String>>,
}

impl Drop for Job {
  fn drop(&mut self) {
    self.cancel.store(true, Ordering::Relaxed);
  }
}

impl State {
  pub(super) fn local() -> Self {
    // Тесты создают собственный сеанс во временном каталоге.
    #[cfg(test)]
    let session = None;
    #[cfg(not(test))]
    let session = std::env::var_os("LOCALAPPDATA")
      .filter(|value| !value.is_empty())
      .map(|value| PathBuf::from(value).join("DXF-Canvas/last-session.dxfcanvas"));
    Self {
      session,
      ..Default::default()
    }
  }

  fn operation(&self) -> Option<Operation> {
    self
      .pending
      .as_ref()
      .map(|request| request.operation)
      .or_else(|| {
        self
          .job
          .as_ref()
          .filter(|job| !job.cancel.load(Ordering::Relaxed))
          .map(|job| job.request.operation)
      })
  }

  pub(super) fn modal(&self) -> bool {
    self.prompt.is_some() || self.operation().is_some() || self.exit_approved
  }

  pub(super) fn has_worker(&self) -> bool {
    self.job.is_some()
  }

  pub(super) fn forget_current(&mut self) {
    self.current = None;
    self.message = None;
  }

  fn cancel_open(&mut self) {
    if self.operation() == Some(Operation::Open) {
      self.pending = None;
      if let Some(job) = &self.job {
        job.cancel.store(true, Ordering::Relaxed);
      }
    }
  }

  fn schedule(&mut self, path: PathBuf, operation: Operation) {
    self.message = None;
    self.pending = Some(Request { path, operation });
  }

  fn fail(&mut self, operation: Operation, error: String, errors: &mut Vec<String>) {
    self.close_after_save = false;
    if operation == Operation::Close {
      self.prompt = Some(Prompt::SaveFailed(error));
    } else {
      errors.push(error);
    }
  }
}

impl DxfCanvasApp {
  pub(super) fn startup_paths(&mut self, mut paths: Vec<PathBuf>) {
    if paths
      .iter()
      .any(|path| crate::loading::is_supported_drawing(path))
    {
      paths.retain(|path| crate::loading::is_supported_drawing(path));
    } else {
      paths.retain(|path| storage::is_project(path));
    }
    if paths.is_empty() {
      if self.project.session.as_deref().is_some_and(Path::is_file) {
        self.project.prompt = Some(Prompt::Restore);
      }
    } else {
      self.add_paths(paths);
    }
  }

  pub(super) fn accept_project_paths(&mut self, paths: &[PathBuf]) -> bool {
    if !paths.iter().any(|path| storage::is_project(path)) {
      return false;
    }
    if paths.len() != 1 || self.imports.is_busy() || self.checking.is_busy() || self.project.modal()
    {
      self.errors.push(
        "Открывайте один проект отдельно от чертежей, после завершения текущей операции.".into(),
      );
    } else if !self.items.is_empty() || self.can_undo() {
      self.project.prompt = Some(Prompt::Open(paths[0].clone()));
    } else {
      self.project.schedule(paths[0].clone(), Operation::Open);
    }
    true
  }

  fn start_project_job(&self, context: &egui::Context, request: Request) -> Result<Job, String> {
    let workspace = if request.operation == Operation::Open {
      None
    } else {
      Some(Workspace::capture(self)?)
    };
    let expected = self
      .project
      .current
      .as_ref()
      .filter(|(path, _)| *path == request.path)
      .map(|(_, checksum)| *checksum);
    let (sender, result) = mpsc::channel();
    let job = Job {
      request,
      progress: Arc::default(),
      cancel: Arc::default(),
      result,
    };
    let operation = job.request.operation;
    let path = job.request.path.clone();
    let cancelled = job.cancel.clone();
    let progress = job.progress.clone();
    let wake = context.clone();
    std::thread::Builder::new()
      .name("dxf-project".into())
      .spawn(move || {
        let report = |status: &str| {
          if let Ok(mut phase) = progress.lock() {
            *phase = status.to_owned();
          }
          wake.request_repaint();
        };
        let response = if let Some(workspace) = workspace {
          let kind = if operation == Operation::Close {
            Kind::Session
          } else {
            Kind::Project
          };
          storage::write(&path, kind, expected, workspace, &cancelled, report).map(Outcome::Saved)
        } else {
          storage::load(&path, &cancelled, report).map(|loaded| Outcome::Opened(Box::new(loaded)))
        };
        let _ = sender.send(response.map_err(|error| format!("{}\n{error}", path.display())));
        wake.request_repaint();
      })
      .map_err(|error| format!("Не удалось начать работу с проектом. {error}"))?;
    Ok(job)
  }

  pub(super) fn poll_project(&mut self, context: &egui::Context) {
    if let Some(job) = &self.project.job {
      let response = match job.result.try_recv() {
        Ok(response) => response,
        Err(TryRecvError::Disconnected) => Err("Обработка проекта прервана.".into()),
        Err(TryRecvError::Empty) => {
          context.request_repaint_after(Duration::from_millis(50));
          return;
        }
      };
      let job = self.project.job.take().unwrap();
      // Ответ мог попасть в очередь за мгновение до нажатия «Отменить».
      if !job.cancel.load(Ordering::Relaxed) {
        let path = &job.request.path;
        match response {
          Ok(Outcome::Opened(loaded)) => {
            loaded.scene.activate(loaded.workspace, self);
            self.project.current =
              (loaded.kind == Kind::Project).then(|| (path.clone(), loaded.checksum));
          }
          Ok(Outcome::Saved(_)) if job.request.operation == Operation::Close => {
            self.project.exit_approved = true;
            context.send_viewport_cmd(egui::ViewportCommand::Close);
          }
          Ok(Outcome::Saved(checksum)) => {
            self.project.current = Some((path.clone(), checksum));
            self.project.message = Some((
              Instant::now(),
              format!("Проект сохранён. {}", path.display()),
            ));
            context.request_repaint_after(Duration::from_secs(5));
            if std::mem::take(&mut self.project.close_after_save) {
              self.schedule_session();
            }
          }
          Err(error) => self
            .project
            .fail(job.request.operation, error, &mut self.errors),
        }
      }
      context.request_repaint();
    }
    // Отменённое чтение DXF в библиотеке неделимо. Новый читатель дожидается его выхода.
    if (!self.imports.has_reader() || self.project.operation() != Some(Operation::Open))
      && let Some(request) = self.project.pending.take()
    {
      let operation = request.operation;
      match self.start_project_job(context, request) {
        Ok(job) => self.project.job = Some(job),
        Err(error) => self.project.fail(operation, error, &mut self.errors),
      }
      context.request_repaint();
    }
  }

  fn schedule_session(&mut self) {
    self.cancel_imports();
    self.project.prompt = None;
    if let Some(path) = self.project.session.clone() {
      self.project.schedule(path, Operation::Close);
    } else {
      self.project.prompt = Some(Prompt::SaveFailed("Не найдена папка приложения.".into()));
    }
  }

  pub(super) fn project_close(&mut self, context: &egui::Context) {
    if self.project.exit_approved {
      return;
    }
    if context.input(|input| input.viewport().close_requested()) {
      self.project.cancel_open();
      if self.items.is_empty() && self.project.operation().is_none() {
        return;
      }
      context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
      if self.project.operation() == Some(Operation::Save) {
        self.project.close_after_save = true;
      } else if self.project.operation().is_none()
        && !matches!(self.project.prompt, Some(Prompt::SaveFailed(_)))
      {
        self.schedule_session();
      }
    }
    // При скрытом окне eframe вызывает только logic. Виден ли холст, на сохранение не влияет.
    if self.project.operation() == Some(Operation::Close) || self.project.close_after_save {
      self.poll_project(context);
    }
  }
}

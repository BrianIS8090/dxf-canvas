use super::*;
use egui::{Key, KeyboardShortcut, Modifiers};

impl DxfCanvasApp {
  pub(in crate::app) fn project_shortcut(&mut self, context: &egui::Context) -> bool {
    let pressed = |modifiers, key| {
      context.input_mut(|input| input.consume_shortcut(&KeyboardShortcut::new(modifiers, key)))
    };
    let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
    if pressed(ctrl_shift, Key::O) {
      self.choose_project();
    } else if pressed(ctrl_shift, Key::S) {
      self.save_project(true);
    } else if pressed(Modifiers::CTRL, Key::S) {
      self.save_project(false);
    } else {
      return false;
    }
    true
  }

  fn choose_project(&mut self) {
    if let Some(path) = rfd::FileDialog::new()
      .set_title("Открыть проект")
      .add_filter("Проект DXF Холст", &[storage::EXTENSION])
      .pick_file()
    {
      if !storage::is_project(&path) {
        self.errors.push("Выберите файл проекта .dxfcanvas.".into());
        return;
      }
      self.accept_project_paths(&[path]);
    }
  }

  fn save_project(&mut self, save_as: bool) {
    if self.items.is_empty() {
      self
        .errors
        .push("Сначала добавьте чертежи на холст.".into());
      return;
    }
    let current = self.project.current.as_ref().map(|(path, _)| path);
    if !save_as && let Some(path) = current {
      self.project.schedule(path.clone(), Operation::Save);
      return;
    }
    let name = current
      .and_then(|path| path.file_name())
      .and_then(|name| name.to_str())
      .unwrap_or("Проект.dxfcanvas");
    if let Some(mut path) = rfd::FileDialog::new()
      .set_title("Сохранить проект как")
      .add_filter("Проект DXF Холст", &[storage::EXTENSION])
      .set_file_name(name)
      .save_file()
    {
      if path.extension().is_none() && !path.exists() {
        path.set_extension(storage::EXTENSION);
        if path.exists() {
          self
            .errors
            .push("Такой проект уже есть. Выберите его в диалоге и подтвердите замену.".into());
          return;
        }
      }
      if self.project.session.as_deref() == Some(path.as_path()) {
        self
          .errors
          .push("Это файл автоматического восстановления. Выберите другое имя проекта.".into());
        return;
      }
      self.project.schedule(path, Operation::Save);
    }
  }

  pub(in crate::app) fn project_message(&self) -> Option<&str> {
    self
      .project
      .message
      .as_ref()
      .filter(|(time, _)| time.elapsed() < Duration::from_secs(5))
      .map(|(_, message)| message.as_str())
  }

  pub(in crate::app) fn show_project_actions(&mut self, ui: &mut egui::Ui) {
    ui.label(egui::RichText::new("Проект").strong());
    if let Some((path, _)) = &self.project.current {
      ui.add(egui::Label::new(path.file_name().unwrap_or_default().to_string_lossy()).truncate())
        .on_hover_text(path.display().to_string());
    }
    let action = |ui: &mut egui::Ui, title: &str, shortcut: &str, enabled| {
      ui.add_enabled(enabled, egui::Button::new(title).shortcut_text(shortcut))
        .clicked()
    };
    let can_save = !self.items.is_empty();
    if action(ui, "Открыть проект…", "Ctrl+Shift+O", true) {
      ui.close();
      self.choose_project();
    }
    if action(ui, "Сохранить проект", "Ctrl+S", can_save) {
      ui.close();
      self.save_project(false);
    }
    if action(ui, "Сохранить проект как…", "Ctrl+Shift+S", can_save) {
      ui.close();
      self.save_project(true);
    }
    if action(
      ui,
      "Восстановить последний сеанс…",
      "",
      self.project.session.as_deref().is_some_and(Path::is_file),
    ) {
      ui.close();
      self.project.prompt = Some(Prompt::Restore);
    }
  }

  pub(in crate::app) fn show_project_dialogs(&mut self, context: &egui::Context) {
    if !self.project.modal() || self.project.exit_approved {
      return;
    }
    let escape = context.input(|input| input.key_pressed(Key::Escape));
    egui::Modal::new(egui::Id::new("workspace_project")).show(context, |ui| {
      ui.set_width(420.0_f32.min((context.content_rect().width() - 50.0).max(100.0)));
      if let Some(prompt) = self.project.prompt.take() {
        if escape {
          return;
        }
        let mut keep = true;
        match &prompt {
          Prompt::SaveFailed(message) => {
            ui.heading("Не удалось сохранить сеанс");
            ui.label(message);
            ui.label("Прежний снимок не изменён. Можно вернуться на холст и сохранить проект отдельно.");
            ui.horizontal_wrapped(|ui| {
              if ui.button("Вернуться на холст").clicked() {
                keep = false;
              }
              if ui.button("Выйти без снимка").clicked() {
                keep = false;
                self.project.exit_approved = true;
                context.send_viewport_cmd(egui::ViewportCommand::Close);
              }
            });
          }
          Prompt::Open(_) | Prompt::Restore => {
            let (path, confirm) = if let Prompt::Open(path) = &prompt {
              ui.heading("Открыть проект?");
              ui.label(path.display().to_string());
              (Some(path.clone()), "Заменить холст")
            } else {
              ui.heading("Восстановить последний сеанс?");
              ui.label("Восстановятся расположение чертежей, вид, слои и завершённые размеры.");
              (self.project.session.clone(), "Восстановить")
            };
            if !self.items.is_empty() || self.can_undo() {
              ui.label("После успешного открытия текущий холст и история отмены будут заменены. Сохраните нужные изменения перед открытием.");
            }
            ui.horizontal_wrapped(|ui| {
              let decline = if self.items.is_empty() { "Пропустить" } else { "Оставить текущий холст" };
              if ui.button(decline).clicked() {
                keep = false;
              }
              if ui.button(confirm).clicked() && let Some(path) = path {
                keep = false;
                self.project.schedule(path, Operation::Open);
              }
            });
          }
        }
        if keep {
          self.project.prompt = Some(prompt);
        }
      } else if let Some(operation) = self.project.operation() {
        ui.horizontal(|ui| {
          ui.spinner();
          ui.heading(match operation {
            Operation::Open => "Открытие проекта…",
            Operation::Save => "Сохранение проекта…",
            Operation::Close => "Сохранение сеанса…",
          });
        });
        if let Some(job) = &self.project.job && let Ok(progress) = job.progress.lock() {
          ui.label(progress.as_str());
        }
        if operation == Operation::Open && (escape || ui.button("Отменить открытие · Esc").clicked()) {
          self.project.cancel_open();
        }
      }
    });
    if self.project.prompt.is_none() {
      context.request_repaint();
    }
  }
}

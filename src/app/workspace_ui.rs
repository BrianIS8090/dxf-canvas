use super::history::FileChange;
use super::*;
use crate::icons::{Icon, button as icon_button};

#[derive(Clone, Copy, Default, PartialEq)]
enum InspectorTab {
  #[default]
  Files,
  Layers,
  Check,
}

#[derive(Clone, Copy)]
enum ClearTarget {
  Canvas,
  Dimensions,
}

pub(super) struct WorkspaceUi {
  tab: InspectorTab,
  file_filter: String,
  pub(super) editing_search: bool,
  pub(super) unit_prompt: Option<properties::UnitPrompt>,
  pub(super) current_view: Option<Bounds>,
  properties_open: bool,
  pub(super) layer_owner: Option<usize>,
  pub(super) help_open: bool,
  clear_target: Option<ClearTarget>,
  inspector_visible: bool,
  pub(super) focus_bounds: Option<Bounds>,
  pub(super) theme_dirty: bool,
  pub(super) show_source_geometry: bool,
  pub(super) show_curve_seams: bool,
  pub(super) origin: super::origin::OriginCheck,
}

impl Default for WorkspaceUi {
  fn default() -> Self {
    Self {
      tab: InspectorTab::Files,
      file_filter: String::new(),
      editing_search: false,
      unit_prompt: None,
      current_view: None,
      properties_open: false,
      layer_owner: None,
      help_open: false,
      clear_target: None,
      inspector_visible: true,
      focus_bounds: None,
      theme_dirty: false,
      show_source_geometry: false,
      show_curve_seams: false,
      origin: Default::default(),
    }
  }
}

impl DxfCanvasApp {
  pub(super) fn follow_region_target(&mut self, before: Option<(usize, usize)>) {
    let target = self.measurements.region_target();
    if before != target
      && let Some((index, _)) = target
    {
      self.selected_item = Some(index);
    }
  }

  fn toggle_check(&mut self) {
    if self.diagnostics.enabled {
      self.checking.cancel();
      self.diagnostics.clear();
    } else if self.visible_file_indices().next().is_some() {
      self.diagnostics.enabled = true;
      self.refresh_checks();
      self.interaction = None;
      self.workspace.tab = InspectorTab::Check;
      self.workspace.inspector_visible = true;
    }
  }

  pub(super) fn show_toolbar(&mut self, root: &mut egui::Ui) {
    let palette = Palette::get(root.ctx());
    let loaded = !self.items.is_empty();
    let visible_count = self.visible_file_indices().count();
    egui::Panel::top("toolbar")
      .frame(
        egui::Frame::new()
          .fill(palette.panel)
          .inner_margin(egui::Margin::symmetric(12, 6)),
      )
      .show(root, |ui| {
        let wide = ui.available_width() >= 1020.0;
        ui.horizontal(|ui| {
          ui.label(RichText::new("DXF Холст").size(17.0).strong());
          ui.menu_button(
            RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
              .small()
              .color(palette.muted),
            |ui| {
              ui.set_max_width(450.0);
              if icon_button(ui, Icon::Download, "Обновления…", true, true, false).clicked()
              {
                self.updates.open = true;
                ui.close();
              }
              ui.separator();
              egui::ScrollArea::vertical()
                .max_height(420.0)
                .show(ui, |ui| {
                  ui.label(include_str!("../../THIRD_PARTY_NOTICES.md"));
                  ui.collapsing("Лицензия приложения", |ui| {
                    ui.label(include_str!("../../LICENSE"));
                  });
                  ui.collapsing("Lucide — ISC / MIT", |ui| {
                    ui.label(include_str!("../../assets/lucide/LICENSE.txt"));
                  });
                  ui.collapsing("Open Sans — OFL 1.1", |ui| {
                    ui.label(include_str!("../../docs/licenses/OPEN-SANS-OFL.txt"));
                  });
                  ui.collapsing("ACadSharp / CSUtilities", |ui| {
                    ui.label(include_str!("../../docs/licenses/ACADSHARP-LICENSE.txt"));
                  });
                  ui.collapsing(".NET NativeAOT", |ui| {
                    ui.label(include_str!("../../docs/licenses/DOTNET-LICENSE.txt"));
                    ui.label(include_str!(
                      "../../docs/licenses/DOTNET-NATIVE-NOTICES.txt"
                    ));
                  });
                });
            },
          );
          ui.separator();
          if icon_button(ui, Icon::Open, "Добавить файлы", true, true, false)
            .on_hover_text("DWG / DXF · Ctrl+O\nТакже можно перетащить файлы в окно.")
            .clicked()
          {
            self.choose_files();
          }
          ui.separator();
          if icon_button(ui, Icon::Fit, "Вписать всё", wide, visible_count > 0, false)
            .on_hover_text("Вписать видимые чертежи · Ctrl+0")
            .clicked()
          {
            self.needs_fit = true;
          }
          if icon_button(
            ui,
            Icon::Arrange,
            "Разложить",
            wide,
            visible_count > 0,
            false,
          )
          .on_hover_text(
            "Разложить видимые файлы и вписать их в окно. Углы поворота и масштабы сохранятся.",
          )
          .clicked()
          {
            self.needs_layout = true;
            self.needs_fit = true;
          }
          ui.menu_button(
            (
              Icon::Settings.image(ui.ctx(), 16.0).tint(palette.muted),
              "Холст",
            ),
            |ui| {
              self.show_project_actions(ui);
              ui.separator();
              ui.checkbox(&mut self.workspace.inspector_visible, "Боковая панель");
              ui.separator();
              ui.label(RichText::new("Подписи на холсте").strong());
              ui.add(
                egui::Slider::new(&mut self.label_font_size, 8.0..=36.0)
                  .step_by(1.0)
                  .suffix(" px"),
              );
              ui.label(RichText::new("Один размер для всех файлов и измерений").small());
              ui.separator();
              if icon_button(ui, Icon::Trash, "Очистить холст…", true, loaded, false).clicked()
              {
                self.workspace.clear_target = Some(ClearTarget::Canvas);
                ui.close();
              }
            },
          );
          ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let dark = palette.dark;
            if icon_button(
              ui,
              if dark { Icon::Sun } else { Icon::Moon },
              if dark {
                "Светлая тема"
              } else {
                "Тёмная тема"
              },
              false,
              true,
              false,
            )
            .on_hover_text(if dark {
              "Светлая тема"
            } else {
              "Тёмная тема"
            })
            .clicked()
            {
              crate::theme::apply(ui.ctx(), !dark);
              self.workspace.theme_dirty = true;
            }
            if icon_button(
              ui,
              Icon::Help,
              "Справка · F1",
              false,
              true,
              self.workspace.help_open,
            )
            .on_hover_text("Справка · F1")
            .clicked()
            {
              self.workspace.help_open = true;
            }
            if self.updates.available()
              && icon_button(ui, Icon::Download, "Доступно обновление", false, true, true)
                .on_hover_text("Доступно обновление")
                .clicked()
            {
              self.updates.open = true;
            }
          });
        });
        ui.separator();
        ui.horizontal(|ui| {
          for (tool, icon, label, description) in [
            (
              Tool::Select,
              Icon::Select,
              "Выбор",
              "V · Перемещать и масштабировать файлы",
            ),
            (
              Tool::Align,
              Icon::Focus,
              "Совместить",
              "M · Выберите точку на перемещаемом чертеже и точку на другом. Нужны два файла.",
            ),
            (
              Tool::Linear,
              Icon::Linear,
              "Линейный",
              "L · Две точки с привязками, затем положение размера",
            ),
            (
              Tool::Diameter,
              Icon::Diameter,
              "Диаметр",
              "D · Диаметр круглого отверстия",
            ),
            (
              Tool::Radius,
              Icon::Radius,
              "Радиус",
              "R · Радиус круговой дуги",
            ),
            (
              Tool::Angle,
              Icon::Angle,
              "Угол",
              "G · Первая точка, вершина, третья точка",
            ),
            (
              Tool::Region,
              Icon::Region,
              "Площадь",
              "A · Площадь и периметр детали или контура",
            ),
          ] {
            if icon_button(
              ui,
              icon,
              label,
              wide,
              if tool == Tool::Align {
                visible_count >= 2
              } else {
                visible_count > 0 || tool == Tool::Select
              },
              self.measurements.tool == tool,
            )
            .on_hover_text(format!(
              "{label}\n{description}\nEsc — отменить построение, повторно — к выбору"
            ))
            .on_disabled_hover_text(if tool == Tool::Align {
              "Для совмещения нужны два видимых файла."
            } else {
              "Сначала откройте чертёж и покажите нужные слои."
            })
            .clicked()
            {
              self.finish_motion();
              self.measurements.set_tool(tool);
              self.interaction = None;
            }
          }
          ui.separator();
          if icon_button(ui, Icon::Undo, "Отменить", false, self.can_undo(), false)
            .on_hover_text(if self.measurements.has_draft() {
              "Ctrl+Z · Отменить текущее построение"
            } else {
              "Ctrl+Z · Отменить последнее действие на холсте"
            })
            .clicked()
          {
            self.undo_active_tool();
          }
          ui.menu_button(
            (
              Icon::Dimensions.image(ui.ctx(), 16.0).tint(palette.muted),
              format!("Размеры: {}", self.measurements.completed.len()),
            ),
            |ui| {
              ui.label("Размеры рассчитаны по исходной геометрии.");
              if !self.inactive_dimensions.is_empty() {
                let saved: usize = self.inactive_dimensions.values().map(Vec::len).sum();
                ui.label(format!("Размеров на других вкладках: {saved}"));
              }
              ui.label("Масштаб детали на холсте на результат не влияет.");
              if icon_button(
                ui,
                Icon::Trash,
                "Убрать все размеры…",
                true,
                !self.measurements.completed.is_empty() || !self.inactive_dimensions.is_empty(),
                false,
              )
              .clicked()
              {
                self.workspace.clear_target = Some(ClearTarget::Dimensions);
                ui.close();
              }
            },
          );
          ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icon_button(
              ui,
              Icon::Sidebar,
              "Боковая панель",
              false,
              loaded,
              self.workspace.inspector_visible && loaded,
            )
            .on_hover_text("Показать или скрыть боковую панель")
            .clicked()
            {
              self.workspace.inspector_visible = !self.workspace.inspector_visible;
            }
            if icon_button(
              ui,
              Icon::Check,
              "Проверить",
              wide,
              visible_count > 0 || self.diagnostics.enabled,
              self.diagnostics.enabled,
            )
            .on_hover_text("Подсветить проблемные места. Повторное нажатие выключает подсветку.")
            .clicked()
            {
              self.toggle_check();
            }
          });
        });
        if self.measurements.tool == Tool::Region {
          ui.separator();
          let before = self.measurements.region_target();
          region_mode_controls(ui, &mut self.measurements, &self.items);
          self.follow_region_target(before);
        }
      });
  }

  pub(super) fn show_inspector(&mut self, root: &mut egui::Ui) {
    self.workspace.editing_search = false;
    if self.items.is_empty() || !self.workspace.inspector_visible {
      return;
    }
    egui::Panel::right("files")
      .default_size(304.0)
      .min_size(280.0)
      .max_size(460.0)
      .frame(
        egui::Frame::new()
          .fill(Palette::get(root.ctx()).panel)
          .inner_margin(12.0),
      )
      .show(root, |ui| {
        ui.horizontal(|ui| {
          ui.label(RichText::new("Чертежи").size(16.0).strong());
          ui.label(
            RichText::new(self.items.len().to_string())
              .small()
              .color(Palette::get(ui.ctx()).muted),
          );
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
          for (tab, icon, label) in [
            (InspectorTab::Files, Icon::Files, "Файлы"),
            (InspectorTab::Layers, Icon::Layers, "Слои"),
            (InspectorTab::Check, Icon::Check, "Проверка"),
          ] {
            if icon_button(ui, icon, label, true, true, self.workspace.tab == tab).clicked() {
              self.workspace.tab = tab;
            }
          }
        });
        ui.separator();
        if self.isolation.is_some() {
          if ui.button("Выйти из изоляции").clicked() {
            self.change_files(FileChange::Restore);
          }
        } else if self.items.iter().any(|item| item.appearance.hidden)
          && ui.button("Показать все файлы").clicked()
        {
          self.change_files(FileChange::ShowAll);
        }
        match self.workspace.tab {
          InspectorTab::Files => self.files_panel(ui),
          InspectorTab::Layers => self.layers_panel(ui),
          InspectorTab::Check => self.check_panel(ui),
        }
      });
    self.workspace.editing_search = matches!(
      self.workspace.tab,
      InspectorTab::Files | InspectorTab::Layers
    ) && root.ctx().egui_wants_keyboard_input();
  }

  pub(super) fn show_visibility_recovery(&mut self, ui: &mut egui::Ui, rect: Rect) {
    let all_hidden = self.items.iter().all(|item| item.appearance.hidden);
    let action = if self.isolation.is_some() {
      "Выйти из изоляции"
    } else if all_hidden {
      "Показать все файлы"
    } else {
      "Открыть слои"
    };
    let button = Rect::from_center_size(rect.center(), Vec2::new(205.0, 36.0));
    if ui.put(button, egui::Button::new(action)).clicked() {
      if self.isolation.is_some() {
        self.change_files(FileChange::Restore);
      } else if all_hidden {
        self.change_files(FileChange::ShowAll);
      } else {
        self.workspace.inspector_visible = true;
        self.workspace.tab = InspectorTab::Layers;
        self.layer_filter.clear();
      }
    }
  }

  fn files_panel(&mut self, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
      ui.add(
        Icon::Search
          .image(ui.ctx(), 16.0)
          .tint(Palette::get(ui.ctx()).muted),
      );
      let width = (ui.available_width() - 38.0).max(80.0);
      ui.add(
        egui::TextEdit::singleline(&mut self.workspace.file_filter)
          .hint_text("Найти файл по названию")
          .desired_width(width),
      );
      if icon_button(
        ui,
        Icon::Close,
        "Сбросить поиск",
        false,
        !self.workspace.file_filter.is_empty(),
        false,
      )
      .on_hover_text("Сбросить поиск")
      .clicked()
      {
        self.workspace.file_filter.clear();
      }
    });
    ui.add_space(6.0);
    let query = self.workspace.file_filter.trim().to_lowercase();
    let mut remove = None;
    let mut visibility = None;
    let mut focus = None;
    let mut scale_change = None;
    let mut space_change = None;
    let mut unit_change = None;
    let mut measure = false;
    let mut matches = 0;
    egui::ScrollArea::vertical()
      .id_salt("file_list")
      .show(ui, |ui| {
        for (index, item) in self.items.iter().enumerate() {
          if !query.is_empty() && !item.name.to_lowercase().contains(&query) {
            continue;
          }
          matches += 1;
          let selected = item.is_visible() && self.selected_item == Some(index);
          egui::Frame::new()
            .fill(if selected {
              Palette::get(ui.ctx()).selected
            } else {
              Palette::get(ui.ctx()).card
            })
            .stroke(Stroke::new(
              1.0,
              if selected {
                Palette::get(ui.ctx()).accent
              } else {
                Palette::get(ui.ctx()).border
              },
            ))
            .corner_radius(6.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
              ui.horizontal_top(|ui| {
                let width = (ui.available_width() - 38.0).max(60.0);
                let response = ui
                  .allocate_ui_with_layout(
                    Vec2::new(width, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                      // Резервируем место перед крестиком, не растягивая текст по ширине.
                      ui.set_min_width(width);
                      ui.add(
                        egui::Label::new(RichText::new(&item.name).strong())
                          .wrap()
                          .halign(egui::Align::Min)
                          .selectable(false)
                          .sense(Sense::click()),
                      )
                    },
                  )
                  .inner
                  .on_hover_cursor(egui::CursorIcon::PointingHand)
                  .on_hover_text(format!(
                    "{}\nДвойной щелчок — приблизить файл",
                    item.path.display()
                  ));
                if response.clicked() && item.is_visible() {
                  self.selected_item = Some(index);
                }
                if response.double_clicked() && item.is_visible() {
                  self.selected_item = Some(index);
                  focus = Some(index);
                }
                if icon_button(ui, Icon::Close, "Убрать файл с холста", false, true, false)
                  .on_hover_text(
                    "Убрать с холста вместе с размерами этого файла. Файл на диске останется.",
                  )
                  .clicked()
                {
                  remove = Some(index);
                }
              });
              ui.label(
                RichText::new(format!(
                  "{} × {} {} · {:.0}%",
                  properties::dimension(item.bounds.width() * item.units.factor()),
                  properties::dimension(item.bounds.height() * item.units.factor()),
                  item.units.label(),
                  item.scale * 100.0
                ))
                .small()
                .color(Palette::get(ui.ctx()).muted),
              ).on_hover_text("Исходные габариты всей вкладки и ручной масштаб на холсте. Поворот и масштаб не меняют размеры.");
              if let Some(space) = properties::space_picker(ui, item, index) {
                space_change = Some((index, space));
              }
              if item.unsupported_entities > 0 {
                ui.colored_label(
                  Palette::get(ui.ctx()).warning,
                  format!("Не показано сущностей: {}", item.unsupported_entities),
                );
              }
              if selected {
                ui.horizontal(|ui| {
                  if ui
                    .add(egui::Button::new("Свойства").selected(self.workspace.properties_open))
                    .on_hover_text("Поворот, замер области, длина реза, высоты и результат проверки")
                    .clicked()
                  {
                    self.workspace.properties_open = !self.workspace.properties_open;
                  }
                  if let Some(units) = properties::unit_picker(ui, item, index) {
                    unit_change = Some((index, units));
                  }
                });
                if self.workspace.properties_open {
                  measure = properties::show(ui, index, item, &self.measurements, &self.diagnostics);
                }
              }
              ui.horizontal_wrapped(|ui| {
                if self.isolation.is_some() {
                  if item.appearance.hidden {
                    if ui
                      .button("Изолировать")
                      .on_hover_text("Показывать только этот файл")
                      .clicked()
                    {
                      visibility = Some(FileChange::Isolate(index));
                    }
                  } else {
                    ui.weak("Изолирован");
                  }
                } else if item.appearance.hidden {
                  if ui.button("Показать").clicked() {
                    visibility = Some(FileChange::Show(index));
                  }
                  ui.weak("Скрыт");
                } else {
                  if ui.button("Скрыть").clicked() {
                    visibility = Some(FileChange::Hide(index));
                  }
                  if self.items.len() > 1 && ui.button("Изолировать").clicked() {
                    visibility = Some(FileChange::Isolate(index));
                  }
                }
                if !item.appearance.hidden
                  && !item.is_visible()
                  && ui.button("Открыть слои").clicked()
                {
                  self.workspace.tab = InspectorTab::Layers;
                  self.workspace.layer_owner = Some(index);
                  self.selected_item = None;
                  self.layer_filter.clear();
                }
              });
              if selected {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                  if icon_button(ui, Icon::Focus, "Приблизить", true, true, false).clicked()
                  {
                    focus = Some(index);
                  }
                  if icon_button(ui, Icon::Layers, "Слои файла", true, true, false).clicked()
                  {
                    self.workspace.tab = InspectorTab::Layers;
                  }
                });
                if ui
                  .add(
                    egui::Button::new("Точки и дуги").selected(self.workspace.show_source_geometry),
                  )
                  .on_hover_text("Показать или скрыть исходные точки, центры, дуги и управляющие точки выбранного чертежа")
                  .clicked()
                {
                  self.workspace.show_source_geometry = !self.workspace.show_source_geometry;
                }
                if self.workspace.show_source_geometry {
                  let palette = Palette::get(ui.ctx());
                  ui.horizontal_wrapped(|ui| {
                    ui.colored_label(palette.accent, "● Точки");
                    ui.colored_label(palette.success, "+ Центры");
                    ui.colored_label(
                      palette.drawing_color(Color32::from_rgb(146, 57, 175)),
                      "⌒ Дуги",
                    );
                    ui.colored_label(palette.warning, "□ Управляющие");
                  });
                }
                ui.separator();
                ui.label(RichText::new("Масштаб на холсте").small().strong());
                let mut scale = item.scale;
                ui.horizontal(|ui| {
                  let slider = ui.add(
                    egui::Slider::new(&mut scale, MIN_ITEM_SCALE..=MAX_ITEM_SCALE)
                      .logarithmic(true)
                      .show_value(false),
                  );
                  #[cfg(test)]
                  ui.ctx()
                    .data_mut(|data| data.insert_temp(egui::Id::new("scale_slider"), slider.rect));
                  if slider.changed() {
                    scale_change = Some((index, scale, true));
                  }
                  ui.label(format!("{:.0}%", scale * 100.0));
                });
                ui.horizontal(|ui| {
                  if icon_button(ui, Icon::Minus, "Уменьшить деталь", false, true, false)
                    .on_hover_text("Уменьшить деталь на холсте")
                    .clicked()
                  {
                    scale_change = Some((index, (item.scale / 1.1).max(MIN_ITEM_SCALE), false));
                  }
                  if ui.button("100%").clicked() {
                    scale_change = Some((index, 1.0, false));
                  }
                  if icon_button(ui, Icon::Plus, "Увеличить деталь", false, true, false)
                    .on_hover_text("Увеличить деталь на холсте")
                    .clicked()
                  {
                    scale_change = Some((index, (item.scale * 1.1).min(MAX_ITEM_SCALE), false));
                  }
                });
                ui.label(
                  RichText::new("Исходные размеры не меняются")
                    .small()
                    .color(Palette::get(ui.ctx()).muted),
                );
                if !item.appearance.warnings.is_empty() {
                  ui.collapsing(
                    format!("Импорт: {} предупреждений", item.appearance.warnings.len()),
                    |ui| {
                      for warning in &item.appearance.warnings {
                        ui.colored_label(Palette::get(ui.ctx()).warning, warning);
                      }
                    },
                  );
                }
              }
            });
          ui.add_space(8.0);
        }
        if matches == 0 {
          ui.label("Файлы не найдены. Измените или сбросьте поиск.");
        }
      });
    if let Some(change) = visibility {
      self.change_files(change);
    }
    if let Some((index, space)) = space_change {
      match self.switch_space(index, space) {
        Ok(()) => self.focus_item(index),
        Err(error) => self.errors.push(error),
      }
    }
    if let Some((index, units)) = unit_change {
      self.confirm_units(index, units);
    }
    if measure {
      self.finish_motion();
      self.measurements.set_tool(Tool::Region);
      self.interaction = None;
    }
    if let Some((index, scale, slider)) = scale_change {
      self.begin_motion(index, history::Gesture::Slider);
      let item = &mut self.items[index];
      let center = item.canvas_bounds().center();
      item.set_scale_keeping_anchor(scale, center, item.world_point(center));
      self.update_motion();
      if !slider {
        self.finish_motion();
      }
      if self.measurements.tool == Tool::Align {
        self.measurements.set_tool(Tool::Align);
      }
    }
    if !ui.input(|input| input.pointer.button_down(PointerButton::Primary)) {
      self.finish_slider();
    }
    if let Some(index) = focus {
      self.focus_item(index);
    }
    if let Some(index) = remove {
      self.remove_item(index);
    }
  }

  fn selected_file_picker(&mut self, ui: &mut egui::Ui) -> Option<usize> {
    let layers = self.workspace.tab == InspectorTab::Layers;
    let selectable = |item: &DrawingItem| !item.appearance.hidden && (layers || item.is_visible());
    let mut index = self
      .selected_item
      .or(self.workspace.layer_owner.filter(|_| layers))
      .filter(|&i| self.items.get(i).is_some_and(selectable))
      .or_else(|| self.items.iter().position(selectable))?;
    let width = ui.available_width();
    egui::ComboBox::from_id_salt("inspector_file")
      .width(width)
      .truncate()
      .selected_text(&self.items[index].name)
      .show_ui(ui, |ui| {
        ui.set_max_width(width);
        for (i, item) in self.items.iter().enumerate() {
          if !selectable(item) {
            continue;
          }
          if ui
            .add(egui::Button::selectable(index == i, &item.name).truncate())
            .on_hover_text(&item.name)
            .clicked()
          {
            index = i;
          }
        }
      })
      .response
      .on_hover_text(&self.items[index].name);
    if self.workspace.layer_owner != Some(index) {
      self.layer_filter.clear();
    }
    self.workspace.layer_owner = Some(index);
    self.selected_item = self.items[index].is_visible().then_some(index);
    ui.add_space(6.0);
    Some(index)
  }

  fn layers_panel(&mut self, ui: &mut egui::Ui) {
    let Some(index) = self.selected_file_picker(ui) else {
      return;
    };
    ui.label(
      RichText::new("Видимость слоёв выбранного файла")
        .small()
        .color(Palette::get(ui.ctx()).muted),
    );
    ui.label(
      RichText::new("Скрытые слои не участвуют в новых измерениях и проверке.")
        .small()
        .color(Palette::get(ui.ctx()).muted),
    );
    ui.add_space(8.0);
    if let Some(change) =
      crate::cad_render::layers_ui(ui, &self.items[index], &mut self.layer_filter)
    {
      self.change_layers(index, change);
    }
  }

  fn check_panel(&mut self, ui: &mut egui::Ui) {
    egui::ScrollArea::vertical()
      .id_salt("check_panel")
      .show(ui, |ui| {
        let changed = ui
          .checkbox(
            &mut self.workspace.origin.enabled,
            "Положение относительно (0, 0)",
          )
          .changed();
        ui.checkbox(
          &mut self.workspace.show_curve_seams,
          "Начало и конец замкнутых кривых",
        );
        if changed {
          self.workspace.origin.invalidate();
        }
        if (self.workspace.origin.enabled || self.workspace.show_curve_seams)
          && let Some(index) = self.selected_file_picker(ui)
        {
          if self.workspace.origin.enabled
            && let Some(bounds) =
              self
                .workspace
                .origin
                .panel(ui, index, &self.items[index], changed)
          {
            self.workspace.focus_bounds = Some(bounds);
            self.diagnostics.clear_selection();
            self.interaction = None;
          }
          if self.workspace.show_curve_seams {
            self.seam_panel(ui, index);
          }
        }
        self.geometry_check_panel(ui);
      });
  }

  fn geometry_check_panel(&mut self, ui: &mut egui::Ui) {
    ui.separator();
    ui.heading("Проверка геометрии");
    if crate::diagnostics_ui::show_check_options(
      ui,
      &mut self.diagnostics.options,
      &self.items,
      self.workspace.current_view,
    ) && self.diagnostics.enabled
    {
      self.refresh_checks();
    }
    let available = match self.diagnostics.options.file {
      Some(index) => self.items.get(index).is_some_and(DrawingItem::is_visible),
      None => self.visible_file_indices().next().is_some(),
    };
    if !available {
      ui.colored_label(
        Palette::get(ui.ctx()).warning,
        "Покажите файл и его слои или измените выбор файлов.",
      );
    }
    if !self.diagnostics.enabled {
      ui.add_space(8.0);
      if icon_button(
        ui,
        Icon::Check,
        "Запустить проверку",
        true,
        available,
        false,
      )
      .on_hover_text("Проверить разрывы, совпадения, пересечения и высоты Z")
      .clicked()
      {
        self.toggle_check();
      }
      ui.label(
        RichText::new("Исходные DWG и DXF не изменяются.")
          .small()
          .color(Palette::get(ui.ctx()).muted),
      );
      return;
    }
    if self.diagnostics.reports.is_empty() {
      ui.small("Ожидание результатов проверки…");
      return;
    }
    show_legend(ui, &mut self.diagnostics);
    for (index, item) in self.items.iter().enumerate() {
      if !item.is_visible() {
        continue;
      }
      ui.add(
        egui::Label::new(RichText::new(format!("№{} · {}", index + 1, item.name)).strong())
          .truncate(),
      )
      .on_hover_text(item.path.display().to_string());
      if let Some(report) = self.diagnostics.reports.get(index) {
        let selected = self
          .diagnostics
          .selected
          .filter(|s| s.item == index)
          .map(|s| s.finding);
        if let Some(finding) =
          show_file_report(ui, report, index, selected, self.diagnostics.filter)
        {
          self.selected_item = Some(index);
          self.diagnostics.select(index, finding);
        }
      }
      ui.separator();
    }
  }

  fn seam_panel(&mut self, ui: &mut egui::Ui, index: usize) {
    let item = &self.items[index];
    let seams: Vec<_> = super::geometry_ui::seams(item).collect();
    if seams.is_empty() {
      ui.label("На видимых слоях нет замкнутых кривых с заданным началом.");
    } else {
      ui.label(RichText::new("Н — начало · К — конец · Н/К — общая точка").small());
      let mut focus = None;
      egui::CollapsingHeader::new(format!("Стыки кривых ({})", seams.len()))
        .id_salt(("curve_seams", index))
        .default_open(true)
        .show(ui, |ui| {
          let row_height =
            ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y;
          egui::ScrollArea::vertical()
            .id_salt(("curve_seam_rows", index))
            .max_height(150.0)
            .show_rows(ui, row_height, seams.len(), |ui, rows| {
              for i in rows {
                let (primitive, [start, end]) = seams[i];
                let source = &item.appearance.source_curves[&primitive];
                let label = if source.handle == 0 {
                  format!("{} · {}", source.kind, i + 1)
                } else {
                  format!("{} · #{:X}", source.kind, source.handle)
                };
                if ui
                  .button(label)
                  .on_hover_text(format!(
                    "Начало {} {}\nКонец {} {}",
                    origin::coordinates(start, item.units),
                    item.units.label(),
                    origin::coordinates(end, item.units),
                    item.units.label()
                  ))
                  .clicked()
                {
                  focus = Some([start, end]);
                }
              }
            });
        });
      if let Some(ends) = focus {
        let mut bounds = Bounds::from_points(ends).unwrap();
        let center = bounds.center();
        let half = 4.0 / item.units.factor();
        bounds.include(Point::new(center.x - half, center.y - half));
        bounds.include(Point::new(center.x + half, center.y + half));
        self.workspace.focus_bounds = Some(item.world_bounds(bounds));
        self.diagnostics.clear_selection();
        self.interaction = None;
      }
    }
    ui.separator();
  }

  fn focus_item(&mut self, index: usize) {
    if let Some(item) = self.items.get(index).filter(|item| item.is_visible()) {
      let bounds = item.world_bounds(item.canvas_bounds());
      self.view_center = bounds.center();
      // Точный размер доступного холста учитывается при следующей отрисовке.
      self.workspace.focus_bounds = Some(bounds);
      self.diagnostics.clear_selection();
      self.interaction = None;
    }
  }

  pub(super) fn focus_workspace_selection(&mut self, canvas: Rect) {
    if let Some(bounds) = self.workspace.focus_bounds.take() {
      self.zoom = ((canvas.width() - 2.0 * CANVAS_PADDING).max(1.0)
        / bounds.width().max(1.0e-9) as f32)
        .min((canvas.height() - 2.0 * CANVAS_PADDING).max(1.0) / bounds.height().max(1.0e-9) as f32)
        .clamp(MIN_ZOOM, MAX_ZOOM);
      self.view_center = bounds.center();
      self.needs_fit = false;
    }
  }

  pub(super) fn workspace_dialog_open(&self) -> bool {
    self.workspace.help_open
      || self.workspace.clear_target.is_some()
      || self.workspace.unit_prompt.is_some()
      || self.updates.open
      || self.project.modal()
  }

  pub(super) fn show_status(&mut self, root: &mut egui::Ui) {
    let palette = Palette::get(root.ctx());
    egui::Panel::bottom("workspace_status")
      .frame(
        egui::Frame::new()
          .fill(palette.panel)
          .inner_margin(egui::Margin::symmetric(12, 7)),
      )
      .show(root, |ui| {
        ui.horizontal(|ui| {
          let (icon, label) = match self.measurements.tool {
            Tool::Select => (Icon::Select, "Выбор"),
            Tool::Align => (Icon::Focus, "Совместить"),
            Tool::Linear => (Icon::Linear, "Линейный"),
            Tool::Diameter => (Icon::Diameter, "Диаметр"),
            Tool::Radius => (Icon::Radius, "Радиус"),
            Tool::Angle => (Icon::Angle, "Угол"),
            Tool::Region => (Icon::Region, "Площадь"),
          };
          ui.add(icon.image(ui.ctx(), 14.0).tint(palette.accent));
          ui.label(RichText::new(label).small().color(palette.accent));
          ui.separator();
          let hint = self
            .project_message()
            .or(self.measurements.notice.as_deref())
            .unwrap_or(self.measurements.hint());
          ui.add(
            egui::Label::new(RichText::new(hint).small().color(
              if self.measurements.notice.is_some() {
                palette.warning
              } else {
                palette.muted
              },
            ))
            .truncate(),
          )
          .on_hover_text(hint);
        });
      });
  }

  pub(super) fn show_workspace_dialogs(&mut self, context: &egui::Context) {
    self.show_unit_dialog(context);
    if !self.updates.open && context.input(|input| input.key_pressed(egui::Key::Escape)) {
      self.workspace.clear_target = None;
    }
    egui::Window::new("Управление и измерения").open(&mut self.workspace.help_open).collapsible(false).resizable(true).default_width(550.0).show(context, |ui| {
      if ui.button("Проверить обновления…").clicked() {
        self.updates.open = true;
      }
      let height = (context.content_rect().height() - 125.0).clamp(150.0, 480.0);
      egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
        ui.heading("Холст");
        for (key, action) in [
          ("Ctrl+O", "Добавить DWG / DXF"), ("Ctrl+0", "Вписать видимые файлы"),
          ("Ctrl+Shift+O", "Открыть проект .dxfcanvas"),
          ("Ctrl+S / Ctrl+Shift+S", "Сохранить проект / сохранить как…"),
          ("Колесо", "Приблизить участок под курсором"),
          ("Средняя кнопка мыши", "Перемещать холст"),
          ("V · левая кнопка мыши", "Выбрать и двигать файл"),
          ("M · Совместить", "Укажите точку на перемещаемом чертеже и точку на другом."),
          ("Ctrl+колесо / угловые маркеры", "Масштабировать файл на холсте"),
          ("Круглый маркер справа", "Повернуть файл вокруг центра. Shift — шаг 45°"),
          ("L / D / R / G / A", "Линейный / диаметр / радиус / угол / площадь"),
          ("Ctrl+Z", "Отменить построение или последнее действие на холсте"),
          ("Esc", "Завершить поиск, остановить загрузку или отменить построение. Повторно — к выбору"),
          ("F1", "Открыть или закрыть справку"),
        ] { ui.horizontal_wrapped(|ui| { ui.label(RichText::new(key).strong()); ui.label(action); }); }
        ui.separator();
        ui.heading("Проекты");
        ui.label("Проект .dxfcanvas хранит ссылки на DXF и DWG. Исходники должны остаться на прежних местах без изменений. При запуске без файлов можно восстановить предыдущий сеанс или пропустить его.");
        ui.label("Отмена доступна для 96 последних действий и до четырёх убранных файлов. Очистка холста и открытие проекта начинают новую историю.");
        ui.separator();
        ui.heading("Модель, листы и единицы");
        ui.label("В карточке файла выберите модель или лист. У каждой вкладки свои размеры и слои. Объекты оформления могут отображаться частично. Уточните причины в предупреждениях импорта.");
        ui.label("Единицы определяют физические размеры всех вкладок файла. Если меняется допуск, площади придётся измерить заново. Ctrl+Z вернёт прежние единицы и замеры.");
        ui.separator();
        ui.heading("Видимость");
        ui.label("Во вкладке «Файлы» можно скрыть чертёж или оставить его одного. В «Слоях» кнопка «Только» изолирует один слой. Выход из изоляции вернёт прежнюю видимость.");
        ui.separator();
        ui.heading("Привязки");
        ui.label("Для линейного размера укажите две точки и место подписи. Концы, середины, центры и квадранты определяются автоматически. После первой точки доступна привязка «Перпендикуляр» к линии.");
        ui.separator();
        ui.heading("Два режима площади");
        ui.label("«Деталь с отверстиями» считает площадь материала S и длину реза P по внешней и внутренним границам. Прорези включаются в P по одному разу.");
        ui.label("«Отдельный контур» измеряет площадь и периметр одной границы без учёта отверстий и прорезей. Подходит для отдельных элементов плана.");
        ui.label("Щёлкните внутри области, затем разместите подпись. S — в м², P — в м. Для файлов без единиц остаются ед. DXF² и ед. DXF. «Свойства» показывают выбранную область или последний замер вкладки.");
        ui.label("При наложении чертежей первым выбирается выделенный файл. Кнопка «Другой файл» меняет цель. При разных высотах выберите один уровень Z или общую проекцию XY.");
        ui.separator();
        ui.heading("Проверка геометрии");
        ui.label("Профиль «План» снижает важность свободных концов, пересечений, коротких участков и разных Z. «Деталь» выделяет их для проверки. Профиль не влияет на инструмент площади.");
        ui.label("Проверяйте все видимые файлы или один. «Область на экране» закрепляет участок холста. После приближения нажмите «Обновить область» для смены границ или «Целиком» для возврата.");
        ui.label("Категория ограничивает список и подсветку. При предупреждении о неполной проверке уточните причину или сузьте участок.");
        ui.separator();
        ui.label(RichText::new("Масштаб на холсте не изменяет исходную геометрию и результаты измерений. Скрытые слои исключены из новых измерений и проверки.").color(Palette::get(ui.ctx()).accent));
      });
    });
    if let Some(target) = self.workspace.clear_target {
      egui::Modal::new(egui::Id::new("confirm_clear")).show(context, |ui| {
        ui.set_max_width(420.0);
        ui.heading(match target { ClearTarget::Canvas => "Очистить холст?", ClearTarget::Dimensions => "Убрать все размеры?" });
        ui.label(match target {
          ClearTarget::Canvas => "Файлы будут убраны с холста вместе с расстановкой и измерениями. История отмены очистится. Исходные файлы на диске останутся.",
          ClearTarget::Dimensions => "Будут убраны размеры на всех вкладках чертежей. Чертежи и их расположение останутся.",
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
          if ui.button("Оставить").clicked() { self.workspace.clear_target = None; }
          if ui.button("Очистить").clicked() {
            if matches!(target, ClearTarget::Canvas) {
              self.project.forget_current();
              self.history = Default::default();
              self.isolation = None;
              self.workspace.layer_owner = None;
              self.items.clear(); self.world_bounds = None; self.selected_item = None;
              self.workspace.origin = Default::default();
              self.measurements.set_tool(Tool::Select);
              self.interaction = None; self.checking.cancel(); self.diagnostics.clear(); self.workspace.file_filter.clear();
              self.workspace.focus_bounds = None;
              self.measurements.clear();
              self.inactive_dimensions.clear();
            } else {
              self.clear_dimensions();
            }
            self.workspace.clear_target = None;
          }
        });
      });
    }
  }
}

#[cfg(test)]
#[path = "inspector_tests.rs"]
mod inspector_tests;

#[cfg(test)]
mod tests {
  use super::*;

  pub(super) fn frame(
    app: &mut DxfCanvasApp,
    context: &egui::Context,
    width: f32,
    events: Vec<egui::Event>,
  ) -> egui::FullOutput {
    render(app, context, Vec2::new(width, 820.0), events, false)
  }

  pub(super) fn render(
    app: &mut DxfCanvasApp,
    context: &egui::Context,
    size: Vec2,
    events: Vec<egui::Event>,
    with_canvas: bool,
  ) -> egui::FullOutput {
    let mut output = context.run_ui(
      egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        events,
        ..Default::default()
      },
      |ui| {
        app.handle_shortcuts_and_drop(context);
        app.show_toolbar(ui);
        app.show_inspector(ui);
        app.show_status(ui);
        if with_canvas {
          egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| app.draw_canvas(ui));
        }
        app.show_workspace_dialogs(context);
      },
    );
    output.textures_delta.clear();
    output
  }

  pub(super) fn click_label(
    app: &mut DxfCanvasApp,
    context: &egui::Context,
    width: f32,
    label: &str,
  ) {
    click_in(app, context, Vec2::new(width, 820.0), label, false);
  }

  pub(super) fn click_in(
    app: &mut DxfCanvasApp,
    context: &egui::Context,
    size: Vec2,
    label: &str,
    with_canvas: bool,
  ) {
    let _ = render(app, context, size, vec![], with_canvas);
    let output = render(app, context, size, vec![], with_canvas);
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
      .unwrap_or_else(|| panic!("Кнопка не найдена: {label}"));
    assert!(
      Rect::from_min_size(Pos2::ZERO, size).contains(point),
      "Кнопка «{label}» за пределами окна {size:?} — {point:?}"
    );
    for pressed in [true, false] {
      let _ = render(
        app,
        context,
        size,
        vec![
          egui::Event::PointerMoved(point),
          egui::Event::PointerButton {
            pos: point,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
          },
        ],
        with_canvas,
      );
    }
  }

  #[test]
  fn theme_button_preserves_workspace_and_works_in_a_narrow_window() {
    for width in [760.0, 1280.0] {
      let mut app = super::super::tests::focus_test_app();
      app.measurements.set_tool(Tool::Region);
      app.items[1].rotation = crate::geometry::Rotation::new(0.7);
      let label_font_size = app.label_font_size;
      let placement = format!(
        "{:?}",
        (
          app.items[1].offset,
          app.items[1].rotation,
          app.items[1].scale,
          app.view_center,
          app.zoom
        )
      );
      let context = egui::Context::default();
      configure_fonts_and_style(&context);
      for (label, dark) in [("Тёмная тема", true), ("Светлая тема", false)] {
        click_label(&mut app, &context, width, label);
        assert_eq!(Palette::get(&context).dark, dark);
        assert!(app.workspace.theme_dirty);
        assert_eq!(app.measurements.tool, Tool::Region);
        assert_eq!(app.measurements.completed.len(), 1);
        assert_eq!(app.label_font_size, label_font_size);
        assert_eq!(
          format!(
            "{:?}",
            (
              app.items[1].offset,
              app.items[1].rotation,
              app.items[1].scale,
              app.view_center,
              app.zoom
            )
          ),
          placement
        );
        let output = frame(&mut app, &context, width, vec![]);
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.fill == Palette::new(dark).panel)));
      }
    }
  }

  #[test]
  fn compact_toolbar_targets_fit_at_windows_display_scales() {
    for width in [760.0, 1024.0, 1280.0] {
      for scale in [1.0, 1.5, 2.0] {
        let mut app = super::super::tests::focus_test_app();
        let context = egui::Context::default();
        configure_fonts_and_style(&context);
        context.set_pixels_per_point(scale);
        let _ = frame(&mut app, &context, width, vec![]);
        let _ = frame(&mut app, &context, width, vec![]);
        let mut buttons = Vec::new();
        for label in [
          "Добавить файлы",
          "Вписать всё",
          "Разложить",
          "Справка · F1",
          "Тёмная тема",
          "Выбор",
          "Совместить",
          "Линейный",
          "Диаметр",
          "Радиус",
          "Угол",
          "Площадь",
          "Отменить",
          "Проверить",
          "Боковая панель",
        ] {
          let rect = context
            .data_mut(|data| data.get_temp::<Rect>(egui::Id::new(("control", label))))
            .unwrap();
          assert!(
            rect.left() >= 0.0 && rect.right() <= width,
            "Кнопка {label} вне окна: {rect:?}, ширина {width}"
          );
          assert!(
            rect.width() >= 32.0 && rect.height() >= 32.0,
            "Маленькая цель: {label}"
          );
          assert!(rect.bottom() <= 100.0, "Панель слишком высокая: {rect:?}");
          for (other, previous) in &buttons {
            assert!(
              !rect.intersects(*previous),
              "Кнопки {label} и {other} пересекаются"
            );
          }
          buttons.push((label, rect));
        }
      }
    }
  }

  #[test]
  fn icon_tools_sidebar_and_undo_remain_operable_in_a_narrow_window() {
    let mut app = super::super::tests::focus_test_app();
    // Создаём новый размер через обычную команду, чтобы кнопка отменяла действие пользователя.
    app.measurements.completed.clear();
    let view = ViewTransform::new(4.0, Pos2::ZERO);
    for point in [
      Point::new(20.0, 30.0),
      Point::new(30.0, 30.0),
      Point::new(25.0, 40.0),
    ] {
      app.measurement_click(view, view.world_to_screen(app.items[1].world_point(point)));
    }
    assert!(app.can_undo());
    let context = egui::Context::default();
    configure_fonts_and_style(&context);
    for (label, tool) in [
      ("Совместить", Tool::Align),
      ("Линейный", Tool::Linear),
      ("Диаметр", Tool::Diameter),
      ("Радиус", Tool::Radius),
      ("Угол", Tool::Angle),
      ("Площадь", Tool::Region),
      ("Выбор", Tool::Select),
    ] {
      click_label(&mut app, &context, 760.0, label);
      assert_eq!(app.measurements.tool, tool);
      assert_eq!(app.measurements.completed.len(), 1);
    }
    click_label(&mut app, &context, 760.0, "Боковая панель");
    assert!(!app.workspace.inspector_visible);
    click_label(&mut app, &context, 760.0, "Боковая панель");
    assert!(app.workspace.inspector_visible);
    click_label(&mut app, &context, 760.0, "Отменить");
    assert!(app.measurements.completed.is_empty());
    assert_eq!(app.items.len(), 2);
  }

  #[test]
  fn workspace_file_visibility_buttons_keep_selection_and_return_even_with_search() {
    let mut app = super::super::tests::focus_test_app();
    app.diagnostics.clear();
    let context = egui::Context::default();
    configure_fonts_and_style(&context);
    app.recalculate_world_bounds();
    let world = app.world_bounds;
    click_label(&mut app, &context, 760.0, "Скрыть");
    assert_eq!(app.world_bounds, Some(app.items[1].placed_bounds()));
    assert_ne!(app.selected_item, Some(0));
    click_label(&mut app, &context, 760.0, "Показать");
    assert_eq!(app.world_bounds, world);
    assert_eq!(app.selected_item, Some(0));
    click_label(&mut app, &context, 760.0, "Изолировать");
    assert_eq!(app.world_bounds, Some(app.items[0].placed_bounds()));
    app.workspace.file_filter = "спрятаны все карточки".into();
    click_label(&mut app, &context, 760.0, "Выйти из изоляции");
    assert_eq!(app.world_bounds, world);
    assert_eq!(app.measurements.completed.len(), 1);
  }

  #[test]
  fn workspace_slider_drag_is_one_undo_step() {
    check_slider_drag(super::super::tests::focus_test_app());
  }

  #[test]
  fn workspace_slider_preserves_pivot_with_distant_hidden_geometry() {
    check_slider_drag(super::super::visibility_tests::distant_hidden_app());
  }

  fn check_slider_drag(mut app: DxfCanvasApp) {
    app.diagnostics.clear();
    let pivot = app.items[0].canvas_bounds().center();
    let original = app.items[0].world_point(pivot);
    let offset = app.items[0].offset;
    let dimensions = app.measurements.completed.len();
    app.measurements.set_tool(Tool::Select);
    let context = egui::Context::default();
    configure_fonts_and_style(&context);
    let _ = frame(&mut app, &context, 1280.0, vec![]);
    let _ = frame(&mut app, &context, 1280.0, vec![]);
    let rect = context
      .data_mut(|data| data.get_temp::<Rect>(egui::Id::new("scale_slider")))
      .unwrap();
    let mut pos = rect.center();
    let button = |pos, pressed| egui::Event::PointerButton {
      pos,
      pressed,
      button: PointerButton::Primary,
      modifiers: Modifiers::NONE,
    };
    let _ = frame(
      &mut app,
      &context,
      1280.0,
      vec![egui::Event::PointerMoved(pos), button(pos, true)],
    );
    for _ in 0..4 {
      pos.x += 6.0;
      let _ = frame(
        &mut app,
        &context,
        1280.0,
        vec![egui::Event::PointerMoved(pos)],
      );
    }
    let _ = frame(&mut app, &context, 1280.0, vec![button(pos, false)]);
    assert!(app.items[0].scale > 1.0);
    assert!(distance(app.items[0].world_point(pivot), original) < 1e-8);
    click_label(&mut app, &context, 1280.0, "Отменить");
    assert_eq!(app.items[0].scale, 1.0);
    assert_eq!(app.items[0].offset, offset);
    assert_eq!(app.measurements.completed.len(), dimensions);
  }

  #[test]
  fn workspace_buttons_preserve_visible_center_even_after_rotation() {
    let mut app = super::super::visibility_tests::distant_hidden_app();
    app.items[0].rotation = crate::geometry::Rotation::new(0.47);
    let rotation = app.items[0].rotation.radians();
    let center = app.items[0].canvas_bounds().center();
    let original = app.items[0].world_point(center);
    let offset = app.items[0].offset;
    let context = egui::Context::default();
    configure_fonts_and_style(&context);
    for label in ["Увеличить деталь", "100%", "Уменьшить деталь"] {
      click_label(&mut app, &context, 1280.0, label);
      assert!(distance(app.items[0].world_point(center), original) < 1e-8);
      assert!(distance(app.items[0].local_point(original), center) < 1e-8);
      assert_eq!(app.items[0].rotation.radians(), rotation);
      assert_eq!(app.items[0].bounds.max.y, 1_000_000.0);
    }
    assert!(app.items[0].scale < 1.0);
    for _ in 0..3 {
      click_label(&mut app, &context, 1280.0, "Отменить");
    }
    assert_eq!(app.items[0].scale, 1.0);
    assert_eq!(app.items[0].offset, offset);
  }

  #[test]
  fn workspace_scale_buttons_undo_each_click_and_skip_unchanged_values() {
    let mut app = super::super::tests::focus_test_app();
    app.diagnostics.clear();
    app.measurements.set_tool(Tool::Select);
    let context = egui::Context::default();
    configure_fonts_and_style(&context);
    for label in ["Увеличить деталь", "Увеличить деталь", "100%", "100%"]
    {
      click_label(&mut app, &context, 1280.0, label);
    }
    assert_eq!(app.items[0].scale, 1.0);
    for scale in [1.21, 1.1, 1.0] {
      click_label(&mut app, &context, 1280.0, "Отменить");
      assert!((app.items[0].scale - scale).abs() < 1e-8);
      assert_eq!(app.measurements.completed.len(), 1);
    }
  }

  #[test]
  fn inspector_tabs_preserve_active_measurement_and_completed_dimensions() {
    for width in [760.0, 1280.0] {
      let mut app = super::super::tests::focus_test_app();
      app.measurements.set_tool(Tool::Region);
      let context = egui::Context::default();
      configure_fonts_and_style(&context);
      for label in ["Слои", "Проверка", "Файлы"] {
        click_label(&mut app, &context, width, label);
        assert_eq!(app.measurements.tool, Tool::Region);
        assert_eq!(app.measurements.completed.len(), 1);
      }
    }
  }

  #[test]
  fn search_and_focus_change_only_the_view_not_source_or_measurements() {
    let mut app = super::super::tests::focus_test_app();
    app.workspace.file_filter = "нет такого файла".into();
    let before = (app.items[1].offset, app.items[1].scale);
    let context = egui::Context::default();
    let _ = frame(&mut app, &context, 1280.0, vec![]);
    assert_eq!(app.items.len(), 2);
    app.focus_item(1);
    app.focus_workspace_selection(Rect::from_min_size(Pos2::ZERO, Vec2::new(700.0, 500.0)));
    assert!(app.zoom.is_finite() && app.zoom > 0.0);
    assert_eq!(app.view_center, app.items[1].placed_bounds().center());
    assert_eq!((app.items[1].offset, app.items[1].scale), before);
    assert_eq!(app.measurements.completed.len(), 1);
  }

  #[test]
  fn cancelled_clear_keeps_all_files_and_measurements() {
    let mut app = super::super::tests::focus_test_app();
    app.workspace.clear_target = Some(ClearTarget::Canvas);
    let context = egui::Context::default();
    click_label(&mut app, &context, 1280.0, "Оставить");
    assert!(app.workspace.clear_target.is_none());
    assert_eq!(app.items.len(), 2);
    assert_eq!(app.measurements.completed.len(), 1);
  }

  #[test]
  fn file_names_wrap_left_aligned_with_the_metadata() {
    let mut app = super::super::tests::focus_test_app();
    app.items[0].name = "2 мм (ст3)_13 шт_26-122_Уголок крепежный с длинным названием".into();
    let context = egui::Context::default();
    configure_fonts_and_style(&context);
    let _ = frame(&mut app, &context, 760.0, vec![]);
    let output = frame(&mut app, &context, 760.0, vec![]);
    let title = output
      .shapes
      .iter()
      .find_map(|shape| match &shape.shape {
        egui::Shape::Text(text) if text.galley.text() == app.items[0].name => Some(text),
        _ => None,
      })
      .expect("Название файла должно отображаться");
    assert!(title.galley.rows.len() > 1);
    assert!(
      !title.galley.job.justify,
      "Название нельзя растягивать по ширине строки"
    );
    for row in &title.galley.rows {
      assert!(
        row.pos.x.abs() < 0.1,
        "Строка названия смещена от левого края"
      );
    }
    let metadata = output
      .shapes
      .iter()
      .find_map(|shape| match &shape.shape {
        egui::Shape::Text(text) if text.galley.text().starts_with("100.0 × 50.0") => Some(text),
        _ => None,
      })
      .unwrap();
    assert!((title.pos.x - metadata.pos.x).abs() < 0.1);
  }

  #[test]
  fn arrange_button_is_available_without_a_menu_and_preserves_scales_and_rotations() {
    for width in [760.0, 1280.0] {
      let mut app = super::super::tests::focus_test_app();
      app.items[1].rotation = crate::geometry::Rotation::new(0.6);
      let rotation = app.items[1].rotation.radians();
      let scale = app.items[1].scale;
      let before = app.items[1].offset;
      let context = egui::Context::default();
      configure_fonts_and_style(&context);
      click_label(&mut app, &context, width, "Разложить");
      assert!(app.needs_layout && app.needs_fit);
      app.perform_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(700.0, 500.0)));
      assert_ne!(app.items[1].offset, before);
      assert_eq!(app.items[1].rotation.radians(), rotation);
      assert_eq!(app.items[1].scale, scale);
      assert_eq!(app.measurements.completed.len(), 1);
    }
  }

  #[test]
  fn long_file_names_do_not_expand_the_layers_panel() {
    let mut app = super::super::tests::focus_test_app();
    app.items[0].name = "3 мм (амг2м)_13 шт_26-122_Основание под установку источника света_ОченьДлинноеНазваниеБезПробелов".repeat(3);
    let context = egui::Context::default();
    configure_fonts_and_style(&context);
    for width in [240.0, 280.0, 360.0, 440.0] {
      let mut used_width = 0.0;
      let mut output = context.run_ui(
        egui::RawInput {
          screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 800.0))),
          ..Default::default()
        },
        |ui| {
          ui.set_width(width);
          app.layers_panel(ui);
          used_width = ui.min_rect().width();
        },
      );
      output.textures_delta.clear();
      assert!(
        used_width <= width + 1.0,
        "Панель шириной {width} раздвинулась до {used_width}"
      );
    }
  }

  #[test]
  fn file_cards_with_long_names_keep_panel_width_and_natural_letter_spacing() {
    let context = egui::Context::default();
    configure_fonts_and_style(&context);
    for width in [240.0, 280.0, 360.0, 440.0] {
      for name in [
        "2 мм (ст3)_7 шт_26-122_Усиливающая шайба.",
        "3 мм (амг2м)_13 шт_26-122_Основание под установку источника света.",
        "ОченьДлинноеНазваниеДеталиБезПробелов_ОченьДлинноеНазваниеДеталиБезПробелов",
      ] {
        let mut app = super::super::tests::focus_test_app();
        app.items[0].name = name.into();
        let mut used_width = 0.0;
        let mut output = context.run_ui(
          egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 1000.0))),
            ..Default::default()
          },
          |ui| {
            ui.set_width(width);
            app.files_panel(ui);
            used_width = ui.min_rect().width();
          },
        );
        output.textures_delta.clear();
        assert!(
          used_width <= width + 1.0,
          "Карточка раздвинула панель: {used_width} > {width}"
        );
        let text = output
          .shapes
          .iter()
          .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == name => Some(text),
            _ => None,
          })
          .unwrap();
        assert!(!text.galley.job.justify);
        assert!(
          !text.galley.elided,
          "В карточке должно оставаться полное имя"
        );
        for row in &text.galley.rows {
          assert!(row.pos.x.abs() < 0.1);
        }
      }
    }
  }

  #[test]
  fn long_file_picker_menu_is_bounded_and_can_select_another_file() {
    let context = egui::Context::default();
    configure_fonts_and_style(&context);
    let mut app = super::super::tests::focus_test_app();
    app.items[0].name = "Имя первого файла с длинным названием_".repeat(5);
    app.items[1].name = "Имя второго файла с длинным названием_".repeat(5);
    let mut render = |events| {
      let mut rect = Rect::NOTHING;
      let mut output = context.run_ui(
        egui::RawInput {
          screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 800.0))),
          events,
          ..Default::default()
        },
        |ui| {
          ui.set_width(260.0);
          app.selected_file_picker(ui);
          rect = ui.min_rect();
        },
      );
      output.textures_delta.clear();
      (rect, output)
    };
    let (rect, _) = render(vec![]);
    let point = rect.center_top() + Vec2::new(0.0, 10.0);
    let pointer_event = |pos, pressed| egui::Event::PointerButton {
      pos,
      button: PointerButton::Primary,
      pressed,
      modifiers: Modifiers::NONE,
    };
    render(vec![
      egui::Event::PointerMoved(point),
      pointer_event(point, true),
    ]);
    render(vec![pointer_event(point, false)]);
    let (_, output) = render(vec![]);
    let text = output
      .shapes
      .iter()
      .find_map(|shape| match &shape.shape {
        egui::Shape::Text(text) if text.galley.text().starts_with("Имя второго файла") => {
          Some(text)
        }
        _ => None,
      })
      .expect("Список выбора должен открываться");
    assert!(text.galley.elided);
    assert!(text.galley.size().x < 260.0);
    let point = text.pos + text.galley.size() * 0.5;
    render(vec![
      egui::Event::PointerMoved(point),
      pointer_event(point, true),
    ]);
    render(vec![pointer_event(point, false)]);
    assert_eq!(app.selected_item, Some(1));
  }
}

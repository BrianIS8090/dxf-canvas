use super::*;
use crate::{
  cad_scene::SpaceInfo,
  diagnostics::CheckProfile,
  geometry::LengthUnit,
  measurement::{DimensionKind, level_label, region_labels},
  region::{RegionElevation, RegionMeasurement},
};

fn space_name(info: &SpaceInfo) -> String {
  if info.is_model {
    "Модель".into()
  } else {
    format!("Лист · {}", info.name)
  }
}

pub(super) fn space_picker(ui: &mut egui::Ui, item: &DrawingItem, index: usize) -> Option<usize> {
  let spaces = &item.appearance.spaces;
  let active = spaces.items.get(spaces.active)?;
  if spaces.items.len() == 1 && active.is_model {
    return None;
  }
  let name = space_name(active);
  if item.appearance.hidden {
    ui.add(egui::Label::new(&name).truncate())
      .on_hover_text(name);
    return None;
  }
  let mut change = None;
  let width = ui.available_width();
  egui::ComboBox::from_id_salt(("drawing_space", index))
    .width(width)
    .truncate()
    .selected_text(&name)
    .show_ui(ui, |ui| {
      ui.set_max_width(width);
      for (i, info) in spaces.items.iter().enumerate() {
        let mut label = space_name(info);
        let mut hint = label.clone();
        if !info.available {
          label.push_str(if info.is_model {
            " · недоступна"
          } else {
            " · недоступен"
          });
          hint.push_str("\nНет доступной для показа геометрии.");
        }
        if info.unsupported_entities > 0 {
          hint.push_str(&format!(
            "\nПропущено объектов — {}",
            info.unsupported_entities
          ));
        }
        for warning in &info.warnings {
          hint.push('\n');
          hint.push_str(warning);
        }
        if ui
          .add_enabled(
            info.available,
            egui::Button::selectable(i == spaces.active, label).truncate(),
          )
          .on_hover_text(&hint)
          .on_disabled_hover_text(&hint)
          .clicked()
          && i != spaces.active
        {
          change = Some(i);
        }
      }
    })
    .response
    .on_hover_text(format!(
      "{name}\nРазмеры и видимость слоёв сохраняются для каждой вкладки отдельно."
    ));
  change
}

const UNITS: [(i16, &str, &str); 8] = [
  (4, "мм", "Миллиметры"),
  (5, "см", "Сантиметры"),
  (6, "м", "Метры"),
  (1, "дюймы", "Дюймы"),
  (2, "футы", "Футы"),
  (14, "дм", "Дециметры"),
  (13, "мкм", "Микрометры"),
  (0, "нет", "Не заданы"),
];

fn short_unit(unit: LengthUnit) -> String {
  UNITS
    .iter()
    .find(|(code, _, _)| *code == unit.dxf_code())
    .map_or_else(
      || format!("код {}", unit.dxf_code()),
      |(_, name, _)| name.to_string(),
    )
}

fn description(unit: LengthUnit) -> String {
  if !unit.is_known() {
    return "Единицы не заданы. На холсте 1 ед. DXF занимает 1 мм при 100%.".into();
  }
  format!(
    "1 ед. файла = {} мм",
    unit.factor().to_string().replace('.', ",")
  )
}

pub(super) fn unit_picker(
  ui: &mut egui::Ui,
  item: &DrawingItem,
  index: usize,
) -> Option<LengthUnit> {
  let mut change = None;
  let source = item.appearance.spaces.source_units;
  let width = ui.available_width().min(156.0);
  egui::ComboBox::from_id_salt(("drawing_units", index))
    .width(width)
    .truncate()
    .selected_text(format!("Единицы · {}", short_unit(item.units)))
    .show_ui(ui, |ui| {
      ui.set_max_width(190.0);
      if item.units != source && ui.button(format!("Как в файле · {}", short_unit(source)))
        .on_hover_text(description(source)).clicked() {
        change = Some(source);
      }
      for (code, _, label) in UNITS {
        let unit = LengthUnit::from_dxf_code(code);
        if ui.selectable_label(item.units == unit, label)
          .on_hover_text(description(unit)).clicked() && item.units != unit {
          change = Some(unit);
        }
      }
    })
    .response
    .on_hover_text(format!("Единицы исходных координат. {}\nВ файле · {}\nПрименяются ко всем листам. Сам файл не меняется.", description(item.units), short_unit(source)));
  change
}

pub(super) struct UnitPrompt {
  index: usize,
  units: LengthUnit,
  regions: usize,
}

impl DxfCanvasApp {
  pub(super) fn confirm_units(&mut self, index: usize, units: LengthUnit) {
    // Пересчитываем число затронутых надписей один раз при вызове команды.
    let regions = if units.factor() == self.items[index].units.factor() {
      0
    } else {
      self
        .measurements
        .completed
        .iter()
        .chain(
          self
            .inactive_dimensions
            .range((index, 0)..=(index, usize::MAX))
            .flat_map(|(_, dimensions)| dimensions),
        )
        .filter(|d| d.item == index && matches!(d.kind, DimensionKind::Region(_)))
        .count()
    };
    self.workspace.unit_prompt = Some(UnitPrompt {
      index,
      units,
      regions,
    });
  }

  pub(super) fn show_unit_dialog(&mut self, context: &egui::Context) {
    let Some(UnitPrompt {
      index,
      units,
      regions,
    }) = self.workspace.unit_prompt.take()
    else {
      return;
    };
    if context.input(|input| input.key_pressed(egui::Key::Escape)) {
      return;
    }
    let Some(item) = self.items.get(index) else {
      return;
    };
    let mut apply = false;
    let mut cancel = false;
    egui::Modal::new(egui::Id::new("confirm_units")).show(context, |ui| {
      ui.set_width(418.0_f32.min((context.content_rect().width() - 50.0).max(100.0)));
      ui.heading("Изменить единицы файла?");
      ui.add(egui::Label::new(format!("№{} · {}", index + 1, item.name)).truncate())
        .on_hover_text(item.path.display().to_string());
      ui.strong(format!("{} → {}", short_unit(item.units), short_unit(units)));
      ui.label(description(units));
      if units.factor() == item.units.factor() {
        ui.label("На всех вкладках изменятся единицы подписей. Размер чертежа и числовой допуск останутся прежними.");
      } else {
        ui.label("На всех вкладках изменится физический размер чертежа. Длины, диаметры и радиусы пересчитаются. Углы и ручной масштаб сохранятся.");
      }
      if regions > 0 {
        ui.colored_label(Palette::get(context).warning, format!(
          "Изменится допуск стыков и высот. Будут сняты замеры площади и длины реза на всех вкладках этого файла — {regions}. Измерьте области заново."
        ));
      }
      if self.diagnostics.enabled {
        ui.label("Проверка геометрии запустится заново.");
      }
      ui.label("Исходный файл останется прежним. Ctrl+Z вернёт прежние единицы и замеры.");
      ui.horizontal_wrapped(|ui| {
        cancel = ui.button("Отмена").clicked();
        apply = ui.button("Применить").clicked();
      });
    });
    if apply {
      self.change_units(index, units);
    } else if !cancel {
      self.workspace.unit_prompt = Some(UnitPrompt {
        index,
        units,
        regions,
      });
    }
  }
}

pub(super) fn dimension(value: f64) -> String {
  if value != 0.0 && !(0.000001..1.0e10).contains(&value.abs()) {
    return format!("{value:.6e}");
  }
  // Сохраняем привычную запись целых размеров, мелкие участки не округляем до нуля.
  let mut text = format!("{value:.6}");
  while text.ends_with('0') && !text.ends_with(".0") {
    text.pop();
  }
  text
}

fn region_summary(
  ui: &mut egui::Ui,
  item: &DrawingItem,
  region: &RegionMeasurement,
  preview: bool,
) {
  let title = match (region.contour_only, preview) {
    (true, true) => "Выбранный контур",
    (true, false) => "Последний контур",
    (false, true) => "Выбранная деталь",
    (false, false) => "Последняя деталь",
  };
  ui.strong(title).on_hover_text(
    "Одна область по видимым при замере слоям. Для другой детали укажите новую точку.",
  );
  let labels = region_labels(item, region);
  let unit = labels.unit;
  let prefix = if region.approximate { "≈ " } else { "" };
  ui.label(format!("Площадь S {prefix}{} {unit}²", labels.area));
  let length = if region.contour_only {
    "Периметр"
  } else {
    "Длина реза"
  };
  ui.label(format!("{length} P {prefix}{} {unit}", labels.perimeter));
  if region.contour_only {
    ui.small("Без вычитания отверстий и учёта прорезей.");
  } else {
    ui.small(format!(
      "Отверстий {} · Прорезей {}",
      region.holes, region.slit_count
    ));
    if let Some(length) = labels.slit_length {
      ui.small(format!("Прорези в P · {prefix}{length} {unit}"));
    }
  }
  ui.small(match region.elevation {
    RegionElevation::SinglePlane => "Один уровень Z".to_owned(),
    RegionElevation::Level(z) => level_label(item, z),
    RegionElevation::Projection => "Общая проекция XY · разные или неизвестные Z".to_owned(),
  });
}

fn check_summary(ui: &mut egui::Ui, index: usize, diagnostics: &DiagnosticsState) {
  if !diagnostics.enabled {
    ui.small("Проверка и анализ высот Z выключены.");
    return;
  }
  let Some(report) = diagnostics.reports.get(index) else {
    ui.small("Ожидание результатов проверки…");
    return;
  };
  if report.skipped {
    ui.small("Файл вне выбранной области проверки.");
    return;
  }
  let profile = match report.profile {
    CheckProfile::Detail => "Деталь",
    CheckProfile::Plan => "План",
  };
  let scope = if diagnostics.options.area.is_some() {
    "закреплённая область"
  } else {
    "видимые слои"
  };
  ui.small(format!("Проверка «{profile}» · {scope}"));
  let count = report.findings.len();
  if report.incomplete() {
    ui.colored_label(
      Palette::get(ui.ctx()).warning,
      format!("Проверка неполная · замечаний {count}"),
    );
  } else {
    ui.label(format!("Всего замечаний · {count}"));
  }
  ui.small(report.elevation.summary());
}

pub(super) fn show(
  ui: &mut egui::Ui,
  index: usize,
  item: &DrawingItem,
  measurements: &MeasurementState,
  diagnostics: &DiagnosticsState,
) -> bool {
  ui.separator();
  ui.small(format!(
    "Файл №{} · Поворот {}°",
    index + 1,
    dimension(item.rotation.radians().to_degrees())
      .trim_end_matches(".0")
      .replace('.', ",")
  ));
  let appearance = &item.appearance;
  // Обзорная заливка плотной штриховки принадлежит ей и отдельно не учитывается.
  let elements = item.primitives.len()
    + appearance.texts.len()
    + appearance.fills.len()
    + appearance.masks.len()
    + appearance.pattern_hatches.len();
  ui.small(format!(
    "Элементов {elements} · Слоёв {}",
    appearance.layers.len()
  ));
  if !item.units.is_known() {
    ui.colored_label(
      Palette::get(ui.ctx()).warning,
      "Единицы не заданы. Уточните их для перевода в мм.",
    );
  }
  let preview = measurements
    .region_target()
    .is_some_and(|(owner, _)| owner == index);
  let region = if preview {
    measurements.selected_region()
  } else {
    measurements
      .completed
      .iter()
      .rev()
      .find_map(|d| match &d.kind {
        DimensionKind::Region(region) if d.item == index => Some(region.as_ref()),
        _ => None,
      })
  };
  if let Some(region) = region {
    region_summary(ui, item, region, preview);
  } else if preview {
    ui.small("Область ещё не определена. Проверьте контур и высоту Z.");
  } else {
    ui.small("Укажите точку внутри детали для замера площади и длины реза.");
  }
  let measure = ui
    .button("Измерить область")
    .on_hover_text(
      "A · Выберите «Деталь с отверстиями» или «Отдельный контур», затем щёлкните внутри области.",
    )
    .clicked();
  check_summary(ui, index, diagnostics);
  ui.separator();
  measure
}

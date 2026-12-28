use eframe::egui::{self, Color32, Painter, Rect, RichText, Stroke, StrokeKind, Vec2};

use crate::{
  diagnostics::{
    CheckOptions, CheckProfile, DiagnosticReport, DiagnosticsState, Finding, IssueKind, Marker,
    Severity,
  },
  geometry::{Bounds, DrawingItem, MeasureCurve, Point, Primitive, ViewTransform},
  line_batch::{paint_path, paint_segment},
  theme::Palette,
};

const PAGE_SIZE: usize = 20;
const MAX_OVERLAY_MARKERS: usize = 1500;
const MAX_CANDIDATES: usize = MAX_OVERLAY_MARKERS * 8;
const MAX_OVERLAY_COST: usize = 100_000;

fn color(context: &egui::Context, kind: IssueKind) -> Color32 {
  Palette::get(context).drawing_color(match kind {
    IssueKind::OpenContour => Color32::from_rgb(207, 43, 52),
    IssueKind::UnjoinedContour => Color32::from_rgb(0, 132, 119),
    IssueKind::Duplicate => Color32::from_rgb(189, 35, 137),
    IssueKind::ShortSegment => Color32::from_rgb(203, 111, 12),
    IssueKind::Oval => Color32::from_rgb(112, 66, 188),
    IssueKind::UnknownUnits => Color32::from_rgb(159, 115, 6),
    IssueKind::IncompleteGeometry => Color32::from_rgb(55, 109, 145),
    IssueKind::Intersection => Color32::from_rgb(215, 48, 20),
    IssueKind::PartialOverlap => Color32::from_rgb(174, 42, 170),
    IssueKind::ZLevel => Color32::from_rgb(20, 109, 210),
  })
}

pub fn show_check_options(
  ui: &mut egui::Ui,
  options: &mut CheckOptions,
  items: &[DrawingItem],
  current_view: Option<Bounds>,
) -> bool {
  let before = *options;
  ui.horizontal_wrapped(|ui| {
    ui.label("Профиль");
    ui.selectable_value(&mut options.profile, CheckProfile::Detail, "Деталь");
    ui.selectable_value(&mut options.profile, CheckProfile::Plan, "План");
  });
  if options.profile == CheckProfile::Plan {
    ui.small("На плане открытые линии, пересечения, короткие участки и уровни Z имеют пониженный приоритет. Фильтр категорий доступен ниже.");
  }
  let file_name = |index: usize| format!("{}. {}", index + 1, items[index].name);
  let width = ui.available_width();
  let selected = match options.file {
    None => "Все видимые файлы".to_owned(),
    Some(index) if index < items.len() => file_name(index),
    Some(_) => "Файл недоступен".to_owned(),
  };
  egui::ComboBox::from_id_salt("check_file")
    .selected_text(selected)
    .width(width)
    .truncate()
    .show_ui(ui, |ui| {
      ui.set_max_width(width);
      ui.selectable_value(&mut options.file, None, "Все видимые файлы");
      for index in 0..items.len() {
        let text = file_name(index);
        if ui
          .add(egui::Button::selectable(options.file == Some(index), &text).truncate())
          .on_hover_text(text)
          .clicked()
        {
          options.file = Some(index);
        }
      }
    });
  let view = current_view.filter(|b| b.is_valid() && b.width() > 0. && b.height() > 0.);
  ui.horizontal_wrapped(|ui| {
    if ui
      .selectable_label(options.area.is_none(), "Целиком")
      .clicked()
    {
      options.area = None;
    }
    let label = if options.area.is_some() {
      "Обновить область"
    } else {
      "Область на экране"
    };
    if ui
      .add_enabled(view.is_some(), egui::Button::new(label))
      .on_hover_text(
        "Закрепить видимый участок холста для проверки. Кривые на границе останутся целыми.",
      )
      .clicked()
    {
      options.area = view;
    }
  });
  if options.area.is_some() {
    ui.small("Область закреплена. Приближение и перемещение вида её не меняют.");
  }
  ui.small("В проверке участвуют только видимые слои.");
  *options != before
}

pub fn show_legend(ui: &mut egui::Ui, state: &mut DiagnosticsState) {
  ui.heading("Замечания к геометрии");
  let mut filter = state.filter;
  egui::ComboBox::from_id_salt("diagnostics_category")
    .selected_text(filter.map_or("Все категории", IssueKind::label))
    .width(ui.available_width())
    .show_ui(ui, |ui| {
      ui.selectable_value(&mut filter, None, "Все категории");
      for kind in IssueKind::ALL {
        ui.selectable_value(&mut filter, Some(kind), kind.label());
      }
    });
  if filter != state.filter {
    state.set_filter(filter);
  }
  let (position, count) = state.navigation_position();
  ui.horizontal_wrapped(|ui| {
    if ui
      .add_enabled(count > 0, egui::Button::new("← Назад"))
      .clicked()
    {
      state.navigate(false);
    }
    if ui
      .add_enabled(count > 0, egui::Button::new("Далее →"))
      .clicked()
    {
      state.navigate(true);
    }
    ui.label(format!("{position} / {count}"));
  });
  let total: usize = state
    .reports
    .iter()
    .map(|report| report.findings.len())
    .sum();
  let incomplete = state.reports.iter().any(DiagnosticReport::incomplete);
  if incomplete {
    let warning = if state.reports.iter().any(|report| report.limited) {
      "Проверка неполная. Достигнут лимит проверки пересечений. Сузьте область или скройте часть слоёв."
    } else {
      "Проверка неполная. Часть геометрии или высот недоступна."
    };
    ui.colored_label(Palette::get(ui.ctx()).warning, warning);
    if state
      .reports
      .iter()
      .any(|report| report.count(IssueKind::IncompleteGeometry) > 0)
      && ui.button("Показать причины неполноты").clicked()
    {
      state.set_filter(Some(IssueKind::IncompleteGeometry));
      state.clear_selection();
      state.navigate(true);
    }
  }
  if !state.reports.iter().any(|report| !report.skipped) {
    ui.label("Нет файлов для проверки в выбранной области.");
    return;
  }
  if total == 0 && !incomplete {
    ui.colored_label(
      Palette::get(ui.ctx()).success,
      "По этим проверкам замечаний нет",
    );
  } else {
    ui.label(format!("Мест для проверки: {total}"));
  }
  ui.label(RichText::new("Группы замечаний").strong());
  for severity in [Severity::Important, Severity::Warning, Severity::Note] {
    let mut heading = false;
    for kind in IssueKind::ALL {
      if kind.severity(state.options.profile) != severity {
        continue;
      }
      let count: usize = state.reports.iter().map(|report| report.count(kind)).sum();
      if count == 0 {
        continue;
      }
      if !heading {
        ui.label(RichText::new(severity.label()).small().strong());
        heading = true;
      }
      ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 2.0, color(ui.ctx(), kind));
        if ui
          .add(
            egui::Button::selectable(
              state.filter == Some(kind),
              format!("{}: {count}", kind.label()),
            )
            .wrap(),
          )
          .on_hover_text(kind.explanation())
          .clicked()
        {
          state.set_filter((state.filter != Some(kind)).then_some(kind));
        }
      });
    }
  }
  ui.collapsing("Что и как проверяется", |ui| {
    for kind in IssueKind::ALL {
      ui.label(RichText::new(kind.label()).strong());
      ui.label(kind.explanation());
    }
    ui.label(RichText::new("Стыки: ≤ 0,01 мм · короткие: < 0,1 мм").small())
    .on_hover_text("Для файлов без единиц используются те же числовые пороги в ед. DXF. Дубли: полное совпадение с допуском 0,001 мм.");
    ui.label("На больших планах подсветка упрощается, близкие маркеры объединяются. Полный список сохранён: приблизьте участок или выберите замечание.");
  });
  ui.label(RichText::new("Исходник не меняется. Кнопка в шапке выключает подсветку.").small());
  ui.separator();
}

pub fn show_file_report(
  ui: &mut egui::Ui,
  report: &DiagnosticReport,
  index: usize,
  selected: Option<usize>,
  filter: Option<IssueKind>,
) -> Option<usize> {
  if report.skipped {
    ui.small("Файл вне выбранного набора или области проверки.");
    return None;
  }
  let elevation = &report.elevation;
  ui.label(RichText::new(elevation.summary()).small());
  if report.incomplete() {
    ui.colored_label(
      Palette::get(ui.ctx()).warning,
      if report.limited {
        "Проверка неполная. Достигнут лимит пересечений."
      } else {
        "Проверка неполная. Некоторые объекты или их высоты недоступны."
      },
    );
  }
  if !elevation.levels.is_empty() {
    egui::CollapsingHeader::new("Уровни Z")
      .id_salt(("z_levels", index))
      .show(ui, |ui| {
        ui.label(format!(
          "Допуск: 0,01 {}. Проверены видимые объекты в выбранной области.",
          elevation.unit
        ));
        let height = ui.text_style_height(&egui::TextStyle::Body) + ui.spacing().item_spacing.y;
        egui::ScrollArea::vertical()
          .id_salt(("z_level_rows", index))
          .max_height(160.0)
          .show_rows(ui, height, elevation.levels.len(), |ui, rows| {
            for row in rows {
              let level = &elevation.levels[row];
              let text = format!(
                "Z = {} · {} объектов{}",
                elevation.format_range(level.range),
                level.count,
                if elevation.majority == Some(row) {
                  " · основной"
                } else {
                  ""
                }
              );
              ui.add(egui::Label::new(&text).truncate())
                .on_hover_text(text);
            }
          });
      });
  }
  if report.findings.is_empty() {
    if report.incomplete() {
      return None;
    }
    ui.label(
      RichText::new("По проверке замечаний нет")
        .small()
        .color(Palette::get(ui.ctx()).success),
    );
    return None;
  }
  let count = report.filtered_count(filter);
  let rows = report.objects.count(filter);
  let id = ui.make_persistent_id(("diagnostics_page", index));
  let mut page = ui
    .data(|d| d.get_temp::<ReportPage>(id))
    .unwrap_or_default();
  let changed = page.update(report, selected, filter);
  let mut clicked = None;
  egui::CollapsingHeader::new(format!("Замечания: {count} / {}", report.findings.len()))
    .id_salt(("dxf_check", index))
    .open(changed.then_some(true))
    .default_open(true)
    .show(ui, |ui| {
      if count == 0 {
        ui.label("Нет замечаний выбранной категории");
        return;
      }
      if rows < count {
        ui.small(format!(
          "Строк после группировки: {rows}. Раскройте элемент для выбора места."
        ));
      } else {
        ui.small("Нажмите на замечание, чтобы увидеть его на холсте.");
      }
      if page_controls(ui, &mut page.outer, rows) {
        page.expanded = None;
      }
      // Меняем раскрытую группу только после разметки всех заголовков,
      // иначе в кадре щелчка могут появиться сразу две страницы подробностей.
      let mut toggle = None;
      for row in page_range(page.outer, rows) {
        let members = report.objects.members(filter, row);
        let first = members[0];
        if members.len() == 1 {
          if show_finding(ui, report, first, selected, changed, None) {
            clicked = Some(first);
          }
          continue;
        }
        let finding = &report.findings[first];
        let expanded = page.expanded == Some(row);
        let label = format!(
          "{} Элемент {} · {}",
          if expanded { "−" } else { "+" },
          report.sources[first].unwrap() + 1,
          group_count(finding.kind, members.len())
        );
        if ui
          .add(
            egui::Button::selectable(
              expanded,
              RichText::new(label).color(color(ui.ctx(), finding.kind)),
            )
            .wrap(),
          )
          .on_hover_text(if expanded {
            "Свернуть группу"
          } else {
            "Показать места этого элемента"
          })
          .clicked()
        {
          let inner = selected
            .and_then(|i| members.binary_search(&i).ok())
            .unwrap_or(0)
            / PAGE_SIZE;
          toggle = Some(((!expanded).then_some(row), inner));
        }
        if expanded {
          ui.indent(("diagnostic_object", first), |ui| {
            if members.len() > PAGE_SIZE {
              ui.horizontal_wrapped(|ui| {
                ui.label("Место в группе");
                let mut number = selected
                  .and_then(|i| members.binary_search(&i).ok())
                  .filter(|i| *i / PAGE_SIZE == page.inner)
                  .unwrap_or(page.inner * PAGE_SIZE)
                  + 1;
                if ui
                  .add(egui::DragValue::new(&mut number).range(1..=members.len()))
                  .on_hover_text("Введите номер места, чтобы перейти к нему.")
                  .changed()
                {
                  page.inner = (number - 1) / PAGE_SIZE;
                  clicked = Some(members[number - 1]);
                }
                ui.label(format!("из {}", members.len()));
              });
              page_controls(ui, &mut page.inner, members.len());
            }
            for member in page_range(page.inner, members.len()) {
              let finding = members[member];
              if show_finding(ui, report, finding, selected, changed, Some(member)) {
                clicked = Some(finding);
              }
            }
          });
        }
      }
      if let Some((expanded, inner)) = toggle {
        page.expanded = expanded;
        page.inner = inner;
        ui.ctx().request_repaint();
      }
    });
  ui.data_mut(|d| d.insert_temp(id, page));
  clicked
}

#[derive(Clone, Default)]
struct ReportPage {
  report: Option<std::sync::Arc<()>>,
  filter: Option<IssueKind>,
  selection: Option<usize>,
  navigation: u64,
  outer: usize,
  expanded: Option<usize>,
  inner: usize,
}

impl ReportPage {
  fn update(
    &mut self,
    report: &DiagnosticReport,
    selected: Option<usize>,
    filter: Option<IssueKind>,
  ) -> bool {
    let reset = self.filter != filter
      || self
        .report
        .as_ref()
        .is_none_or(|token| !std::sync::Arc::ptr_eq(token, &report.view.identity));
    if reset {
      *self = Self {
        report: Some(report.view.identity.clone()),
        filter,
        ..Default::default()
      };
    }
    // Номер может не измениться при повторном выборе того же замечания после сворачивания.
    let moved = self.selection != selected || self.navigation != report.view.navigation;
    self.selection = selected;
    self.navigation = report.view.navigation;
    if moved && let Some((row, member)) = selected.and_then(|i| report.objects.locate(filter, i)) {
      self.outer = row / PAGE_SIZE;
      self.expanded = (report.objects.members(filter, row).len() > 1).then_some(row);
      self.inner = member / PAGE_SIZE;
      return true;
    }
    reset
  }
}

fn page_range(page: usize, count: usize) -> std::ops::Range<usize> {
  page * PAGE_SIZE..((page + 1) * PAGE_SIZE).min(count)
}

fn page_controls(ui: &mut egui::Ui, page: &mut usize, count: usize) -> bool {
  if count <= PAGE_SIZE {
    return false;
  }
  let previous = *page;
  let pages = count.div_ceil(PAGE_SIZE);
  let mut number = previous + 1;
  ui.horizontal_wrapped(|ui| {
    if ui
      .add_enabled(number > 1, egui::Button::new("«"))
      .on_hover_text("Первая страница")
      .clicked()
    {
      number = 1;
    }
    if ui
      .add_enabled(number > 1, egui::Button::new("‹"))
      .on_hover_text("Предыдущая страница")
      .clicked()
    {
      number -= 1;
    }
    ui.add(egui::DragValue::new(&mut number).range(1..=pages))
      .on_hover_text("Введите номер страницы");
    ui.label(format!("/ {pages}"));
    if ui
      .add_enabled(number < pages, egui::Button::new("›"))
      .on_hover_text("Следующая страница")
      .clicked()
    {
      number += 1;
    }
    if ui
      .add_enabled(number < pages, egui::Button::new("»"))
      .on_hover_text("Последняя страница")
      .clicked()
    {
      number = pages;
    }
  });
  *page = number - 1;
  previous != *page
}

fn group_count(kind: IssueKind, count: usize) -> String {
  let forms = match kind {
    IssueKind::ShortSegment => ["короткий участок", "коротких участка", "коротких участков"],
    IssueKind::Duplicate => [
      "совпадающий участок",
      "совпадающих участка",
      "совпадающих участков",
    ],
    IssueKind::OpenContour => ["свободный конец", "свободных конца", "свободных концов"],
    IssueKind::Intersection => ["самопересечение", "самопересечения", "самопересечений"],
    IssueKind::PartialOverlap => [
      "частичное наложение",
      "частичных наложения",
      "частичных наложений",
    ],
    _ => return format!("{} · {count}", kind.label()),
  };
  let form = match (count % 100, count % 10) {
    (11..=14, _) => 2,
    (_, 1) => 0,
    (_, 2..=4) => 1,
    _ => 2,
  };
  format!("{count} {}", forms[form])
}

fn show_finding(
  ui: &mut egui::Ui,
  report: &DiagnosticReport,
  index: usize,
  selected: Option<usize>,
  changed: bool,
  member: Option<usize>,
) -> bool {
  let response = finding_button(
    ui,
    &report.findings[index],
    index,
    selected == Some(index),
    report.profile,
    member,
  );
  if changed && selected == Some(index) {
    response.scroll_to_me(Some(egui::Align::Center));
  }
  response.clicked()
}

fn finding_button(
  ui: &mut egui::Ui,
  finding: &Finding,
  index: usize,
  selected: bool,
  profile: CheckProfile,
  member: Option<usize>,
) -> egui::Response {
  let label = match member {
    Some(member) => format!("{}. №{} · {}", member + 1, index + 1, finding.detail),
    None => format!(
      "{}. {} · {} — {}",
      index + 1,
      finding.kind.severity(profile).label(),
      finding.kind.label(),
      finding.detail
    ),
  };
  ui.add(
    egui::Button::new(
      RichText::new(label)
        .small()
        .color(color(ui.ctx(), finding.kind)),
    )
    .wrap()
    .selected(selected)
    .frame(selected),
  )
  .on_hover_cursor(egui::CursorIcon::PointingHand)
  .on_hover_text("Приблизить и выделить этот участок. Повторный щелчок снова центрирует вид.")
}

pub fn paint_report(
  painter: &Painter,
  item: &DrawingItem,
  report: &DiagnosticReport,
  transform: ViewTransform,
  filter: Option<IssueKind>,
) {
  if report.skipped || report.findings.is_empty() {
    return;
  }
  let screen = |point| transform.world_to_screen_f64(item.world_point(point));
  let clip = painter.clip_rect().expand(16.0);
  let local = |p| item.local_point(transform.screen_to_world(p));
  let Some(visible) = Bounds::from_points([
    local(clip.left_top()),
    local(clip.right_top()),
    local(clip.right_bottom()),
    local(clip.left_bottom()),
  ]) else {
    return;
  };
  let span = 8.0 / transform.local_scale(item).abs().max(1e-12);
  let mut kinds = Vec::with_capacity(IssueKind::ALL.len());
  let mut frame_index = 0;
  for kind in IssueKind::ALL {
    if filter.is_some_and(|other| other != kind) || report.count(kind) == 0 {
      continue;
    }
    if report.file_marker(kind) {
      let Some(bounds) = Marker::File.bounds(item) else {
        continue;
      };
      let rect =
        transformed_marker_rect(item, transform, bounds).expand(4.0 + frame_index as f32 * 4.0);
      if rect.is_finite() && rect.intersects(clip) {
        painter.rect_stroke(
          rect,
          4.0,
          Stroke::new(1.6, color(painter.ctx(), kind)),
          StrokeKind::Outside,
        );
      }
      frame_index += 1;
    } else {
      kinds.push(kind);
    }
  }

  // Сначала цепочки, затем локальные маркеры. Резерв по группам не даёт
  // многочисленным коротким участкам вытеснить пересечения и совпадения.
  kinds.sort_by_key(|kind| !matches!(kind, IssueKind::UnjoinedContour | IssueKind::ZLevel));
  let mut occupied = std::collections::HashSet::new();
  let mut painted = 0;
  let mut cost = 0;
  let mut candidates = 0;
  for (index, &kind) in kinds.iter().enumerate() {
    occupied.clear();
    let stroke = Stroke::new(2.6, color(painter.ctx(), kind));
    let remaining = kinds.len() - index;
    let paint_limit = painted + (MAX_OVERLAY_MARKERS - painted) / remaining;
    let cost_limit = cost + (MAX_OVERLAY_COST - cost) / remaining;
    let visit_limit = candidates + (MAX_CANDIDATES - candidates) / remaining;
    report
      .markers(kind)
      .visit_markers(visible, span, |row, bounds| {
        if painted >= paint_limit || cost >= cost_limit || candidates >= visit_limit {
          return false;
        }
        candidates += 1;
        let rect = transformed_marker_rect(item, transform, bounds);
        if !rect.is_finite() || !rect.intersects(clip) {
          return true;
        }
        if rect.width().max(rect.height()) <= 16.0 {
          let p = rect.center();
          if !occupied.insert(((p.x / 12.0).floor() as i32, (p.y / 12.0).floor() as i32)) {
            return true;
          }
        }
        painted += 1;
        let marker = &report.findings[row].marker;
        let weight = marker_cost(item, marker);
        if weight > cost_limit - cost {
          painter.rect_stroke(rect.expand(3.0), 0.0, stroke, StrokeKind::Outside);
          cost = (cost + 64).min(MAX_OVERLAY_COST);
        } else {
          cost += weight;
          paint_marker(
            painter,
            item,
            marker,
            &screen,
            stroke,
            kind == IssueKind::ShortSegment,
          );
        }
        true
      });
  }
}

fn marker_cost(item: &DrawingItem, marker: &Marker) -> usize {
  let primitive_cost = |index: usize| match item.primitives.get(index) {
    Some(Primitive::Path { points, .. }) => points.len().saturating_add(16),
    _ => 16,
  };
  match marker {
    Marker::Bounds(_) => 64,
    Marker::File => 64,
    Marker::Point(_) => 64,
    Marker::Span(crate::planar::EdgeShape::Arc(_)) => 530,
    Marker::Span(_) => 18,
    Marker::Primitive(index) => primitive_cost(*index),
    Marker::Contour(indices) => indices
      .iter()
      .fold(0_usize, |sum, i| sum.saturating_add(primitive_cost(*i))),
    Marker::Curve { primitive, curve } => {
      if let Some(Primitive::Path { curves, .. }) = item.primitives.get(*primitive) {
        match curves.get(*curve) {
          Some(MeasureCurve::Line { .. }) => 64,
          Some(MeasureCurve::Round(_)) => 160,
          Some(MeasureCurve::Polyline { points, .. }) => points.len().saturating_add(64),
          None => 0,
        }
      } else {
        0
      }
    }
  }
}

fn paint_marker(
  painter: &Painter,
  item: &DrawingItem,
  marker: &Marker,
  screen: &impl Fn(Point) -> Point,
  stroke: Stroke,
  short: bool,
) {
  match *marker {
    Marker::Bounds(bounds) => {
      paint_path(painter, &bounds.corners(), true, screen, stroke);
    }
    Marker::Span(shape) => paint_path(painter, &shape.points(), false, screen, stroke),
    Marker::File => {}
    Marker::Point(point) => {
      let p = screen(point).to_pos2();
      painter.circle(p, 7.0, Palette::get(painter.ctx()).panel, stroke);
      painter.line_segment([p - Vec2::new(3.0, 3.0), p + Vec2::new(3.0, 3.0)], stroke);
      painter.line_segment([p - Vec2::new(3.0, -3.0), p + Vec2::new(3.0, -3.0)], stroke);
    }
    Marker::Primitive(index) => {
      if let Some(Primitive::Path { points, closed, .. }) = item.primitives.get(index) {
        paint_path(painter, points, *closed, screen, stroke);
      }
    }
    Marker::Contour(ref indices) => {
      for index in indices {
        match item.primitives.get(*index) {
          Some(Primitive::Path { points, closed, .. }) => {
            paint_path(painter, points, *closed, screen, stroke)
          }
          Some(Primitive::Point(point)) => {
            painter.circle_stroke(screen(*point).to_pos2(), 6.0, stroke);
          }
          None => {}
        }
      }
    }
    Marker::Curve { primitive, curve } => {
      if let Some(Primitive::Path { curves, .. }) = item.primitives.get(primitive)
        && let Some(curve) = curves.get(curve)
      {
        match curve {
          MeasureCurve::Line { start, end } => {
            let (a, b) = (screen(*start), screen(*end));
            paint_segment(painter, [a, b], stroke);
            let (a, b) = (a.to_pos2(), b.to_pos2());
            if a.distance(b) < 14.0 {
              painter.rect_stroke(
                Rect::from_center_size(a.lerp(b, 0.5), Vec2::splat(12.0)),
                1.0,
                stroke,
                StrokeKind::Middle,
              );
            }
          }
          MeasureCurve::Round(curve) => {
            let points: Vec<_> = (0..=96)
              .map(|i| curve.point_at(curve.start + curve.sweep * i as f64 / 96.0))
              .collect();
            paint_path(painter, &points, curve.is_full(), screen, stroke);
            if short {
              painter.circle_stroke(
                screen(curve.point_at(curve.start + curve.sweep * 0.5)).to_pos2(),
                7.0,
                stroke,
              );
            }
          }
          MeasureCurve::Polyline { points, closed } => {
            paint_path(painter, points, *closed, screen, stroke);
            if short && let Some(point) = points.first() {
              painter.circle_stroke(screen(*point).to_pos2(), 7.0, stroke);
            }
          }
        }
      }
    }
  }
}

pub fn paint_selected_finding(
  painter: &Painter,
  item: &DrawingItem,
  finding: &Finding,
  index: usize,
  transform: ViewTransform,
  canvas: Rect,
) {
  let Some(bounds) = finding.marker.bounds(item) else {
    return;
  };
  let screen = |point| transform.world_to_screen_f64(item.world_point(point));
  let region = transformed_marker_rect(item, transform, bounds);
  let selected_color = color(painter.ctx(), finding.kind);
  // Контрастный ореол отделяет активное замечание от соседних цветных предупреждений.
  if marker_cost(item, &finding.marker) <= MAX_OVERLAY_COST {
    paint_marker(
      painter,
      item,
      &finding.marker,
      &screen,
      Stroke::new(8.0, Palette::get(painter.ctx()).panel),
      finding.kind == IssueKind::ShortSegment,
    );
    paint_marker(
      painter,
      item,
      &finding.marker,
      &screen,
      Stroke::new(4.0, selected_color),
      finding.kind == IssueKind::ShortSegment,
    );
  }
  let frame =
    Rect::from_center_size(region.center(), region.size().max(Vec2::splat(14.0))).expand(12.0);
  let bracket = 12.0;
  for (corner, dx, dy) in [
    (frame.left_top(), 1.0, 1.0),
    (frame.right_top(), -1.0, 1.0),
    (frame.left_bottom(), 1.0, -1.0),
    (frame.right_bottom(), -1.0, -1.0),
  ] {
    for stroke in [
      Stroke::new(6.0, Palette::get(painter.ctx()).panel),
      Stroke::new(2.5, selected_color),
    ] {
      painter.line_segment([corner, corner + Vec2::new(dx * bracket, 0.0)], stroke);
      painter.line_segment([corner, corner + Vec2::new(0.0, dy * bracket)], stroke);
    }
  }
  let label = painter.layout(
    format!("Выбрано замечание {}: {}", index + 1, finding.kind.label()),
    egui::FontId::proportional(14.0),
    selected_color,
    (canvas.width() - 40.0).max(1.0),
  );
  let position = canvas.left_top() + Vec2::splat(16.0);
  painter.rect_filled(
    Rect::from_min_size(position, label.size()).expand(6.0),
    4.0,
    Palette::get(painter.ctx()).panel,
  );
  painter.galley(position, label, selected_color);
}

fn transformed_marker_rect(
  item: &DrawingItem,
  view: ViewTransform,
  bounds: crate::geometry::Bounds,
) -> Rect {
  let world = item.world_bounds(bounds);
  Rect::from_two_pos(
    view.world_to_screen(world.min),
    view.world_to_screen(world.max),
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  fn render_groups(
    context: &egui::Context,
    report: &DiagnosticReport,
    selected: Option<usize>,
    click: Option<(egui::Pos2, bool)>,
  ) -> (Vec<(String, Rect)>, Option<usize>) {
    let events = click
      .map(|(pos, pressed)| {
        vec![
          egui::Event::PointerMoved(pos),
          egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
          },
        ]
      })
      .unwrap_or_default();
    let mut clicked = None;
    let mut output = context.run_ui(
      egui::RawInput {
        screen_rect: Some(Rect::from_min_size(
          egui::Pos2::ZERO,
          Vec2::new(320., 3200.),
        )),
        events,
        ..Default::default()
      },
      |ui| {
        ui.set_width(280.);
        clicked = show_file_report(ui, report, 0, selected, Some(IssueKind::ShortSegment));
      },
    );
    output.textures_delta.clear();
    let labels = output
      .shapes
      .iter()
      .filter_map(|shape| {
        if let egui::Shape::Text(text) = &shape.shape {
          Some((
            text.galley.job.text.clone(),
            Rect::from_min_size(text.pos, text.galley.size()),
          ))
        } else {
          None
        }
      })
      .collect();
    (labels, clicked)
  }

  fn click_group_text(
    context: &egui::Context,
    report: &DiagnosticReport,
    selected: Option<usize>,
    label: &str,
  ) -> Option<usize> {
    let (labels, _) = render_groups(context, report, selected, None);
    let center = labels
      .iter()
      .find(|(text, _)| text.contains(label))
      .unwrap_or_else(|| panic!("Не видно строки «{label}»: {labels:?}"))
      .1
      .center();
    render_groups(context, report, selected, Some((center, true)));
    render_groups(context, report, selected, Some((center, false))).1
  }

  #[test]
  fn navigation_opens_the_exact_member_across_pages_and_insertions_in_both_directions() {
    let item = crate::diagnostics_tests::repeated_short_paths();
    let mut state = DiagnosticsState::default();
    state.toggle(std::slice::from_ref(&item));
    let filter = Some(IssueKind::ShortSegment);
    state.set_filter(filter);
    let context = egui::Context::default();
    for row in [0, 19, 20, 359, 360, 719, 720, 721, 1441] {
      for forward in [true, false] {
        let previous = if forward {
          (row + 1441) % 1442
        } else {
          (row + 1) % 1442
        };
        assert!(state.select(0, previous));
        assert!(state.navigate(forward));
        assert_eq!(state.navigation_position(), (row + 1, 1442));
        assert_eq!(state.take_focus_request().unwrap().finding, row);
        assert_eq!(state.filter, filter);
        let report = &state.reports[0];
        let (group, member) = (row / 721, row % 721);
        assert_eq!(report.objects.locate(filter, row), Some((group, member)));
        let (labels, _) = render_groups(&context, report, Some(row), None);
        let prefix = format!("{}. №{} ·", member + 1, row + 1);
        assert!(
          labels.iter().any(|(text, _)| text.starts_with(&prefix)),
          "{prefix} {labels:?}"
        );
        assert_eq!(
          labels
            .iter()
            .filter(|(s, _)| s.contains("Короткий участок:"))
            .count(),
          page_range(member / PAGE_SIZE, 721).len()
        );
        assert!(matches!(report.findings[row].marker,
          Marker::Curve { primitive, curve } if primitive == group && curve == member));
        let center = report.findings[row]
          .marker
          .focus_bounds(&item)
          .unwrap()
          .center();
        assert!((center.x - (100. * group as f64 + (member as f64 + 0.5) * 0.05)).abs() < 1e-7);
      }
    }
  }

  #[test]
  fn switching_groups_draws_only_one_page_of_details_in_every_frame() {
    let item = crate::diagnostics_tests::repeated_short_paths();
    let report = crate::diagnostics::analyze(&item);
    let context = egui::Context::default();
    let selected = Some(360);
    let draw = |click| render_groups(&context, &report, selected, click).0;
    let check = |labels: &[(String, Rect)], first: &str| {
      let details: Vec<_> = labels
        .iter()
        .filter(|(s, _)| s.contains("Короткий участок:"))
        .collect();
      assert_eq!(details.len(), PAGE_SIZE);
      assert!(details[0].0.starts_with(first));
    };
    for (header, old, new) in [
      ("Элемент 2 ·", "361. №361 ·", "1. №722 ·"),
      ("Элемент 1 ·", "1. №722 ·", "361. №361 ·"),
    ] {
      let before = draw(None);
      check(&before, old);
      let center = before
        .iter()
        .find(|(s, _)| s.contains(header))
        .unwrap()
        .1
        .center();
      check(&draw(Some((center, true))), old);
      check(&draw(Some((center, false))), old);
      check(&draw(None), new);
    }
  }

  #[test]
  fn manual_collapse_persists_until_an_explicit_reselection_and_clicks_return_original_ids() {
    let item = crate::diagnostics_tests::repeated_short_paths();
    let mut state = DiagnosticsState::default();
    state.toggle(&[item]);
    state.set_filter(Some(IssueKind::ShortSegment));
    let context = egui::Context::default();
    assert!(state.select(0, 360));
    let report = &state.reports[0];
    click_group_text(&context, report, Some(360), "Элемент 1 ·");
    let (labels, _) = render_groups(&context, report, Some(360), None);
    assert!(!labels.iter().any(|(s, _)| s.contains("Короткий участок:")));
    assert!(state.select(0, 360));
    let report = &state.reports[0];
    assert_eq!(
      click_group_text(&context, report, Some(360), "362. №362 ·"),
      Some(361)
    );
    click_group_text(&context, report, Some(360), "Элемент 2 ·");
    assert_eq!(
      click_group_text(&context, report, Some(360), "1. №722 ·"),
      Some(721)
    );
    let (labels, _) = render_groups(&context, &report.clone(), None, None);
    assert!(!labels.iter().any(|(s, _)| s.contains("Короткий участок:")));
  }

  #[test]
  fn changing_space_or_refreshing_an_equal_report_never_inherits_expansion() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("groups.dxf");
    let polyline = "90\n3\n70\n0\n10\n0\n20\n0\n10\n0.05\n20\n0\n10\n0.1\n20\n0\n";
    std::fs::write(&path, format!(
      "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1027\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nLWPOLYLINE\n{polyline}0\nLWPOLYLINE\n67\n1\n410\nLayout1\n{polyline}0\nENDSEC\n0\nEOF\n"
    )).unwrap();
    let mut item = crate::dxf_import::load_dxf(&path).unwrap();
    let context = egui::Context::default();
    for sheet in [0, 1, 1, 0] {
      crate::cad_scene::select_space(&mut item, sheet).unwrap();
      let report = crate::diagnostics::analyze(&item);
      let (labels, _) = render_groups(&context, &report, None, None);
      assert!(
        labels
          .iter()
          .any(|(s, _)| s.contains("+ Элемент 1 · 2 коротких участка"))
      );
      click_group_text(&context, &report, None, "Элемент 1 ·");
      let (labels, _) = render_groups(&context, &report, None, None);
      assert_eq!(
        labels
          .iter()
          .filter(|(s, _)| s.contains("Короткий участок:"))
          .count(),
        2
      );
    }
  }

  #[test]
  fn repeated_insertions_are_separate_collapsed_groups_before_navigation() {
    let item = crate::diagnostics_tests::repeated_short_paths();
    let report = crate::diagnostics::analyze(&item);
    assert_eq!(report.count(IssueKind::ShortSegment), 1442);
    let context = egui::Context::default();
    let mut output = context.run_ui(Default::default(), |ui| {
      show_file_report(ui, &report, 0, None, Some(IssueKind::ShortSegment));
    });
    output.textures_delta.clear();
    let labels: Vec<_> = output
      .shapes
      .iter()
      .filter_map(|shape| {
        if let egui::Shape::Text(text) = &shape.shape {
          Some(text.galley.job.text.as_str())
        } else {
          None
        }
      })
      .collect();
    for index in [1, 2] {
      assert!(
        labels
          .iter()
          .any(|text| text.contains(&format!("Элемент {index} · 721 короткий участок"))),
        "{labels:?}"
      );
    }
    assert!(!labels.iter().any(|text| text.contains("Короткий участок:")));
  }

  #[test]
  fn changing_the_view_does_not_move_a_pinned_area_or_reset_the_plan_profile() {
    let context = egui::Context::default();
    let item = crate::diagnostics_tests::problem_areas();
    let area = crate::spatial::neighborhood(item.bounds.center(), 50.);
    let mut options = CheckOptions {
      profile: CheckProfile::Plan,
      area: Some(area),
      file: Some(0),
    };
    for view in [area, crate::spatial::neighborhood(Point::new(5., 20.), 0.1)] {
      let mut output = context.run_ui(Default::default(), |ui| {
        ui.set_width(280.);
        assert!(!show_check_options(
          ui,
          &mut options,
          std::slice::from_ref(&item),
          Some(view)
        ));
      });
      output.textures_delta.clear();
      assert_eq!(options.area, Some(area));
      assert_eq!(options.profile, CheckProfile::Plan);
      assert_eq!(options.file, Some(0));
    }
  }

  #[test]
  fn selected_row_opens_its_page_and_the_limit_survives_other_filters() {
    let context = egui::Context::default();
    let mut report = DiagnosticReport::default();
    for row in 0..(PAGE_SIZE * 5 + 3) {
      report.add(
        IssueKind::OpenContour,
        Marker::Point(Point::default()),
        format!("Запись {row}"),
      );
    }
    report.add(
      IssueKind::IncompleteGeometry,
      Marker::File,
      "Достигнут лимит".into(),
    );
    report.limited = true;
    report.prepare(&crate::diagnostics_tests::problem_areas(), None);
    let mut state = DiagnosticsState::default();
    state.enabled = true;
    state.reports.push(report);
    state.set_filter(Some(IssueKind::OpenContour));
    for (row, expected_rows) in [(0, PAGE_SIZE), (PAGE_SIZE * 5 + 2, 3)] {
      assert!(state.select(0, row));
      let mut output = context.run_ui(
        egui::RawInput {
          screen_rect: Some(Rect::from_min_size(
            egui::Pos2::ZERO,
            Vec2::new(1000., 4000.),
          )),
          ..Default::default()
        },
        |ui| {
          show_legend(ui, &mut state);
          show_file_report(ui, &state.reports[0], 0, Some(row), state.filter);
        },
      );
      output.textures_delta.clear();
      let labels: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| {
          if let egui::Shape::Text(text) = &shape.shape {
            Some(text.galley.job.text.as_str())
          } else {
            None
          }
        })
        .collect();
      assert_eq!(
        labels
          .iter()
          .filter(|text| text.contains("Запись "))
          .count(),
        expected_rows
      );
      assert!(
        labels
          .iter()
          .any(|text| text.ends_with(&format!("Запись {row}")))
      );
      assert!(
        labels
          .iter()
          .any(|text| text.contains("Достигнут лимит проверки пересечений"))
      );
    }
  }

  #[test]
  fn a_multiline_finding_row_is_clickable() {
    let context = egui::Context::default();
    let finding = Finding {
      kind: IssueKind::OpenContour,
      marker: Marker::Point(Point::default()),
      detail: "Свободный конец с длинным пояснением для проверки переноса текста".repeat(3),
    };
    let mut rect = Rect::NOTHING;
    let mut output = context.run_ui(Default::default(), |ui| {
      ui.set_width(240.0);
      rect = finding_button(ui, &finding, 0, false, CheckProfile::Detail, None).rect;
    });
    output.textures_delta.clear();
    assert!(rect.height() > 30.0);
    let mut clicked = false;
    for pressed in [true, false] {
      let mut output = context.run_ui(
        egui::RawInput {
          events: vec![
            egui::Event::PointerMoved(rect.center()),
            egui::Event::PointerButton {
              pos: rect.center(),
              button: egui::PointerButton::Primary,
              pressed,
              modifiers: Default::default(),
            },
          ],
          ..Default::default()
        },
        |ui| {
          ui.set_width(240.0);
          clicked |= finding_button(ui, &finding, 0, false, CheckProfile::Detail, None).clicked();
        },
      );
      output.textures_delta.clear();
    }
    assert!(clicked);
  }

  #[test]
  fn selected_finding_gets_a_separate_outline_and_caption() {
    let context = egui::Context::default();
    let item = crate::diagnostics_tests::problem_areas();
    let report = crate::diagnostics::analyze(&item);
    let mut output = context.run_ui(Default::default(), |ui| {
      paint_selected_finding(
        ui.painter(),
        &item,
        &report.findings[0],
        0,
        ViewTransform::new(1.0, egui::pos2(0.0, 1800.0)),
        Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1000.0, 800.0)),
      );
    });
    output.textures_delta.clear();
    assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text.contains("Выбрано замечание 1"))));
    assert!(
      output
        .shapes
        .iter()
        .any(|shape| matches!(&shape.shape, egui::Shape::Path(path) if path.stroke.width == 4.0))
    );
  }
}

use std::sync::{
  Arc,
  atomic::{AtomicBool, AtomicUsize, Ordering},
  mpsc::{self, Receiver, TryRecvError},
};

use eframe::egui;

use crate::{
  cad_scene::Appearance,
  diagnostics::{CheckOptions, DiagnosticReport, analyze_scoped, area::restrict_area},
  geometry::{Bounds, DrawingItem},
};

type CheckResult = Result<Vec<DiagnosticReport>, String>;

#[derive(Default)]
pub struct CheckJob {
  requested: bool,
  options: CheckOptions,
  visible: Option<std::collections::HashSet<usize>>,
  sources: Vec<CheckSource>,
  result: Option<Receiver<CheckResult>>,
  cancelled: Arc<AtomicBool>,
  completed: Arc<AtomicUsize>,
  total: usize,
}

// Сравниваем состояние в начале и при получении результата, не в каждом кадре.
#[derive(PartialEq)]
struct CheckSource {
  path: std::path::PathBuf,
  name: String,
  space_index: usize,
  space_name: Option<String>,
  count: usize,
  unsupported: usize,
  unit_factor: f64,
  known_units: bool,
  visible: bool,
  bounds: Bounds,
  layers: Vec<bool>,
  layer_isolation: Option<Vec<bool>>,
  styles: Vec<bool>,
  placement: Option<[crate::geometry::Point; 4]>,
}

impl CheckSource {
  fn capture(item: &DrawingItem, area: Option<Bounds>) -> Self {
    let spaces = &item.appearance.spaces;
    Self {
      path: item.path.clone(),
      name: item.name.clone(),
      space_index: spaces.active,
      space_name: spaces
        .items
        .get(spaces.active)
        .map(|space| space.name.clone()),
      count: item.primitives.len(),
      unsupported: item.unsupported_entities,
      unit_factor: item.units.factor(),
      known_units: item.units.is_known(),
      visible: item.is_visible(),
      bounds: item.bounds,
      layers: item
        .appearance
        .layers
        .iter()
        .map(|layer| layer.visible)
        .collect(),
      layer_isolation: item.appearance.layer_isolation.clone(),
      styles: item
        .appearance
        .styles
        .iter()
        .map(|style| style.visible && style.diagnostic)
        .collect(),
      placement: area.map(|bounds| bounds.corners().map(|point| item.local_point(point))),
    }
  }
}

impl CheckJob {
  #[cfg(test)]
  pub fn request(&mut self) {
    if !self.is_busy() {
      self.options = CheckOptions::default();
      self.visible = None;
      self.requested = true;
    }
  }

  pub fn request_for(&mut self, options: CheckOptions, visible: impl IntoIterator<Item = usize>) {
    self.options = options;
    self.visible = Some(visible.into_iter().collect());
    // До завершения текущего файла храним только последний запрос.
    self.cancelled.store(true, Ordering::Relaxed);
    self.requested = true;
  }

  pub fn cancel(&mut self) {
    self.cancelled.store(true, Ordering::Relaxed);
    self.requested = false;
    self.result = None;
    self.sources.clear();
  }

  pub fn is_busy(&self) -> bool {
    self.requested || self.result.is_some()
  }

  pub fn poll(&mut self, context: &egui::Context, items: &[DrawingItem]) -> Option<CheckResult> {
    let options = self.options;
    if let Some(receiver) = &self.result {
      let result = match receiver.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => Err("Проверка чертежа неожиданно завершилась.".into()),
      };
      self.result = None;
      let sources = std::mem::take(&mut self.sources);
      if !self.requested
        && sources.into_iter().eq(
          items
            .iter()
            .map(|item| CheckSource::capture(item, options.area)),
        )
      {
        return Some(result);
      }
      // Слой, источник или профиль изменился до завершения проверки.
      // Устаревший отчёт не должен появляться даже на один кадр.
      self.requested = true;
    }
    if !self.requested {
      return None;
    }
    self.requested = false;
    self.sources = items
      .iter()
      .map(|item| CheckSource::capture(item, options.area))
      .collect();
    let snapshots: Vec<_> = items
      .iter()
      .enumerate()
      .map(|(index, item)| {
        let selected = item.is_visible()
          && options.file.is_none_or(|i| i == index)
          && self.visible.as_ref().is_none_or(|set| set.contains(&index))
          && options.area.is_none_or(|area| {
            crate::spatial::intersects(area, item.world_bounds(item.canvas_bounds()))
          });
        selected.then(|| snapshot(item))
      })
      .collect();
    self.total = snapshots.iter().flatten().count();
    self.completed = Arc::default();
    self.cancelled = Arc::default();
    let completed = self.completed.clone();
    let cancelled = self.cancelled.clone();
    let wake = context.clone();
    let (sender, receiver) = mpsc::channel();
    match std::thread::Builder::new()
      .name("dxf-check".into())
      .spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
          snapshots
            .into_iter()
            .take_while(|_| !cancelled.load(Ordering::Relaxed))
            .map(|item| {
              let Some(mut item) = item else {
                return DiagnosticReport::skipped();
              };
              let outside = options
                .area
                .map(|area| restrict_area(&mut item, area))
                .unwrap_or_default();
              let report = analyze_scoped(&item, options, &outside);
              completed.fetch_add(1, Ordering::Relaxed);
              wake.request_repaint();
              report
            })
            .collect()
        }))
        .map_err(|_| "Не удалось завершить проверку геометрии. Исходный чертёж не изменён.".into());
        let _ = sender.send(result);
        wake.request_repaint();
      }) {
      Ok(_) => {
        self.result = Some(receiver);
        None
      }
      Err(error) => Some(Err(format!("Не удалось запустить проверку: {error}"))),
    }
  }

  pub fn show(&self, context: &egui::Context) {
    if !self.is_busy() {
      return;
    }
    egui::Modal::new(egui::Id::new("dxf_checking"))
      .backdrop_color(egui::Color32::from_black_alpha(45))
      .show(context, |ui| {
        ui.set_width(350.0);
        ui.horizontal(|ui| {
          ui.add(egui::Spinner::new().size(28.0));
          ui.heading("Проверка геометрии…");
        });
        ui.label(format!(
          "Проверено файлов: {} / {}",
          self.completed.load(Ordering::Relaxed),
          self.total
        ));
        ui.label("Чертежи не изменяются. На больших планах проверка может занять некоторое время.");
      });
    context.request_repaint_after(std::time::Duration::from_millis(16));
  }
}

fn snapshot(item: &DrawingItem) -> DrawingItem {
  // Анализу нужны исходные кривые и видимость слоёв, но не текст, заливки и экранные сетки.
  DrawingItem {
    rotation: item.rotation,
    appearance: Appearance {
      // Параметры эллиптических дуг отличают внутренние хорды от настоящих стыков.
      // Узлы привязок и списки дуг для показа остаются в исходной сцене.
      source_curves: item
        .appearance
        .source_curves
        .iter()
        .filter(|(_, curve)| !curve.ellipses.is_empty())
        .map(|(&index, curve)| {
          (
            index,
            crate::cad_scene::SourceCurve {
              nodes: Vec::new(),
              arc_segments: Vec::new(),
              ellipses: curve.ellipses.clone(),
              ..*curve
            },
          )
        })
        .collect(),
      elevations: item.appearance.elevations.clone(),
      layers: item.appearance.layers.clone(),
      layer_isolation: item.appearance.layer_isolation.clone(),
      layer_bounds: item.appearance.layer_bounds,
      styles: item.appearance.styles.clone(),
      ..Default::default()
    },
    primitives: item.primitives.clone(),
    path: item.path.clone(),
    name: item.name.clone(),
    bounds: item.bounds,
    offset: item.offset,
    scale: item.scale,
    units: item.units,
    unsupported_entities: item.unsupported_entities,
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::diagnostics::analyze;

  #[test]
  fn background_check_returns_the_same_findings_and_cannot_start_twice() {
    let mut item = crate::dxf_import::load_dxf(
      &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/measurement_demo.dxf"),
    )
    .unwrap();
    item.appearance.styles[0].visible = false;
    let expected = analyze(&item);
    let mut job = CheckJob::default();
    let context = egui::Context::default();
    job.request();
    assert!(job.is_busy());
    assert!(job.poll(&context, std::slice::from_ref(&item)).is_none());
    job.request();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
      if let Some(result) = job.poll(&context, std::slice::from_ref(&item)) {
        let reports = result.unwrap();
        assert_eq!(reports.len(), 1);
        assert_eq!(format!("{:?}", reports[0]), format!("{expected:?}"));
        assert!(!job.is_busy());
        break;
      }
      assert!(std::time::Instant::now() < deadline);
      std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(!item.appearance.styles[0].visible);
  }

  #[test]
  fn disconnected_worker_clears_busy_state_and_reports_an_error() {
    let (sender, receiver) = mpsc::channel();
    drop(sender);
    let mut job = CheckJob {
      result: Some(receiver),
      ..Default::default()
    };
    assert!(job.poll(&egui::Context::default(), &[]).unwrap().is_err());
    assert!(!job.is_busy());
  }

  fn finish(job: &mut CheckJob, items: &[DrawingItem]) -> Vec<DiagnosticReport> {
    let context = egui::Context::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
      if let Some(result) = job.poll(&context, items) {
        return result.unwrap();
      }
      assert!(std::time::Instant::now() < deadline);
      std::thread::sleep(std::time::Duration::from_millis(2));
    }
  }

  fn manual_ellipse(ratio: f64, units: i16, crossed: bool) -> DrawingItem {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("ellipse.dxf");
    let crossing = if crossed {
      "0\nCIRCLE\n10\n20\n20\n0\n40\n1\n0\nLINE\n10\n-2\n20\n0.02\n11\n2\n21\n0.02\n"
    } else {
      ""
    };
    std::fs::write(
      &path,
      format!(
        "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1027\n9\n$INSUNITS\n70\n6\n0\nENDSEC\n\
         0\nSECTION\n2\nENTITIES\n{crossing}0\nELLIPSE\n10\n0\n20\n0\n11\n1\n21\n0\n40\n{ratio}\n\
         41\n0\n42\n6.283185307179586\n0\nENDSEC\n0\nEOF\n"
      ),
    )
    .unwrap();
    let mut item = crate::dxf_import::load_dxf(&path).unwrap();
    item.set_units_keeping_center(crate::geometry::LengthUnit::from_dxf_code(units));
    item
  }

  fn verify_ellipse_check(item: DrawingItem, expected_crossings: usize) {
    use crate::diagnostics::IssueKind;
    let direct = analyze(&item);
    assert_eq!(direct.count(IssueKind::Intersection), expected_crossings);
    assert!(!direct.limited);
    let mut job = CheckJob::default();
    job.request_for(CheckOptions::default(), [0]);
    let reports = finish(&mut job, std::slice::from_ref(&item));
    assert_eq!(reports.len(), 1);
    let background = &reports[0];
    assert_eq!(background.limited, direct.limited);
    assert_eq!(
      background.count(IssueKind::Intersection),
      expected_crossings
    );
    assert_eq!(format!("{background:?}"), format!("{direct:?}"));
  }

  #[test]
  fn background_ellipse_keeps_narrow_arc_after_manual_millimeters() {
    verify_ellipse_check(manual_ellipse(0.1, 4, false), 0);
  }

  #[test]
  fn background_ellipse_does_not_reach_contact_limit_after_manual_micrometers() {
    verify_ellipse_check(manual_ellipse(0.5, 13, false), 0);
  }

  #[test]
  fn background_ellipse_preserves_real_crossings() {
    verify_ellipse_check(manual_ellipse(0.1, 4, true), 2);
  }

  #[test]
  fn background_ellipse_snapshot_omits_unrelated_curves_and_display_nodes() {
    let item = manual_ellipse(0.1, 4, true);
    assert_eq!(item.appearance.source_curves.len(), 2);
    let snapshot = snapshot(&item);
    assert_eq!(snapshot.appearance.source_curves.len(), 1);
    let kept = &snapshot.appearance.source_curves[&2];
    assert_eq!(kept.ellipses.len(), 1);
    assert!(kept.nodes.is_empty() && kept.arc_segments.is_empty());
    assert!(!item.appearance.source_curves[&2].nodes.is_empty());
  }

  #[test]
  #[ignore = "Нужен контрольный чертёж DXF_ELLIPSE_FIXTURES"]
  fn background_ellipse_matches_desktop_example_in_micrometers() {
    let folder = std::path::PathBuf::from(std::env::var_os("DXF_ELLIPSE_FIXTURES").unwrap());
    let mut item = crate::dxf_import::load_dxf(&folder.join("ellipse-m.dxf")).unwrap();
    item.set_units_keeping_center(crate::geometry::LengthUnit::from_dxf_code(13));
    verify_ellipse_check(item, 0);
  }

  #[test]
  #[ignore = "Нужен локальный план DXF_HEAVY_FIXTURE"]
  fn background_ellipse_large_plan_copies_only_required_metadata() {
    let path = std::path::PathBuf::from(std::env::var_os("DXF_HEAVY_FIXTURE").unwrap());
    let item = crate::dxf_import::load_dxf(&path).unwrap();
    let original = &item.appearance.source_curves;
    let copy = snapshot(&item);
    let selected = &copy.appearance.source_curves;
    assert!(selected.len() < original.len());
    assert_eq!(
      selected.len(),
      original.values().filter(|c| !c.ellipses.is_empty()).count()
    );
    for (&index, curve) in selected {
      assert!(curve.nodes.is_empty() && curve.arc_segments.is_empty());
      assert_eq!(curve.ellipses.len(), original[&index].ellipses.len());
    }
    eprintln!(
      "Кривых в исходнике {}, в фоновой копии {}, дуг {}",
      original.len(),
      selected.len(),
      selected
        .values()
        .map(|curve| curve.ellipses.len())
        .sum::<usize>()
    );
  }

  #[test]
  fn a_late_report_from_hidden_layers_is_never_published() {
    let mut items = [crate::diagnostics_tests::problem_areas()];
    let mut job = CheckJob::default();
    job.request();
    assert!(job.poll(&egui::Context::default(), &items).is_none());
    for layer in &mut items[0].appearance.layers {
      layer.visible = false;
    }
    let reports = finish(&mut job, &items);
    assert_eq!(reports[0].findings.len(), analyze(&items[0]).findings.len());
    assert_eq!(reports[0].elevation.checked, 0);
  }

  #[test]
  fn a_late_report_cannot_cross_spaces_with_equal_counts_and_bounds() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("spaces.dxf");
    std::fs::write(
      &path,
      concat!(
        "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1027\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n",
        "0\nSECTION\n2\nENTITIES\n",
        "0\nLINE\n10\n0\n20\n0\n11\n100\n21\n100\n",
        "0\nLINE\n67\n1\n410\nLayout1\n10\n0\n20\n100\n11\n100\n21\n0\n",
        "0\nENDSEC\n0\nEOF\n",
      ),
    )
    .unwrap();
    let mut items = [crate::dxf_import::load_dxf(&path).unwrap()];
    let model_bounds = items[0].bounds;
    let mut job = CheckJob::default();
    job.request();
    assert!(job.poll(&egui::Context::default(), &items).is_none());
    crate::cad_scene::select_space(&mut items[0], 1).unwrap();
    assert_eq!(items[0].bounds, model_bounds);
    assert_eq!(items[0].primitives.len(), 1);
    let reports = finish(&mut job, &items);
    assert!(matches!(
      reports[0].findings[0].marker,
      crate::diagnostics::Marker::Point(p) if p == crate::geometry::Point::new(0., 100.)
    ));
  }

  #[test]
  fn changing_units_replaces_late_results_even_if_the_factor_is_one() {
    let mut items = [crate::diagnostics_tests::problem_areas()];
    let mut job = CheckJob::default();
    for code in [0, 1] {
      job.request();
      assert!(job.poll(&egui::Context::default(), &items).is_none());
      items[0].units = crate::geometry::LengthUnit::from_dxf_code(code);
      let reports = finish(&mut job, &items);
      assert_eq!(
        format!("{:?}", reports[0]),
        format!("{:?}", analyze(&items[0]))
      );
    }
  }

  #[test]
  fn latest_file_and_profile_replace_a_queued_report_without_resetting_the_filter() {
    use crate::diagnostics::{CheckProfile, DiagnosticsState, IssueKind, Severity};
    let items = [
      crate::diagnostics_tests::problem_areas(),
      crate::diagnostics_tests::problem_areas(),
    ];
    let mut state = DiagnosticsState::default();
    state.toggle(&items);
    state.select(0, 0);
    let mut job = CheckJob::default();
    job.request_for(CheckOptions::default(), 0..2);
    assert!(job.poll(&egui::Context::default(), &items).is_none());
    state.options.profile = CheckProfile::Plan;
    state.options.file = Some(1);
    state.invalidate();
    job.request_for(state.options, 0..2);
    state.set_filter(Some(IssueKind::OpenContour));
    assert!(state.take_focus_request().is_none());
    state.reports = finish(&mut job, &items);
    assert_eq!(state.reports.len(), 2);
    assert!(state.reports[0].skipped);
    let report = &state.reports[1];
    assert!(!report.skipped);
    assert_eq!(report.profile, CheckProfile::Plan);
    assert_eq!(
      IssueKind::OpenContour.severity(report.profile),
      Severity::Note
    );
    assert_eq!(report.findings.len(), analyze(&items[1]).findings.len());
    assert_eq!(
      state.navigation_position(),
      (0, report.count(IssueKind::OpenContour))
    );
    assert!(state.navigate(true));
    assert_eq!(state.selected.unwrap().item, 1);
    job.request_for(state.options, [0]);
    assert!(finish(&mut job, &items).iter().all(|r| r.skipped));
  }

  #[test]
  fn cancelling_drops_old_results_and_allows_a_new_job() {
    let items = [crate::diagnostics_tests::problem_areas()];
    let mut job = CheckJob::default();
    let context = egui::Context::default();
    job.request();
    assert!(job.poll(&context, &items).is_none());
    job.cancel();
    assert!(!job.is_busy());
    assert!(job.poll(&context, &items).is_none());
    job.request_for(CheckOptions::default(), []);
    assert!(finish(&mut job, &items)[0].skipped);
  }
}

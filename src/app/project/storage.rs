use std::{
  fs::{self, File},
  io::{Read, Write},
  path::Path,
  sync::atomic::{AtomicBool, Ordering},
};

use serde::{Deserialize, Serialize};

use super::model::{Scene, Workspace};
use crate::source_stamp::SourceStamp;

pub(super) const EXTENSION: &str = "dxfcanvas";
const VERSION: u32 = 1;
const FORMAT: &str = "DXF Canvas";
// Проект содержит ссылки и измерения, но не геометрию чертежей.
const MAX_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Kind {
  Project,
  Session,
}

#[derive(Deserialize)]
struct Header {
  format: String,
  version: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
  format: String,
  version: u32,
  kind: Kind,
  checksum: u32,
  workspace: Workspace,
}

pub(super) fn is_project(path: &Path) -> bool {
  path
    .extension()
    .is_some_and(|s| s.eq_ignore_ascii_case(EXTENSION))
}

fn require_extension(path: &Path) -> Result<(), String> {
  if !is_project(path)
    || path
      .file_name()
      .is_none_or(|name| name.to_string_lossy().contains(':'))
  {
    return Err(
      "Выберите имя с расширением .dxfcanvas. Сохранение поверх чертежа запрещено.".into(),
    );
  }
  Ok(())
}

fn checksum(workspace: &Workspace) -> Result<u32, String> {
  let data = serde_json::to_vec(workspace).map_err(|error| error.to_string())?;
  Ok(crc32fast::hash(&data))
}

fn read(path: &Path) -> Result<Document, String> {
  let file = File::open(path).map_err(|error| format!("Проект недоступен. {error}"))?;
  let mut data = Vec::new();
  file
    .take(MAX_BYTES + 1)
    .read_to_end(&mut data)
    .map_err(|error| error.to_string())?;
  if data.len() as u64 > MAX_BYTES {
    return Err("Размер файла проекта превышает 32 МБ.".into());
  }
  let header: Header = serde_json::from_slice(&data)
    .map_err(|error| format!("Не удалось прочитать заголовок проекта. {error}"))?;
  if header.format != FORMAT {
    return Err("Файл другого формата.".into());
  }
  if header.version != VERSION {
    return Err(format!(
      "Версия проекта {} не поддерживается.",
      header.version
    ));
  }
  let document: Document =
    serde_json::from_slice(&data).map_err(|error| format!("Повреждён файл проекта. {error}"))?;
  document.workspace.validate()?;
  if checksum(&document.workspace)? != document.checksum {
    return Err("Повреждён проект. Не совпадает контрольная сумма.".into());
  }
  Ok(document)
}

pub(super) fn write(
  path: &Path,
  kind: Kind,
  expected: Option<u32>,
  workspace: Workspace,
  cancelled: &AtomicBool,
  progress: impl Fn(&str),
) -> Result<u32, String> {
  require_extension(path)?;
  workspace.validate()?;
  let parent = path.parent().ok_or("Выберите папку проекта.")?;
  if kind == Kind::Session {
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
  }
  for (index, file) in workspace.files.iter().enumerate() {
    progress(&format!(
      "Проверка исходников · {} из {}",
      index + 1,
      workspace.files.len()
    ));
    let stamp = SourceStamp::read(&file.path, cancelled)
      .map_err(|error| format!("Недоступен чертёж {}. {error}", file.path.display()))?;
    if file.source != stamp {
      return Err(format!(
        "С момента открытия изменился чертёж {}. Сохранение отменено.",
        file.path.display()
      ));
    }
  }
  let checksum = checksum(&workspace)?;
  let document = Document {
    format: FORMAT.into(),
    version: VERSION,
    kind,
    checksum,
    workspace,
  };
  let bytes = serde_json::to_vec(&document).map_err(|error| error.to_string())?;
  if bytes.len() as u64 > MAX_BYTES {
    return Err("Размер проекта превышает 32 МБ.".into());
  }
  let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
  temporary
    .write_all(&bytes)
    .and_then(|_| temporary.as_file().sync_all())
    .map_err(|error| format!("Не удалось записать временный файл. {error}"))?;
  let verified = read(temporary.path())?;
  if verified.checksum != checksum || verified.kind != kind {
    return Err("Запись не прошла проверку.".into());
  }
  // До последней операции прежний файл остаётся на месте даже при ошибке чтения или записи.
  let exists = path.try_exists().map_err(|error| error.to_string())?;
  if exists {
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
      return Err("Нельзя сохранить проект поверх папки или ссылки.".into());
    }
    let old =
      read(path).map_err(|error| format!("Существующий файл оставлен без изменений. {error}"))?;
    if kind != old.kind {
      return Err("Для проекта и автоматического снимка нужны разные файлы.".into());
    }
    if expected.is_some_and(|sum| old.checksum != sum) {
      return Err("Проект изменён на диске. Выберите «Сохранить проект как…».".into());
    }
  }
  if cancelled.load(Ordering::Relaxed) {
    return Err("Сохранение отменено.".into());
  }
  for file in &document.workspace.files {
    file
      .source
      .check_metadata(&file.path)
      .map_err(|error| format!("{}\n{error}", file.path.display()))?;
  }
  let saved = if exists {
    temporary.persist(path)
  } else {
    temporary.persist_noclobber(path)
  };
  saved.map_err(|error| format!("Не удалось завершить запись проекта. {}", error.error))?;
  Ok(checksum)
}

pub(super) struct Loaded {
  pub scene: Scene,
  pub workspace: Workspace,
  pub checksum: u32,
  pub kind: Kind,
}

pub(super) fn load(
  path: &Path,
  cancelled: &AtomicBool,
  progress: impl Fn(&str),
) -> Result<Loaded, String> {
  require_extension(path)?;
  let Document {
    mut workspace,
    checksum,
    kind,
    ..
  } = read(path)?;
  let total = workspace.files.len();
  let mut scene = Scene::default();
  for (index, file) in workspace.files.iter_mut().enumerate() {
    let path = file.path.clone();
    let status = |phase: &str| {
      progress(&format!(
        "Файл {} из {total}\n{}\n{phase}",
        index + 1,
        path.display()
      ))
    };
    status("Проверка исходника…");
    if cancelled.load(Ordering::Relaxed) {
      return Err("Открытие отменено.".into());
    }
    file
      .source
      .check_metadata(&path)
      .and_then(|_| crate::dwg_import::load_cancellable(&path, status, cancelled))
      .and_then(|item| scene.add(file, item))
      .map_err(|error| format!("{}\n{error}", path.display()))?;
  }
  // За время преобразования последнего DWG первый файл мог исчезнуть.
  for file in &workspace.files {
    file
      .source
      .check_metadata(&file.path)
      .map_err(|error| format!("{}\n{error}", file.path.display()))?;
  }
  if cancelled.load(Ordering::Relaxed) {
    return Err("Открытие отменено.".into());
  }
  Ok(Loaded {
    scene,
    workspace,
    checksum,
    kind,
  })
}

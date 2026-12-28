use std::{
  fs::{self, File},
  io::{self, Read},
  path::Path,
  sync::atomic::{AtomicBool, Ordering},
  time::SystemTime,
};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceStamp {
  bytes: u64,
  modified: Option<SystemTime>,
  checksum: u32,
}

impl SourceStamp {
  // DXF уже прочитан для разбора. Считаем сумму по тем же данным без второго чтения.
  pub fn from_bytes(path: &Path, bytes: &[u8]) -> io::Result<Self> {
    let info = fs::metadata(path)?;
    if info.len() != bytes.len() as u64 {
      return Err(io::Error::other("Файл изменился во время чтения"));
    }
    Ok(Self {
      bytes: info.len(),
      modified: info.modified().ok(),
      checksum: crc32fast::hash(bytes),
    })
  }

  // DWG читает внешний конвертер. Не размещаем вторую копию всего файла в памяти.
  pub fn read(path: &Path, cancelled: &AtomicBool) -> Result<Self, String> {
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let info = file.metadata().map_err(|error| error.to_string())?;
    let mut checksum = crc32fast::Hasher::new();
    let mut buffer = vec![0; 128 * 1024];
    let mut bytes = 0;
    loop {
      if cancelled.load(Ordering::Relaxed) {
        return Err("Загрузка отменена.".into());
      }
      let count = file.read(&mut buffer).map_err(|error| error.to_string())?;
      if count == 0 {
        break;
      }
      bytes += count as u64;
      checksum.update(&buffer[..count]);
    }
    let stamp = Self {
      bytes,
      modified: info.modified().ok(),
      checksum: checksum.finalize(),
    };
    stamp.check_metadata(path)?;
    Ok(stamp)
  }

  pub fn check_metadata(&self, path: &Path) -> Result<(), String> {
    let info = fs::metadata(path).map_err(|error| format!("Файл недоступен. {error}"))?;
    if !info.is_file() || info.len() != self.bytes || info.modified().ok() != self.modified {
      return Err("Исходный чертёж изменился.".into());
    }
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn project_source_checksum_covers_every_chunk_and_handles_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Набор.dwg");
    let bytes = vec![42; 300_001];
    fs::write(&path, &bytes).unwrap();
    let stamp = SourceStamp::from_bytes(&path, &bytes).unwrap();
    assert_eq!(
      stamp,
      SourceStamp::read(&path, &AtomicBool::new(false)).unwrap()
    );
    assert!(SourceStamp::read(&path, &AtomicBool::new(true)).is_err());
    assert_eq!(bytes, fs::read(&path).unwrap());
  }
}

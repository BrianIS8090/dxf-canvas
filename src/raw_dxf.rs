use std::collections::{BTreeMap, HashMap, HashSet};

use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};

// Ключи нужны только для поиска. В подписи слоя, листа и блока оставляем исходное имя.
pub fn name_key(name: &str) -> String {
  name.to_uppercase()
}

pub fn text_encoding(bytes: &[u8]) -> &'static Encoding {
  if bytes.starts_with(b"AutoCAD Binary DXF") {
    return WINDOWS_1252;
  }
  let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
  let mut lines = bytes.split(|byte| *byte == b'\n');
  let mut in_header = false;
  let mut section_pending = false;
  let mut variable = String::new();
  let mut version = String::new();
  let mut code_page = String::new();
  while let (Some(code), Some(value)) = (lines.next(), lines.next()) {
    let code = std::str::from_utf8(code).unwrap_or("").trim();
    let value = String::from_utf8_lossy(value);
    let value = value.trim();
    if code == "0" && value == "SECTION" {
      section_pending = true;
    } else if code == "2" && section_pending {
      in_header = value == "HEADER";
      section_pending = false;
      if !in_header {
        break;
      }
    } else if code == "0" && value == "ENDSEC" && in_header {
      break;
    } else if in_header {
      if code == "9" {
        variable = value.to_owned();
      } else if variable == "$ACADVER" && code == "1" {
        version = value.to_owned();
      } else if variable == "$DWGCODEPAGE" && code == "3" {
        code_page = value.to_ascii_uppercase();
      }
    }
  }
  // DXF 2007 и новее хранит строки в UTF-8 независимо от исторического DWGCODEPAGE.
  if version
    .strip_prefix("AC")
    .and_then(|number| number.parse::<u32>().ok())
    .is_some_and(|version| version >= 1021)
  {
    return UTF_8;
  }
  let label = match code_page.as_str() {
    "ANSI_932" => "shift_jis".to_owned(),
    "ANSI_936" => "gbk".to_owned(),
    "ANSI_949" => "euc-kr".to_owned(),
    "ANSI_950" => "big5".to_owned(),
    "DOS866" | "DOS_866" => "ibm866".to_owned(),
    value => value.replace("ANSI_", "windows-").replace("UTF_8", "UTF-8"),
  };
  Encoding::for_label(label.as_bytes()).unwrap_or_else(|| {
    if std::str::from_utf8(bytes).is_ok() {
      UTF_8
    } else {
      WINDOWS_1252
    }
  })
}

#[derive(Clone, Debug, Default)]
pub struct Record {
  pub kind: String,
  pub pairs: Vec<(i16, String)>,
}

impl Record {
  fn handle(&self, code: i16) -> u64 {
    self.text(code).and_then(parse_handle).unwrap_or_default()
  }

  pub fn text(&self, code: i16) -> Option<&str> {
    self
      .pairs
      .iter()
      .find(|pair| pair.0 == code)
      .map(|pair| pair.1.as_str())
  }
  pub fn number(&self, code: i16, default: f64) -> f64 {
    self
      .text(code)
      .and_then(|text| text.trim().parse().ok())
      .filter(|v: &f64| v.is_finite())
      .unwrap_or(default)
  }
  pub fn integer(&self, code: i16, default: i32) -> i32 {
    self
      .text(code)
      .and_then(|text| text.trim().parse().ok())
      .unwrap_or(default)
  }
}

fn parse_handle(value: &str) -> Option<u64> {
  u64::from_str_radix(value.trim(), 16)
    .ok()
    .filter(|h| *h != 0)
}

pub struct Entry {
  pub kind: String,
  pub handle: u64,
  owner: u64,
  paper: Option<bool>,
  layout: Option<String>,
}

#[derive(Default)]
struct BlockRecord {
  name: String,
  layout: u64,
}

struct Layout {
  name: String,
  handle: u64,
  owner: u64,
  order: i32,
}

// У одного листа может быть имя вкладки, служебное имя блока и ссылка на запись таблицы.
// Записи LAYOUT обычно идут после ENTITIES, поэтому связываем их по завершении чтения.
#[derive(Default)]
pub struct Spaces {
  pub names: Vec<String>,
  by_name: HashMap<String, usize>,
  by_owner: HashMap<u64, usize>,
  by_block: HashMap<String, usize>,
  pub conflicts: HashMap<usize, usize>,
}

fn is_model(name: &str) -> bool {
  matches!(name, "*MODEL_SPACE" | "$MODEL_SPACE")
}

fn is_sheet(name: &str) -> bool {
  name
    .strip_prefix("*PAPER_SPACE")
    .or_else(|| name.strip_prefix("$PAPER_SPACE"))
    .is_some_and(|suffix| suffix.bytes().all(|c| c.is_ascii_digit()))
}

impl Spaces {
  fn named(&mut self, name: &str) -> usize {
    let key = name_key(name);
    if let Some(&index) = self.by_name.get(&key) {
      return index;
    }
    let index = self.names.len();
    self.names.push(name.to_owned());
    self.by_name.insert(key, index);
    index
  }

  pub fn block(&mut self, key: &str) -> Option<usize> {
    if is_model(key) {
      return Some(0);
    }
    if let Some(&index) = self.by_block.get(key) {
      return Some(index);
    }
    if !is_sheet(key) {
      return None;
    }
    let suffix = &key["*PAPER_SPACE".len()..];
    let number = suffix.parse::<usize>().map_or(1, |n| n.saturating_add(2));
    let index = self.named(&format!("Лист {number}"));
    self.by_block.insert(key.to_owned(), index);
    Some(index)
  }

  pub fn entity(&mut self, entry: Option<&Entry>, paper: bool, container: Option<usize>) -> usize {
    if let Some(entry) = entry {
      // Владелец из таблицы и сам блок пространства первичны. Группа 410 может
      // содержать локальное имя модели или устаревшее имя переименованного листа.
      let owner = self.by_owner.get(&entry.owner).copied();
      if let Some(index) = container.or(owner) {
        let conflict = owner.is_some_and(|i| i != index)
          || entry.paper.is_some_and(|on_sheet| on_sheet != (index != 0))
          || entry
            .layout
            .as_ref()
            .is_some_and(|name| self.by_name.get(&name_key(name)).copied() != Some(index));
        if conflict {
          *self.conflicts.entry(index).or_default() += 1;
        }
        return index;
      }
      if let Some(name) = &entry.layout {
        let index = self.named(name);
        if index != 0 {
          return index;
        }
      }
    }
    if let Some(index) = container {
      return index;
    }
    if paper || entry.is_some_and(|e| e.paper == Some(true)) {
      self.block("*PAPER_SPACE").unwrap()
    } else {
      0
    }
  }
}

#[derive(Default)]
pub struct RawDxf {
  pub layers: HashMap<String, Record>,
  pub extras: HashMap<String, Vec<Record>>,
  pub entity_overrides: HashMap<u64, Record>,
  pub mtexts: HashMap<String, Vec<Record>>,
  pub counts: BTreeMap<String, usize>,
  pub sequence: HashMap<String, Vec<Entry>>,
  blocks: BTreeMap<u64, BlockRecord>,
  layouts: Vec<Layout>,
  pub wipeouts: HashMap<String, Vec<Record>>,
  pub draw_order: HashMap<u64, u64>,
  pub binary: bool,
}

impl RawDxf {
  pub fn spaces(&self) -> Spaces {
    let mut spaces = Spaces::default();
    spaces.names.push("Модель".to_owned());
    spaces.by_name.insert("MODEL".to_owned(), 0);
    let mut layouts: Vec<_> = self.layouts.iter().collect();
    layouts.sort_by_key(|layout| layout.order);
    let owners: HashMap<_, _> = self
      .blocks
      .iter()
      .filter(|(_, block)| block.layout != 0)
      .map(|(&handle, block)| (block.layout, handle))
      .collect();
    for layout in layouts {
      let handle = owners.get(&layout.handle).copied().unwrap_or(layout.owner);
      let owner = self.blocks.get(&handle);
      let index = if owner.is_some_and(|block| is_model(&block.name)) {
        spaces.by_name.insert(name_key(&layout.name), 0);
        0
      } else {
        spaces.named(&layout.name)
      };
      if handle != 0 {
        spaces.by_owner.insert(handle, index);
      }
    }
    for (&handle, block) in &self.blocks {
      if is_model(&block.name) {
        spaces.by_owner.insert(handle, 0);
      }
    }
    // Имя вкладки модели может быть локализовано даже в DXF без записей LAYOUT.
    // Объекты обычных блоков получают пространство от INSERT, поэтому не участвуют здесь.
    let mut model_titles = HashSet::new();
    for (block, entries) in &self.sequence {
      if !block.is_empty() && !is_model(block) {
        continue;
      }
      for entry in entries {
        if let Some(title) = &entry.layout
          && (is_model(block) || spaces.by_owner.get(&entry.owner) == Some(&0))
          && entry.paper != Some(true)
        {
          model_titles.insert(name_key(title));
        }
      }
    }
    // Имена листов закрепляем в порядке появления, даже если не у всех есть флаг 67.
    for entry in self.sequence.get("").into_iter().flatten() {
      if let Some(title) = &entry.layout
        && !spaces.by_owner.contains_key(&entry.owner)
        && self
          .blocks
          .get(&entry.owner)
          .is_none_or(|block| is_sheet(&block.name))
        && (entry.paper == Some(true)
          || self.blocks.contains_key(&entry.owner)
          || !model_titles.contains(&name_key(title)))
      {
        let index = spaces.named(title);
        if entry.owner != 0 && index != 0 {
          spaces.by_owner.insert(entry.owner, index);
        }
      }
    }
    for (&handle, block) in &self.blocks {
      if is_sheet(&block.name)
        && !spaces.by_owner.contains_key(&handle)
        && let Some(title) = self
          .sequence
          .get(&block.name)
          .into_iter()
          .flatten()
          .find_map(|entry| entry.layout.as_deref())
      {
        let index = spaces.named(title);
        if index != 0 {
          spaces.by_owner.insert(handle, index);
        }
      }
    }
    for title in model_titles {
      spaces.by_name.entry(title).or_insert(0);
    }
    for (&handle, block) in &self.blocks {
      let index = spaces
        .by_owner
        .get(&handle)
        .copied()
        .or_else(|| spaces.block(&block.name));
      if let Some(index) = index {
        spaces.by_owner.insert(handle, index);
        spaces.by_block.insert(block.name.clone(), index);
      }
    }
    spaces
  }

  pub fn from_bytes(bytes: &[u8], encoding: &'static Encoding) -> Self {
    if bytes.starts_with(b"AutoCAD Binary DXF") {
      return Self {
        binary: true,
        ..Default::default()
      };
    }
    Self::parse(&encoding.decode(bytes).0)
  }

  pub fn parse(text: &str) -> Self {
    let mut result = Self::default();
    let mut section = String::new();
    let mut block = String::new();
    let mut record = Record::default();
    let mut lines = text.lines();
    let mut extension_depth = 0_usize;
    while let (Some(code), Some(value)) = (lines.next(), lines.next()) {
      let Ok(code) = code.trim().parse::<i16>() else {
        continue;
      };
      if code == 0 {
        extension_depth = 0;
        result.accept(&record, &mut section, &mut block);
        record = Record {
          kind: value.trim().to_owned(),
          pairs: Vec::new(),
        };
      } else {
        // Ссылка 330 внутри ACAD_REACTORS не является владельцем объекта.
        if code == 102 {
          if value.starts_with('{') {
            extension_depth += 1;
          } else if value.starts_with('}') {
            extension_depth = extension_depth.saturating_sub(1);
          }
        }
        if code == 330 && extension_depth > 0 {
          continue;
        }
        // Не удерживаем координаты десятков тысяч обычных линий второй раз.
        let retain_all = matches!(
          record.kind.as_str(),
          "HATCH"
            | "ARC_DIMENSION"
            | "LAYER"
            | "SECTION"
            | "BLOCK"
            | "WIPEOUT"
            | "SORTENTSTABLE"
            | "BLOCK_RECORD"
            | "LAYOUT"
        );
        if retain_all
          || matches!(code, 5 | 62 | 67 | 70 | 330 | 410 | 420 | 440)
          || (record.kind == "DIMENSION" && matches!(code, 2 | 6 | 8 | 48 | 60 | 100 | 370))
          || (record.kind == "MTEXT" && matches!(code, 11 | 21 | 31 | 41 | 50))
        {
          record.pairs.push((code, value.trim_end().to_owned()));
        }
      }
    }
    result.accept(&record, &mut section, &mut block);
    result
  }

  fn accept(&mut self, record: &Record, section: &mut String, block: &mut String) {
    match record.kind.as_str() {
      "SECTION" if section.is_empty() => {
        *section = record.text(2).unwrap_or("").to_owned();
        return;
      }
      "ENDSEC" => {
        section.clear();
        block.clear();
        return;
      }
      "BLOCK" => {
        *block = name_key(record.text(2).unwrap_or(""));
        let owner = record.handle(330);
        if owner != 0 {
          self.blocks.entry(owner).or_default().name = block.clone();
        }
        return;
      }
      "ENDBLK" => {
        block.clear();
        return;
      }
      _ => {}
    }
    if section == "TABLES" && record.kind == "BLOCK_RECORD" && record.handle(5) != 0 {
      self.blocks.insert(
        record.handle(5),
        BlockRecord {
          name: name_key(record.text(2).unwrap_or("")),
          layout: record.handle(340),
        },
      );
    }
    if section == "OBJECTS" && record.kind == "LAYOUT" {
      // В начале LAYOUT те же коды 1 и 330 относятся к параметрам печати и словарю.
      let last = |code| {
        record
          .pairs
          .iter()
          .rev()
          .find(|pair| pair.0 == code)
          .map(|pair| pair.1.trim())
      };
      if let Some(name) = last(1).filter(|name| !name.is_empty()) {
        self.layouts.push(Layout {
          name: name.to_owned(),
          handle: record.handle(5),
          owner: last(330).and_then(parse_handle).unwrap_or_default(),
          order: record.integer(71, i32::MAX),
        });
      }
    }
    if section == "OBJECTS" && record.kind == "SORTENTSTABLE" {
      let mut entity = None;
      for (code, value) in &record.pairs {
        let handle = u64::from_str_radix(value.trim(), 16).ok();
        if *code == 331 {
          entity = handle;
        } else if *code == 5
          && let (Some(entity), Some(sort)) = (entity.take(), handle)
        {
          self.draw_order.insert(entity, sort);
        }
      }
    }
    if section == "TABLES" && record.kind == "LAYER" {
      self
        .layers
        .insert(name_key(record.text(2).unwrap_or("0")), record.clone());
    }
    if section == "ENTITIES" || section == "BLOCKS" {
      if matches!(record.kind.as_str(), "SEQEND" | "VERTEX" | "EOF" | "") {
        return;
      }
      *self.counts.entry(record.kind.clone()).or_default() += 1;
      self.sequence.entry(block.clone()).or_default().push(Entry {
        kind: record.kind.clone(),
        handle: record.handle(5),
        owner: if record.kind == "HATCH" {
          // После группы 91 код 330 указывает на границу штриховки.
          record
            .pairs
            .iter()
            .take_while(|pair| pair.0 != 91)
            .find(|pair| pair.0 == 330)
            .and_then(|pair| parse_handle(&pair.1))
            .unwrap_or_default()
        } else {
          record.handle(330)
        },
        paper: record.text(67).map(|_| record.integer(67, 0) == 1),
        layout: record
          .text(410)
          .map(str::trim)
          .filter(|s| !s.is_empty())
          .map(str::to_owned),
      });
      if record.kind == "WIPEOUT" {
        self
          .wipeouts
          .entry(block.clone())
          .or_default()
          .push(record.clone());
      }
      if record.kind == "MTEXT" {
        self
          .mtexts
          .entry(block.clone())
          .or_default()
          .push(record.clone());
      }
      if matches!(
        record.kind.as_str(),
        "HATCH" | "ARC_DIMENSION" | "DIMENSION"
      ) {
        self
          .extras
          .entry(block.clone())
          .or_default()
          .push(record.clone());
      } else if (record.kind == "MTEXT" || record.text(420).is_some() || record.text(440).is_some())
        && let Some(handle) = record
          .text(5)
          .and_then(|v| u64::from_str_radix(v.trim(), 16).ok())
      {
        self.entity_overrides.insert(handle, record.clone());
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  #[test]
  fn captures_hatches_and_frozen_layers_that_the_dxf_reader_omits() {
    let raw = RawDxf::parse(
      "0\nSECTION\n2\nTABLES\n0\nLAYER\n2\nHidden\n70\n1\n62\n-3\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nHATCH\n8\nHidden\n91\n1\n0\nENDSEC\n0\nEOF\n",
    );
    assert_eq!(raw.layers["HIDDEN"].integer(70, 0), 1);
    assert_eq!(raw.extras[""][0].text(8), Some("Hidden"));
    assert_eq!(raw.counts["HATCH"], 1);
  }
}

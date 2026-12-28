use super::DxfCanvasApp;
use crate::measurement::Dimension;
use std::collections::BTreeMap;

// В обычной работе completed содержит только текущие вкладки. Для остальных
// храним размеры один раз, независимо от одноимённых источников и листов.
pub(super) type InactiveDimensions = BTreeMap<(usize, usize), Vec<Dimension>>;

impl DxfCanvasApp {
  pub(super) fn dimensions_for_space(
    &self,
    index: usize,
    space: usize,
  ) -> impl Iterator<Item = &Dimension> {
    let active = self
      .items
      .get(index)
      .is_some_and(|item| item.appearance.spaces.active == space);
    let dimensions = if active {
      Some(&self.measurements.completed)
    } else {
      self.inactive_dimensions.get(&(index, space))
    };
    dimensions
      .into_iter()
      .flatten()
      .filter(move |d| d.item == index)
  }

  // Только для подготовки отдельных вкладок в тестах истории. При открытии проекта
  // весь набор размеров заменяется сразу после проверки последнего исходника.
  #[cfg(test)]
  pub(super) fn set_space_dimensions(
    &mut self,
    index: usize,
    space: usize,
    mut dimensions: Vec<Dimension>,
  ) -> Result<(), String> {
    let item = self.items.get(index).ok_or("Нет такого файла на холсте")?;
    item
      .space_appearance(space)
      .ok_or("Не найдена вкладка для размеров")?;
    for dimension in &mut dimensions {
      dimension.item = index;
    }
    if item.appearance.spaces.active == space {
      self.measurements.completed.retain(|d| d.item != index);
      self.measurements.completed.extend(dimensions);
    } else if dimensions.is_empty() {
      self.inactive_dimensions.remove(&(index, space));
    } else {
      self.inactive_dimensions.insert((index, space), dimensions);
    }
    Ok(())
  }

  pub(super) fn take_dimensions(&mut self, index: usize) -> Vec<(usize, Dimension)> {
    let mut removed = Vec::new();
    for (position, d) in std::mem::take(&mut self.measurements.completed)
      .into_iter()
      .enumerate()
    {
      if d.item == index {
        removed.push((position, d));
      } else {
        self.measurements.completed.push(d);
      }
    }
    removed
  }

  pub(super) fn restore_dimensions(
    &mut self,
    dimensions: impl IntoIterator<Item = (usize, Dimension)>,
  ) {
    let mut retained = std::mem::take(&mut self.measurements.completed).into_iter();
    let completed = &mut self.measurements.completed;
    for (position, dimension) in dimensions {
      completed.extend(
        retained
          .by_ref()
          .take(position.saturating_sub(completed.len())),
      );
      completed.push(dimension);
    }
    completed.extend(retained);
  }

  // Переносим номер файла и в ключе, и в самих размерах. Только добавление
  // в конец не требует перенумерации. Удаление и возврат проходят здесь.
  pub(super) fn remap_inactive_dimensions(
    &mut self,
    map: impl Fn(usize) -> Option<usize>,
  ) -> InactiveDimensions {
    let mut removed = InactiveDimensions::new();
    for ((index, space), mut dimensions) in std::mem::take(&mut self.inactive_dimensions) {
      if let Some(new_index) = map(index) {
        for d in &mut dimensions {
          d.item = new_index;
        }
        self
          .inactive_dimensions
          .insert((new_index, space), dimensions);
      } else {
        removed.insert((index, space), dimensions);
      }
    }
    removed
  }

  pub(super) fn exchange_space(
    &mut self,
    index: usize,
    space: usize,
    positions: Option<Vec<usize>>,
  ) -> Result<Vec<usize>, String> {
    let item = self
      .items
      .get_mut(index)
      .ok_or("Нет такого файла на холсте")?;
    let previous = item.appearance.spaces.active;
    // Ошибку отсутствующей или пустой вкладки получаем до любых изменений размеров.
    crate::cad_scene::select_space(item, space)?;
    let (old_positions, outgoing): (Vec<_>, Vec<_>) =
      self.take_dimensions(index).into_iter().unzip();
    if !outgoing.is_empty() {
      self.inactive_dimensions.insert((index, previous), outgoing);
    }
    if let Some(incoming) = self.inactive_dimensions.remove(&(index, space)) {
      if let Some(positions) = positions {
        self.restore_dimensions(
          positions
            .into_iter()
            .chain(std::iter::repeat(usize::MAX))
            .zip(incoming),
        );
      } else {
        self.measurements.completed.extend(incoming);
      }
    }
    self.layer_filter.clear();
    self.workspace.layer_owner = Some(index);
    Ok(old_positions)
  }
}

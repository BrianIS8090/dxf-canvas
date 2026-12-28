use super::dist;
use crate::geometry::Point;

const NONE: usize = usize::MAX;

struct Frame {
  node: usize,
  parent_end: usize,
  first_edge: usize,
}

/// Выделяем двусвязные компоненты алгоритмом Тарьяна. Если два замкнутых
/// пути сходятся лишь в одной вершине, они попадут в разные компоненты.
/// Рёбра без цикла (в том числе прорези) не участвуют в поиске касаний.
/// Обход без рекурсии сохраняет ограниченную глубину стека на длинных путях.
pub(super) fn visit_cycles(groups: &[usize], mut visit: impl FnMut(&[usize])) {
  let mut head = vec![NONE; groups.len()];
  let mut next = vec![NONE; groups.len()];
  for (end, &node) in groups.iter().enumerate().rev() {
    // Два конца каждого ребра стоят рядом. Младший бит выбирает один из них.
    next[end] = head[node];
    head[node] = end;
  }

  let mut entered = vec![0; groups.len()];
  let mut low = vec![0; groups.len()];
  let mut path = Vec::new();
  let mut edges = Vec::new();
  let mut order = 0;
  for start in 0..groups.len() {
    if head[start] == NONE || entered[start] != 0 {
      continue;
    }
    order += 1;
    entered[start] = order;
    low[start] = order;
    path.push(Frame {
      node: start,
      parent_end: NONE,
      first_edge: 0,
    });
    while let Some(frame) = path.last() {
      let node = frame.node;
      let end = head[node];
      if end != NONE {
        head[node] = next[end];
        // Пропускаем именно родительское ребро, а не все дуги к той же вершине.
        if end ^ 1 == frame.parent_end {
          continue;
        }
        let other = groups[end ^ 1];
        if entered[other] == 0 {
          order += 1;
          entered[other] = order;
          low[other] = order;
          path.push(Frame {
            node: other,
            parent_end: end,
            first_edge: edges.len(),
          });
          edges.push(end / 2);
        } else if entered[other] < entered[node] {
          low[node] = low[node].min(entered[other]);
          edges.push(end / 2);
        }
        continue;
      }

      let frame = path.pop().unwrap();
      if frame.parent_end == NONE {
        continue;
      }
      let parent = groups[frame.parent_end];
      low[parent] = low[parent].min(low[node]);
      if low[node] >= entered[parent] {
        let block = &edges[frame.first_edge..];
        if block.len() > 1 {
          visit(block);
        }
        edges.truncate(frame.first_edge);
      }
    }
  }
}

/// Стык допускает зазор до 0,01 мм, а касание проверяем строже.
/// В каждой из двух независимых компонент у точки должно быть по два конца.
pub(super) fn contact_points(mut ends: Vec<(usize, usize, Point)>, tolerance: f64) -> Vec<Point> {
  ends.sort_by_key(|&(node, block, _)| (node, block));
  let mut result = Vec::new();
  for node in ends.chunk_by(|a, b| a.0 == b.0) {
    if node.first().unwrap().1 == node.last().unwrap().1 {
      continue;
    }
    for &(_, _, point) in node {
      let touching = node
        .chunk_by(|a, b| a.1 == b.1)
        .filter(|block| {
          block
            .iter()
            .filter(|(_, _, p)| dist(*p, point) <= tolerance)
            .take(2)
            .count()
            == 2
        })
        .take(2)
        .count();
      if touching == 2 {
        result.push(point);
        break;
      }
    }
  }
  result
}

#[cfg(test)]
mod tests {
  use super::visit_cycles;

  #[test]
  fn a_long_chain_does_not_depend_on_thread_stack_size() {
    let count = 100_000;
    let mut groups: Vec<_> = (0..count).flat_map(|i| [i, i + 1]).collect();
    visit_cycles(&groups, |_| panic!("В открытой цепи нет циклов"));
    *groups.last_mut().unwrap() = 0;
    let mut lengths = Vec::new();
    visit_cycles(&groups, |block| lengths.push(block.len()));
    assert_eq!(lengths, [count]);
  }
}
